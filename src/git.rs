use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

pub struct Git {
    root: PathBuf,
    rx: Option<Receiver<Snapshot>>,
    pending: bool,
    snapshot: Snapshot,
    serial: u64,
}

#[derive(Default)]
struct Snapshot {
    branch: Option<String>,
    files: HashMap<PathBuf, char>,
    changes: Vec<PathBuf>,
}

impl Git {
    pub fn new(root: &Path) -> Self {
        let mut git = Self {
            rx: None,
            root: root.to_owned(),
            pending: false,
            snapshot: Snapshot::default(),
            serial: 0,
        };
        git.refresh();
        git
    }

    pub fn refresh(&mut self) {
        if self.rx.is_some() {
            self.pending = true;
            return;
        }
        let (tx, rx) = mpsc::channel();
        let root = self.root.clone();
        thread::spawn(move || {
            let _ = tx.send(collect(&root));
        });
        self.rx = Some(rx);
    }

    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        match rx.try_recv() {
            Ok(snapshot) => {
                self.rx = None;
                self.snapshot = snapshot;
                self.serial += 1;
                if std::mem::take(&mut self.pending) {
                    self.refresh();
                }
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.rx = None;
                false
            }
        }
    }

    // Grows with every snapshot; zero until the first one arrives.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    pub fn branch(&self) -> Option<&str> {
        self.snapshot.branch.as_deref()
    }

    pub fn status(&self, path: &Path) -> Option<char> {
        self.snapshot.files.get(path).copied()
    }

    pub fn changes(&self) -> &[PathBuf] {
        &self.snapshot.changes
    }
}

fn collect(root: &Path) -> Snapshot {
    let prefix = run_git(root, &["rev-parse", "--show-prefix"]);
    let Some(prefix) = prefix else {
        return Snapshot::default();
    };
    let Some(output) = run_git(
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--",
            ".",
        ],
    ) else {
        return Snapshot::default();
    };
    let prefix = String::from_utf8_lossy(&prefix)
        .trim_end_matches(['\r', '\n'])
        .to_owned();
    let output = String::from_utf8_lossy(&output);
    let (branch, files) = parse_status(&output, &prefix, root);
    let mut changes: Vec<PathBuf> = files
        .iter()
        .filter(|(path, _)| fs::symlink_metadata(path).is_ok())
        .map(|(path, _)| path.clone())
        .collect();
    changes.sort();
    changes.dedup();
    let mut status = HashMap::new();
    for (path, code) in files {
        for p in path.ancestors().take_while(|p| *p != root) {
            let entry = status.entry(p.to_owned()).or_insert(code);
            if rank(code) > rank(*entry) {
                *entry = code;
            }
        }
    }
    Snapshot {
        branch,
        files: status,
        changes,
    }
}

fn run_git(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let out = crate::platform::command("git", None)
        .ok()?
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

fn parse_status(output: &str, prefix: &str, root: &Path) -> (Option<String>, Vec<(PathBuf, char)>) {
    let (mut branch, mut files, mut parts) = (None, Vec::new(), output.split('\0'));
    while let Some(part) = parts.next() {
        if let Some(head) = part.strip_prefix("## ") {
            branch = parse_branch(head);
            continue;
        }
        if part.len() < 4 {
            continue;
        }
        let (xy, rest) = part.split_at(2);
        let Some(code) = status_code(xy) else {
            continue;
        };
        if xy.contains('R') || xy.contains('C') {
            parts.next();
        }
        let Some(path) = rest.strip_prefix(' ').and_then(|p| p.strip_prefix(prefix)) else {
            continue;
        };
        if !path.is_empty() {
            files.push((root.join(path), code));
        }
    }
    (branch, files)
}

fn parse_branch(head: &str) -> Option<String> {
    if head == "HEAD (no branch)" {
        return None;
    }
    let name = head
        .strip_prefix("No commits yet on ")
        .or_else(|| head.strip_prefix("Initial commit on "))
        .unwrap_or(head);
    let name = name
        .split("...")
        .next()
        .and_then(|n| n.split(" [").next())
        .unwrap_or(name);
    (!name.is_empty()).then(|| name.to_string())
}

fn status_code(xy: &str) -> Option<char> {
    if matches!(xy, "DD" | "AU" | "UD" | "UA" | "DU" | "AA" | "UU") {
        return Some('U');
    }
    let (x, y) = (xy.as_bytes()[0] as char, xy.as_bytes()[1] as char);
    match (x, y) {
        ('?', _) => Some('?'),
        ('!', _) | (' ', ' ') => None,
        (' ', c) => Some(c),
        (c, _) => Some(c),
    }
}

fn rank(code: char) -> u8 {
    match code {
        'U' => 6,
        'D' => 5,
        'M' => 4,
        'A' => 3,
        'R' | 'C' | 'T' => 2,
        '?' => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_renames_spaces_and_prefix() {
        let output = "## main...origin/main [ahead 1]\0R  new name.txt\0old name.txt\0?? dir with space/file name.txt\0 M dir with space/mod.txt\0UU conflict file\0";
        let (branch, files) = parse_status(output, "", Path::new("/repo"));
        assert_eq!(branch.as_deref(), Some("main"));
        let expected = [
            (PathBuf::from("/repo/new name.txt"), 'R'),
            (PathBuf::from("/repo/dir with space/file name.txt"), '?'),
            (PathBuf::from("/repo/dir with space/mod.txt"), 'M'),
            (PathBuf::from("/repo/conflict file"), 'U'),
        ];
        assert_eq!(files, expected);
        let (branch, files) = parse_status(
            "## HEAD (no branch)\0R  sub/new name\0sub/old\0?? other/x\0",
            "sub/",
            Path::new("/repo/sub"),
        );
        assert_eq!(
            (branch, files),
            (None, vec![(PathBuf::from("/repo/sub/new name"), 'R')])
        );
    }
}
