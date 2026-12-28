use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    env,
    ffi::OsStr,
    fs, io,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        mpsc::{Receiver, SyncSender, TryRecvError, sync_channel},
    },
    thread,
    time::SystemTime,
};

use ignore::WalkBuilder;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub depth: usize,
    pub dir: bool,
    pub expanded: bool,
}

#[derive(Debug, Clone)]
pub struct Explorer {
    pub root: PathBuf,
    pub rows: Vec<Entry>,
    pub selected: usize,
    pub top: usize,
    times: HashMap<PathBuf, SystemTime>,
}

impl Explorer {
    pub fn new(root: PathBuf) -> Self {
        let root = normalize_path(&absolute_path(&root));
        let mut explorer = Self {
            root,
            rows: Vec::new(),
            selected: 0,
            top: 0,
            times: HashMap::new(),
        };
        let _ = explorer.refresh();
        explorer
    }

    pub fn activate(&mut self) -> io::Result<Option<PathBuf>> {
        let (dir, expanded, path) = match self.rows.get(self.selected) {
            Some(entry) => (entry.dir, entry.expanded, entry.path.clone()),
            None => return Ok(None),
        };
        if !dir {
            return Ok(Some(path));
        }
        if expanded {
            self.collapse_at(self.selected);
        } else {
            self.expand_at(self.selected)?;
        }
        Ok(None)
    }

    pub fn left(&mut self) {
        let (dir, expanded, depth) = match self.rows.get(self.selected) {
            Some(entry) => (entry.dir, entry.expanded, entry.depth),
            None => return,
        };
        if dir && expanded {
            self.collapse_at(self.selected);
        } else if depth > 0 {
            let parent_depth = depth - 1;
            if let Some(index) = (0..self.selected)
                .rev()
                .find(|&index| self.rows[index].depth == parent_depth)
            {
                self.selected = index;
                self.clamp();
            }
        }
    }

    pub fn right(&mut self) -> io::Result<()> {
        let (dir, expanded, depth) = match self.rows.get(self.selected) {
            Some(entry) => (entry.dir, entry.expanded, entry.depth),
            None => return Ok(()),
        };
        if !dir {
            return Ok(());
        }
        if !expanded {
            return self.expand_at(self.selected);
        }
        let next = self.selected + 1;
        if self.rows.get(next).is_some_and(|entry| entry.depth > depth) {
            self.selected = next;
            self.clamp();
        }
        Ok(())
    }

    pub fn reveal(&mut self, path: &Path) {
        let target = if path.is_absolute() {
            normalize_path(path)
        } else {
            normalize_path(&self.root.join(path))
        };
        if !target.starts_with(&self.root) {
            return;
        }
        if let Some(index) = self.rows.iter().position(|entry| entry.path == target) {
            self.selected = index;
            self.clamp();
            return;
        }
        let mut expanded: HashSet<PathBuf> = self
            .rows
            .iter()
            .filter(|entry| entry.dir && entry.expanded)
            .map(|entry| entry.path.clone())
            .collect();
        for parent in target.ancestors().skip(1).take_while(|p| *p != self.root) {
            expanded.insert(parent.to_owned());
        }
        let _ = self.rebuild(&expanded, Some(&target));
    }

    pub fn refresh(&mut self) -> io::Result<()> {
        let expanded: HashSet<PathBuf> = self
            .rows
            .iter()
            .filter(|entry| entry.dir && entry.expanded)
            .map(|entry| entry.path.clone())
            .collect();
        self.rebuild(&expanded, None)
    }

    // Whether entries appeared in or left a visible folder since the last call.
    pub fn changed(&mut self) -> bool {
        let folders = self.rows.iter().filter(|e| e.dir && e.expanded);
        let times: HashMap<_, _> = std::iter::once(&self.root)
            .chain(folders.map(|e| &e.path))
            .filter_map(|p| Some((p.clone(), fs::metadata(p).ok()?.modified().ok()?)))
            .collect();
        let changed = self
            .times
            .iter()
            .any(|(path, old)| times.get(path).is_some_and(|new| new != old));
        self.times = times;
        changed
    }

    pub fn move_by(&mut self, delta: isize) {
        if self.rows.is_empty() {
            self.selected = 0;
            self.top = 0;
            return;
        }
        let last = self.rows.len() - 1;
        let current = self.selected.min(last) as isize;
        self.selected = current.saturating_add(delta).clamp(0, last as isize) as usize;
        self.clamp();
    }

    fn expand_at(&mut self, index: usize) -> io::Result<()> {
        let (path, depth) = match self.rows.get(index) {
            Some(entry) if entry.dir => (entry.path.clone(), entry.depth),
            _ => return Ok(()),
        };
        let children = read_children(&path)?;
        self.rows[index].expanded = true;
        let new_rows = children.into_iter().map(|(child, dir)| Entry {
            path: child,
            depth: depth + 1,
            dir,
            expanded: false,
        });
        self.rows.splice(index + 1..index + 1, new_rows);
        Ok(())
    }

    fn collapse_at(&mut self, index: usize) {
        let depth = match self.rows.get(index) {
            Some(entry) if entry.dir && entry.expanded => entry.depth,
            _ => return,
        };
        let mut end = index + 1;
        while end < self.rows.len() && self.rows[end].depth > depth {
            end += 1;
        }
        self.rows.drain(index + 1..end);
        self.rows[index].expanded = false;
        self.clamp();
    }

    fn rebuild(&mut self, expanded: &HashSet<PathBuf>, reveal: Option<&Path>) -> io::Result<()> {
        let previous = self.rows.get(self.selected).map(|entry| entry.path.clone());
        let children = read_children(&self.root)?;
        let mut rows = Vec::new();
        push_children(children, 0, expanded, &mut rows);
        self.rows = rows;

        if let Some(index) = reveal
            .into_iter()
            .chain(previous.as_deref())
            .find_map(|path| self.rows.iter().position(|e| e.path == path))
        {
            self.selected = index;
        }
        self.clamp();
        Ok(())
    }

    fn clamp(&mut self) {
        if self.rows.is_empty() {
            self.selected = 0;
            self.top = 0;
        } else {
            self.selected = self.selected.min(self.rows.len() - 1);
            self.top = self.top.min(self.selected);
        }
    }
}

fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if out.file_name().is_some() {
                    out.pop();
                } else if !out.has_root() {
                    out.push(component.as_os_str());
                }
            }
            _ => out.push(component.as_os_str()),
        }
    }
    out
}

fn read_children(dir: &Path) -> io::Result<Vec<(PathBuf, bool)>> {
    let mut children = Vec::new();
    for entry in fs::read_dir(dir)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        let dir = entry
            .file_type()
            .is_ok_and(|t| t.is_dir() || (t.is_symlink() && path.is_dir()));
        children.push((path, dir));
    }
    children.sort_by_cached_key(|(path, dir)| {
        (
            !*dir,
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase(),
        )
    });
    Ok(children)
}

fn push_children(
    children: Vec<(PathBuf, bool)>,
    depth: usize,
    expanded: &HashSet<PathBuf>,
    rows: &mut Vec<Entry>,
) {
    for (path, dir) in children {
        let is_expanded = dir && expanded.contains(&path);
        let children = if is_expanded {
            read_children(&path).ok()
        } else {
            None
        };
        rows.push(Entry {
            path,
            depth,
            dir,
            expanded: children.is_some(),
        });
        if let Some(children) = children {
            push_children(children, depth + 1, expanded, rows);
        }
    }
}

const MAX_MATCHES: usize = 50;
const BATCH_SIZE: usize = 256;
const CHANNEL_CAPACITY: usize = 4;
const MAX_BATCHES_PER_UPDATE: usize = 8;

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
    "venv",
];

struct IndexedPath {
    path: PathBuf,
    lower: String,
    name_start: usize,
}

pub struct Finder {
    rx: Option<Receiver<Vec<PathBuf>>>,
    entries: Vec<IndexedPath>,
    done: bool,
    cancel: Arc<AtomicBool>,
}

impl Finder {
    pub fn new(root: &Path) -> Self {
        let root = crate::platform::canonicalize(root)
            .unwrap_or_else(|_| normalize_path(&absolute_path(root)));
        let (tx, rx) = sync_channel::<Vec<PathBuf>>(CHANNEL_CAPACITY);
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_root = root;
        let worker_cancel = Arc::clone(&cancel);
        let spawned = thread::Builder::new()
            .name("ex-file-finder".to_owned())
            .spawn(move || scan(&worker_root, &tx, &worker_cancel))
            .is_ok();
        Self {
            rx: spawned.then_some(rx),
            entries: Vec::new(),
            done: !spawned,
            cancel,
        }
    }

    pub fn update(&mut self) -> bool {
        let before = self.entries.len();
        for _ in 0..MAX_BATCHES_PER_UPDATE {
            let Some(rx) = &self.rx else {
                break;
            };
            match rx.try_recv() {
                Ok(batch) => self.add_paths(batch),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.done = true;
                    self.rx = None;
                    break;
                }
            }
        }
        self.entries.len() != before
    }

    pub fn busy(&self) -> bool {
        !self.done
    }

    pub fn matches(&self, query: &str) -> Vec<PathBuf> {
        let query = query.to_lowercase().replace('\\', "/");
        if query.is_empty() {
            return self
                .entries
                .iter()
                .take(MAX_MATCHES)
                .map(|entry| entry.path.clone())
                .collect();
        }
        let mut scored = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            if let Some(score) = score_match(&entry.lower, entry.name_start, &query) {
                scored.push((score, index));
            }
        }
        if scored.len() > MAX_MATCHES {
            scored.select_nth_unstable_by(MAX_MATCHES - 1, |a, b| {
                compare_matches(&self.entries, a, b)
            });
            scored.truncate(MAX_MATCHES);
        }
        scored.sort_unstable_by(|a, b| compare_matches(&self.entries, a, b));
        scored
            .into_iter()
            .map(|(_, index)| self.entries[index].path.clone())
            .collect()
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            let relative = path.to_string_lossy().replace('\\', "/");
            let lower = relative.to_lowercase();
            let name_start = lower.rfind('/').map_or(0, |index| index + 1);
            self.entries.push(IndexedPath {
                path,
                lower,
                name_start,
            });
        }
    }
}

impl Drop for Finder {
    fn drop(&mut self) {
        self.cancel.store(true, AtomicOrdering::Release);
        self.rx = None;
    }
}

fn scan(root: &Path, tx: &SyncSender<Vec<PathBuf>>, cancel: &AtomicBool) {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(false)
        .parents(true)
        .ignore(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .follow_links(false)
        .filter_entry(|entry| {
            if entry.depth() == 0
                || !entry
                    .file_type()
                    .is_some_and(|file_type| file_type.is_dir())
            {
                return true;
            }
            !is_ignored_dir(entry.file_name())
        });
    let mut batch = Vec::with_capacity(BATCH_SIZE);
    for result in builder.build() {
        if cancel.load(AtomicOrdering::Acquire) {
            return;
        }
        let Ok(entry) = result else { continue };
        if entry.depth() == 0
            || !entry
                .file_type()
                .is_some_and(|file_type| file_type.is_file())
        {
            continue;
        }
        let Ok(relative) = entry.path().strip_prefix(root) else {
            continue;
        };
        if relative.as_os_str().is_empty() {
            continue;
        }
        batch.push(relative.to_path_buf());
        if batch.len() == BATCH_SIZE {
            let full = std::mem::replace(&mut batch, Vec::with_capacity(BATCH_SIZE));
            if tx.send(full).is_err() {
                return;
            }
        }
    }
    if !batch.is_empty() {
        let _ = tx.send(batch);
    }
}

fn is_ignored_dir(name: &OsStr) -> bool {
    name.to_str()
        .is_some_and(|name| IGNORED_DIRS.contains(&name))
}

fn compare_matches(entries: &[IndexedPath], a: &(i32, usize), b: &(i32, usize)) -> Ordering {
    b.0.cmp(&a.0)
        .then_with(|| entries[a.1].lower.len().cmp(&entries[b.1].lower.len()))
        .then_with(|| entries[a.1].path.cmp(&entries[b.1].path))
}

fn score_match(haystack: &str, name_start: usize, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let mut score = 0i32;
    let mut pos = 0usize;
    let mut previous_end: Option<usize> = None;
    for query_char in query.chars() {
        let hit = pos + haystack[pos..].find(query_char)?;
        if hit == name_start {
            score += 45;
        } else if is_boundary(haystack, hit, name_start) {
            score += 18;
        }
        if hit >= name_start {
            score += 6;
        }
        if let Some(previous) = previous_end {
            if hit == previous {
                score += 22;
            } else if hit > previous {
                score -= ((hit - previous) as i32 / 2).min(24);
            }
        } else {
            score += 8;
        }
        let end = hit + query_char.len_utf8();
        previous_end = Some(end);
        pos = end;
    }
    let name = &haystack[name_start..];
    if name == query {
        score += 240;
    } else if name.starts_with(query) {
        score += 140;
    } else if name.contains(query) {
        score += 80;
    } else if haystack.contains(query) {
        score += 30;
    }
    score -= (haystack.len() / 10) as i32;
    score -= haystack.matches('/').count() as i32 * 2;
    Some(score)
}

fn is_boundary(haystack: &str, index: usize, name_start: usize) -> bool {
    if index == 0 || index == name_start {
        return true;
    }
    matches!(
        haystack[..index].chars().next_back(),
        Some('/' | '_' | '-' | '.' | ' ')
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env, fs,
        path::Path,
        sync::atomic::{AtomicUsize, Ordering as AtomicOrdering},
        thread,
        time::{Duration, Instant},
    };

    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_TEMP.fetch_add(1, AtomicOrdering::Relaxed);
        let dir = env::temp_dir().join(format!("ex-explorer-{}-{label}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn is_expanded(explorer: &Explorer, path: &Path) -> bool {
        explorer
            .rows
            .iter()
            .any(|entry| entry.path == path && entry.dir && entry.expanded)
    }

    fn selected_path(explorer: &Explorer) -> PathBuf {
        explorer.rows[explorer.selected].path.clone()
    }

    fn finish_index(finder: &mut Finder) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while finder.busy() {
            finder.update();
            assert!(Instant::now() < deadline, "finder did not finish");
            thread::yield_now();
        }
    }

    #[test]
    fn explorer_navigation_and_refresh() {
        let root = temp_dir("nav");
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("src/a.rs"), "a").unwrap();
        fs::write(root.join("src/nested/b.rs"), "b").unwrap();
        fs::write(root.join("docs/readme.md"), "r").unwrap();
        fs::write(root.join("zeta.txt"), "z").unwrap();

        let mut explorer = Explorer::new(root.clone());
        assert_eq!(explorer.root, root);
        assert!(explorer.rows.iter().all(|entry| entry.path.is_absolute()));
        let names: Vec<_> = explorer
            .rows
            .iter()
            .map(|entry| {
                entry
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            names,
            vec!["docs".to_owned(), "src".to_owned(), "zeta.txt".to_owned()]
        );

        explorer.reveal(&root.join("src/nested/b.rs"));
        assert_eq!(selected_path(&explorer), root.join("src/nested/b.rs"));
        assert!(is_expanded(&explorer, &root.join("src")));
        assert!(is_expanded(&explorer, &root.join("src/nested")));
        assert!(!is_expanded(&explorer, &root.join("docs")));

        let docs = explorer
            .rows
            .iter()
            .position(|entry| entry.path == root.join("docs"))
            .unwrap();
        explorer.selected = docs;
        assert_eq!(explorer.activate().unwrap(), None);
        assert!(is_expanded(&explorer, &root.join("docs")));
        assert!(
            explorer
                .rows
                .iter()
                .any(|entry| entry.path == root.join("docs/readme.md"))
        );

        fs::write(root.join("src/new.rs"), "n").unwrap();
        explorer.reveal(&root.join("src/new.rs"));
        assert_eq!(selected_path(&explorer), root.join("src/new.rs"));
        assert!(is_expanded(&explorer, &root.join("docs")));
        assert!(
            explorer
                .rows
                .iter()
                .any(|entry| entry.path == root.join("docs/readme.md"))
        );

        explorer.reveal(&root.join("docs"));
        assert_eq!(selected_path(&explorer), root.join("docs"));
        explorer.right().unwrap();
        assert_eq!(selected_path(&explorer), root.join("docs/readme.md"));
        explorer.left();
        assert_eq!(selected_path(&explorer), root.join("docs"));
        explorer.left();
        assert!(!is_expanded(&explorer, &root.join("docs")));
        assert!(
            !explorer
                .rows
                .iter()
                .any(|entry| entry.path == root.join("docs/readme.md"))
        );
        explorer.left();
        assert_eq!(selected_path(&explorer), root.join("docs"));

        explorer.right().unwrap();
        assert!(is_expanded(&explorer, &root.join("docs")));
        assert_eq!(selected_path(&explorer), root.join("docs"));
        explorer.right().unwrap();
        assert_eq!(selected_path(&explorer), root.join("docs/readme.md"));

        fs::remove_file(root.join("docs/readme.md")).unwrap();
        fs::write(root.join("docs/notes.md"), "x").unwrap();
        explorer.refresh().unwrap();
        assert!(
            explorer
                .rows
                .iter()
                .any(|entry| entry.path == root.join("docs/notes.md"))
        );
        assert!(
            !explorer
                .rows
                .iter()
                .any(|entry| entry.path == root.join("docs/readme.md"))
        );
        assert!(explorer.selected < explorer.rows.len());
        assert!(explorer.top <= explorer.selected);

        explorer.move_by(1000);
        assert_eq!(explorer.selected, explorer.rows.len() - 1);
        explorer.move_by(-1000);
        assert_eq!(explorer.selected, 0);
        assert_eq!(explorer.top, 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finder_indexes_ignores_and_ranks() {
        let root = temp_dir("finder");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::create_dir_all(root.join("build")).unwrap();
        fs::write(root.join("src/main.rs"), "").unwrap();
        fs::write(root.join("src/lib.rs"), "").unwrap();
        fs::write(root.join("README.md"), "").unwrap();
        fs::write(root.join(".git/config"), "").unwrap();
        fs::write(root.join("node_modules/pkg/index.js"), "").unwrap();
        fs::write(root.join("target/debug/app"), "").unwrap();
        fs::write(root.join("build/out.o"), "").unwrap();
        for index in 0..60 {
            fs::write(root.join(format!("f{index:02}.txt")), "").unwrap();
        }

        let mut finder = Finder::new(&root);
        finish_index(&mut finder);
        assert!(!finder.busy());

        assert_eq!(
            finder.matches("main").first(),
            Some(&PathBuf::from("src/main.rs"))
        );
        assert_eq!(
            finder.matches("readme").first(),
            Some(&PathBuf::from("README.md"))
        );

        let all = finder.matches("");
        assert_eq!(all.len(), 50);
        assert!(all.iter().all(|path| !path.is_absolute()));
        assert_eq!(finder.matches("f").len(), 50);

        for path in finder.matches("") {
            assert!(!path.starts_with(".git"));
            assert!(!path.starts_with("node_modules"));
            assert!(!path.starts_with("target"));
            assert!(!path.starts_with("build"));
        }
        assert!(
            finder
                .matches("config")
                .iter()
                .all(|path| path != Path::new(".git/config"))
        );
        assert!(
            finder
                .matches("index")
                .iter()
                .all(|path| path != Path::new("node_modules/pkg/index.js"))
        );
        assert!(
            finder
                .matches("out.o")
                .iter()
                .all(|path| path != Path::new("build/out.o"))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn finder_honors_gitignore_outside_repository() {
        let root = temp_dir("gitignore");
        fs::create_dir_all(root.join("ignored")).unwrap();
        fs::write(root.join(".gitignore"), "secret.txt\nignored/\n").unwrap();
        fs::write(root.join("secret.txt"), "").unwrap();
        fs::write(root.join("ignored/hidden.txt"), "").unwrap();
        fs::write(root.join("kept.txt"), "").unwrap();

        let mut finder = Finder::new(&root);
        finish_index(&mut finder);
        assert_eq!(finder.matches("kept"), vec![PathBuf::from("kept.txt")]);
        assert!(finder.matches("secret").is_empty());
        assert!(finder.matches("hidden").is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
