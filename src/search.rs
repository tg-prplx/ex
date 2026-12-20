use ignore::WalkBuilder;
use regex::{Regex, RegexBuilder};
use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};

const MAX_RESULTS: usize = 250;
const MAX_PREVIEW: usize = 120;
const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "coverage",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".turbo",
    ".cache",
    "__pycache__",
    ".venv",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub row: usize,
    pub col: usize,
    pub preview: String,
}

pub struct Search {
    rx: Receiver<Hit>,
    busy: bool,
    cancel: Arc<AtomicBool>,
}

impl Search {
    pub fn new(root: &Path, query: &str) -> Self {
        let (tx, rx) = channel::<Hit>();
        let cancel = Arc::new(AtomicBool::new(false));
        let root = root.to_owned();
        let query = query.to_owned();
        let stop = cancel.clone();
        thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(120));
            if stop.load(Ordering::Acquire) || query.is_empty() {
                return;
            }
            if let Ok(regex) = RegexBuilder::new(&regex::escape(&query))
                .case_insensitive(true)
                .build()
            {
                scan(&root, &regex, &tx, &stop);
            }
        });
        Self {
            rx,
            cancel,
            busy: true,
        }
    }

    pub fn poll(&mut self, out: &mut Vec<Hit>) -> bool {
        if !self.busy {
            return false;
        }
        let before = out.len();
        loop {
            match self.rx.try_recv() {
                Ok(hit) => out.push(hit),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.busy = false;
                    return true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return before != out.len(),
            }
        }
    }

    pub fn busy(&self) -> bool {
        self.busy
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn scan(root: &Path, regex: &Regex, tx: &Sender<Hit>, cancel: &Arc<AtomicBool>) {
    let mut builder = WalkBuilder::new(root);
    builder.hidden(false).require_git(false);
    let filter_cancel = Arc::clone(cancel);
    builder.filter_entry(move |entry| {
        !filter_cancel.load(Ordering::Acquire)
            && (entry.depth() == 0
                || !(entry.file_type().is_some_and(|kind| kind.is_dir())
                    && entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| IGNORED_DIRS.contains(&name))))
    });
    let mut total = 0;
    for result in builder.build() {
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let Ok(entry) = result else { continue };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        total += search_file(entry.path(), regex, cancel, MAX_RESULTS - total, tx);
        if total >= MAX_RESULTS {
            return;
        }
    }
}

fn search_file(
    path: &Path,
    regex: &Regex,
    cancel: &AtomicBool,
    limit: usize,
    tx: &Sender<Hit>,
) -> usize {
    let Ok(file) = File::open(path) else { return 0 };
    let mut reader = BufReader::new(file);
    if !reader.fill_buf().is_ok_and(|buf| !buf.contains(&0)) {
        return 0;
    }
    let mut count = 0;
    for (row, line) in reader.lines().enumerate() {
        if cancel.load(Ordering::Acquire) {
            break;
        }
        let Ok(line) = line else { break };
        let Some(found) = regex.find(&line) else {
            continue;
        };
        let preview: String = line.trim().chars().take(MAX_PREVIEW).collect();
        let hit = Hit {
            path: path.to_path_buf(),
            row,
            col: line[..found.start()].chars().count(),
            preview,
        };
        if tx.send(hit).is_err() {
            break;
        }
        count += 1;
        if count >= limit {
            break;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn unicode_fold_columns_and_ignores() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join(".gitignore"), "ignored.txt\nignored_dir/\n").unwrap();
        std::fs::write(root.join("notes.txt"), "π CAFÉ here\nsecond café line\n").unwrap();
        std::fs::write(root.join("ignored.txt"), "CAFÉ\n").unwrap();
        std::fs::write(root.join("binary.dat"), b"CAF\x00\xc3\x89").unwrap();
        for path in ["target/hit.txt", "ignored_dir/hit.txt"] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "CAFÉ\n").unwrap();
        }
        let mut search = Search::new(root, "café");
        let mut hits = Vec::new();
        for _ in 0..1000 {
            search.poll(&mut hits);
            if !search.busy() {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        search.poll(&mut hits);
        assert!(!search.busy());
        hits.sort_by_key(|hit| (hit.path.clone(), hit.row));
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, root.join("notes.txt"));
        assert_eq!((hits[0].row, hits[0].col), (0, 2));
        assert_eq!(hits[0].preview, "π CAFÉ here");
        assert_eq!((hits[1].row, hits[1].col), (1, 7));
        assert!(hits.iter().all(|hit| hit.path.is_absolute()));
    }
}
