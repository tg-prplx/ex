use super::*;
use crate::{
    document::{Change, Place},
    lsp::Point,
    session::{Session, Store},
};
use std::{
    fs,
    time::{Duration, Instant},
};

const CHECK: Duration = Duration::from_secs(1);
const SETTLED: Duration = Duration::from_secs(2);
// Someone who never pauses still gets a backup this often.
const LONGEST: Duration = Duration::from_secs(20);
const CLOSED: usize = 50;

pub struct Files {
    store: Option<Store>,
    root: PathBuf,
    // Restore and save the open tabs of this workspace.
    tabs: bool,
    leaving: Option<Session>,
    recent: Vec<PathBuf>,
    closed: Vec<(PathBuf, Place)>,
    trash: fn(&Path) -> io::Result<()>,
    checked: Instant,
    failed: bool,
}
impl Files {
    pub fn new(root: &Path) -> Self {
        Self {
            store: None,
            root: root.into(),
            tabs: false,
            leaving: None,
            recent: Vec::new(),
            closed: Vec::new(),
            trash: if cfg!(test) {
                |_| Err(io::Error::other("No trash in tests"))
            } else {
                trash
            },
            checked: Instant::now(),
            failed: false,
        }
    }
    pub fn touch(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.into());
        if let Some(store) = &self.store {
            store.touch(vec![path.into()]);
        }
    }
}

fn trash(path: &Path) -> io::Result<()> {
    #[allow(unused_mut)]
    let mut context = trash::TrashContext::default();
    // The default asks Finder, which needs permission to control another application.
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    context.delete(path).map_err(io::Error::other)
}

pub fn label(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

// Windows accepts some names but opens a stream, a device or another file instead.
fn check_name(name: &str, windows: bool) -> io::Result<()> {
    let device = |name: &str| {
        let stem = name.split('.').next().unwrap().trim_end().to_uppercase();
        matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.chars().count() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.ends_with(|c: char| matches!(c, '1'..='9' | '¹' | '²' | '³')))
    };
    let error = if name.trim().is_empty() {
        "Enter a name"
    } else if matches!(name, "." | "..") || name.contains('/') || (windows && name.contains('\\')) {
        "Enter a name, not a path"
    } else if windows && (name.contains(':') || name.ends_with(['.', ' ']) || device(name)) {
        "Windows does not allow this name"
    } else {
        return Ok(());
    };
    Err(io::Error::new(io::ErrorKind::InvalidInput, error))
}

fn moved(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(old).ok()?;
    Some(if rest.as_os_str().is_empty() {
        new.into()
    } else {
        new.join(rest)
    })
}

// The new name can reach the old file on a case-insensitive system without being taken.
fn case_only(old: &Path, new: &Path) -> io::Result<bool> {
    if label(old).to_lowercase() != label(new).to_lowercase() {
        return Ok(false);
    }
    for entry in fs::read_dir(new.parent().unwrap())? {
        if Some(entry?.file_name().as_os_str()) == new.file_name() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn rename(old: &Path, new: &Path) -> io::Result<()> {
    let taken = || {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", label(new)),
        )
    };
    match fs::symlink_metadata(new) {
        Ok(_) if case_only(old, new)? => return fs::rename(old, new),
        Ok(_) => return Err(taken()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    // Let the system refuse a target that appears after the check, where it can.
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    {
        use rustix::{
            fs::{CWD, RenameFlags, renameat_with},
            io::Errno,
        };
        match renameat_with(CWD, old, CWD, new, RenameFlags::NOREPLACE) {
            Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => (),
            Err(Errno::EXIST) => return Err(taken()),
            result => return Ok(result?),
        }
    }
    fs::rename(old, new)
}

impl App {
    // How long the main loop may sleep before the next `tick`.
    pub fn idle(&self) -> Duration {
        if self.view.syntax.busy() {
            Duration::from_millis(8)
        } else if self.waiting() {
            Duration::from_millis(32)
        } else if self.docs.iter().any(|d| d.disk.edited.is_some()) {
            Duration::from_millis(250)
        } else if (self.sidebar && !self.zen) || self.docs.iter().any(|d| d.path.is_some()) {
            CHECK
        } else {
            Duration::from_secs(3600)
        }
    }
    pub(super) fn tick_files(&mut self) -> bool {
        let mut redraw = self.back_up(false);
        let confirming = self.dialog.as_ref().is_some_and(Dialog::confirm);
        if self.files.checked.elapsed() >= CHECK && !confirming {
            self.files.checked = Instant::now();
            redraw |= self.check_disk();
            if self.sidebar && !self.zen && self.tree.changed() {
                let _ = self.tree.refresh();
                self.git.refresh();
                redraw = true;
            }
        }
        redraw
    }
    fn check_disk(&mut self) -> bool {
        let mut reloaded = Vec::new();
        let mut warnings = Vec::new();
        for i in 0..self.docs.len() {
            let Some(change) = self.docs[i].check() else {
                continue;
            };
            let name = self.docs[i].name().to_owned();
            match change {
                Change::Reloaded => {
                    if i == self.active {
                        self.clear_assist();
                    }
                    self.lsp.flush(&self.docs[i], false);
                    reloaded.push(name);
                }
                Change::Kept => warnings.push(format!(
                    "{name} changed on disk; your edits are kept (F1: Reload from Disk)"
                )),
                Change::Gone => warnings.push(format!(
                    "{name} is gone from disk; the buffer is kept unsaved"
                )),
                Change::Unreadable(e) => {
                    warnings.push(format!("{name} changed on disk but cannot be read: {e}"))
                }
            }
        }
        if reloaded.is_empty() && warnings.is_empty() {
            return false;
        }
        self.git.refresh();
        self.error = !warnings.is_empty();
        self.message = if self.error {
            warnings.join("   ")
        } else {
            format!("Reloaded {} from disk", reloaded.join(", "))
        };
        true
    }
    fn back_up(&mut self, now: bool) -> bool {
        let Some(store) = &mut self.files.store else {
            return false;
        };
        if self.files.root != self.tree.root {
            self.files.root.clone_from(&self.tree.root);
            for doc in &mut self.docs {
                doc.disk.backed = None;
            }
        }
        let mut error = store.error();
        for doc in &mut self.docs {
            let revision = doc.revision();
            if !doc.dirty() || (doc.path.is_none() && doc.len() == 0) {
                doc.disk.backup = None;
                doc.disk.backed = None;
                doc.disk.edited = None;
                continue;
            }
            if doc.disk.backed == Some(revision) {
                continue;
            }
            let time = Instant::now();
            let (first, last) = match doc.disk.edited {
                Some((r, first, last)) if r == revision => (first, last),
                Some((_, first, _)) => (first, time),
                None => (time, time),
            };
            doc.disk.edited = Some((revision, first, last));
            if now || last.elapsed() >= SETTLED || first.elapsed() >= LONGEST {
                doc.disk.edited = None;
                doc.disk.backed = Some(revision);
                if let Err(e) = store.back_up(doc, &self.files.root) {
                    error = Some(e);
                }
            }
        }
        let docs = &self.docs;
        store.retain(|id| docs.iter().any(|d| d.disk.backup == Some(id)));
        if let Some(e) = error
            && !std::mem::replace(&mut self.files.failed, true)
        {
            self.message = format!("Crash recovery is unavailable: {e}");
            self.error = true;
            return true;
        }
        false
    }

    // Connect to the state of earlier runs. `explicit` means files were named on the
    // command line: open just those and leave the saved tabs of the workspace alone.
    pub fn attach(&mut self, dir: Option<PathBuf>, explicit: bool, tabs: bool) {
        let Some(dir) = dir else { return };
        let mut store = Store::new(dir);
        if !self.files.recent.is_empty() {
            store.touch(self.files.recent.clone());
        }
        self.files.tabs = tabs && !explicit;
        if self.files.tabs {
            let session = store.session(&self.tree.root);
            let mut docs: Vec<Document> = Vec::new();
            let mut active = 0;
            for (i, (path, place)) in session.files.into_iter().enumerate() {
                let Ok(path) = resolve(&path) else { continue };
                if !path.is_file() || docs.iter().any(|d| d.path.as_ref() == Some(&path)) {
                    continue;
                }
                let Ok(mut doc) = Document::open(path) else {
                    continue;
                };
                doc.set_place(place);
                if session.active == Some(i) {
                    active = docs.len();
                }
                docs.push(doc);
            }
            if !docs.is_empty() {
                self.docs = docs;
                self.switch(active);
            }
        }
        self.recover(&mut store, explicit);
        self.files.store = Some(store);
    }
    fn recover(&mut self, store: &mut Store, explicit: bool) {
        let root = resolve(&self.tree.root).unwrap_or_else(|_| self.tree.root.clone());
        let left = std::cell::Cell::new(0);
        let found = store.recover(|from, path| {
            let open = path.is_some_and(|p| self.docs.iter().any(|d| d.path.as_deref() == Some(p)));
            if explicit && !open && from == root {
                left.set(left.get() + 1);
            }
            open || (!explicit && from == root)
        });
        let mut count = 0;
        let mut show = None;
        for item in found {
            let mut doc = item.doc;
            let at = self
                .docs
                .iter()
                .position(|d| d.path.is_some() && d.path == item.path);
            // Saved just before the crash: nothing is lost, so nothing is restored.
            if let Some(path) = &item.path
                && let Ok(disk) = Document::open(path.clone())
                && disk.stamp().is_some()
                && disk.text() == doc.text()
            {
                continue;
            }
            count += 1;
            let at = match at {
                Some(i) if !self.docs[i].dirty() => {
                    self.docs[i] = doc;
                    i
                }
                _ => {
                    // Two editors had edits to one file; keep the older ones as a draft.
                    if at.is_some() {
                        doc.path = None;
                        doc.disk.backed = None;
                    }
                    if self.docs.len() == 1
                        && self.docs[0].path.is_none()
                        && self.docs[0].len() == 0
                    {
                        self.docs[0] = doc;
                    } else {
                        self.docs.push(doc);
                    }
                    self.docs.len() - 1
                }
            };
            show.get_or_insert(at);
        }
        if let Some(i) = show {
            self.switch(i);
            self.message = format!(
                "Recovered {count} unsaved {} from an earlier session",
                if count == 1 { "buffer" } else { "buffers" }
            );
        } else if left.get() > 0 {
            self.message = "Unsaved buffers from a crash remain: start ex without files".into();
        }
    }
    // Leaving closes unsaved buffers one by one, so remember the tabs before that.
    pub(super) fn remember_tabs(&mut self) {
        if !self.files.tabs {
            return;
        }
        let mut session = Session::default();
        for (i, doc) in self.docs.iter().enumerate() {
            if let Some(path) = &doc.path {
                if i == self.active {
                    session.active = Some(session.files.len());
                }
                session.files.push((path.clone(), doc.place()));
            }
        }
        self.files.leaving = Some(session);
    }
    fn shut_down(&mut self) {
        if self.done {
            // Every buffer was saved or discarded.
            if let Some(store) = &mut self.files.store {
                store.retain(|_| false);
                if let Some(session) = self.files.leaving.take() {
                    let _ = store.save_session(&self.tree.root, &session);
                }
            }
        } else {
            self.back_up(true);
        }
    }

    pub(super) fn retire(&mut self, doc: &Document) {
        if let Some(path) = &doc.path {
            self.files.closed.push((path.clone(), doc.place()));
            if self.files.closed.len() > CLOSED {
                self.files.closed.remove(0);
            }
        }
    }
    fn reopen(&mut self) -> io::Result<()> {
        let mut missing = None;
        while let Some((path, place)) = self.files.closed.pop() {
            if self.docs.iter().any(|d| d.path.as_ref() == Some(&path)) {
                continue;
            }
            if !path.is_file() {
                missing.get_or_insert(path);
                continue;
            }
            self.open(&path)?;
            self.edit().set_place(place);
            return Ok(());
        }
        Err(io::Error::other(missing.map_or_else(
            || "No closed tab to reopen".into(),
            |path| format!("{} no longer exists", label(&path)),
        )))
    }
    fn show_recent(&mut self) {
        let mut files = self.files.recent.clone();
        for path in self.files.store.iter().flat_map(Store::recent) {
            if !files.contains(&path) {
                files.push(path);
            }
        }
        files.retain(|path| self.doc().path.as_ref() != Some(path) && path.is_file());
        if files.is_empty() {
            self.message = "No recent files".into();
            return;
        }
        self.prompt(Kind::Recent);
        let dialog = self.dialog.as_mut().unwrap();
        dialog.targets = files
            .into_iter()
            .map(|path| Target {
                label: label(&path),
                point: Point::default(),
                path,
            })
            .collect();
        dialog.update(None);
    }

    pub(super) fn ask(&mut self, kind: Kind, input: String) {
        self.prompt(kind);
        let dialog = self.dialog.as_mut().unwrap();
        dialog.cursor = input.len();
        dialog.input = input;
    }
    fn selected_entry(&self) -> io::Result<PathBuf> {
        self.tree
            .rows
            .get(self.tree.selected)
            .map(|entry| entry.path.clone())
            .ok_or_else(|| io::Error::other("Nothing is selected in the explorer"))
    }
    pub(super) fn run_files(&mut self, action: Action) -> io::Result<()> {
        match action {
            NewFile | NewFolder => {
                let folder = match self.tree.rows.get(self.tree.selected) {
                    Some(entry) if entry.dir => &entry.path,
                    Some(entry) => entry.path.parent().unwrap(),
                    None => &self.tree.root,
                };
                self.ask(
                    Kind::Create(folder.into(), action == NewFolder),
                    String::new(),
                );
            }
            RenameEntry => {
                let path = self.selected_entry()?;
                let name = label(&path);
                self.ask(Kind::Rename(path), name);
            }
            DeleteEntry => {
                let path = self.selected_entry()?;
                self.prompt(Kind::Trash(path));
            }
            Reload if self.doc().dirty() && self.doc().path.is_some() => self.prompt(Kind::Reload),
            Reload => self.reload()?,
            Reopen => self.reopen()?,
            _ => self.show_recent(),
        }
        Ok(())
    }
    fn reload(&mut self) -> io::Result<()> {
        self.clear_assist();
        self.edit().reload()?;
        self.lsp.flush(&self.docs[self.active], false);
        self.git.refresh();
        self.message = format!("Reloaded {} from disk", self.doc().name());
        Ok(())
    }
    pub(super) fn submit_name(&mut self, kind: Kind, name: String) -> io::Result<()> {
        let result = check_name(&name, cfg!(windows)).and_then(|()| match &kind {
            Kind::Create(folder, dir) => self.create(folder, &name, *dir),
            Kind::Rename(path) => self.rename_entry(path, &name),
            _ => Ok(()),
        });
        if result.is_err() {
            self.ask(kind, name);
        }
        result
    }
    fn create(&mut self, folder: &Path, name: &str, dir: bool) -> io::Result<()> {
        let path = folder.join(name);
        if dir {
            fs::create_dir(&path)
        } else {
            fs::File::create_new(&path).map(drop)
        }
        .map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                io::Error::new(e.kind(), format!("{name} already exists"))
            } else {
                e
            }
        })?;
        self.tree.reveal(&path);
        self.git.refresh();
        self.message = format!("Created {name}");
        if !dir {
            self.open(&path)?;
        }
        Ok(())
    }
    fn rename_entry(&mut self, path: &Path, name: &str) -> io::Result<()> {
        if label(path) == name {
            return Ok(());
        }
        let folder = path.parent().unwrap();
        // Buffers hold resolved paths. The entry itself may be a link, which stays one.
        let real = resolve(folder)?;
        let (old, new) = (real.join(path.file_name().unwrap()), real.join(name));
        // A buffer can hold a name that is not on disk yet, or no longer.
        if fs::symlink_metadata(&new).is_err()
            && self.docs.iter().any(|d| {
                d.path
                    .as_ref()
                    .is_some_and(|p| p.starts_with(&new) && !p.starts_with(&old))
            })
        {
            return Err(io::Error::other(format!("{name} is open in another tab")));
        }
        rename(&old, &new)?;
        self.clear_assist();
        for doc in &mut self.docs {
            if let Some(file) = &doc.path
                && let Some(to) = moved(file, &old, &new)
            {
                self.lsp.close(file);
                self.files.touch(&to);
                doc.path = Some(to);
                doc.disk.backed = None;
            }
        }
        let paths = self
            .back
            .iter_mut()
            .map(|(p, _)| p)
            .chain(self.files.closed.iter_mut().map(|(p, _)| p));
        for file in paths {
            if let Some(to) = moved(file, &old, &new) {
                *file = to;
            }
        }
        // Keep renamed folders expanded.
        let new = folder.join(name);
        for entry in &mut self.tree.rows {
            if let Some(to) = moved(&entry.path, path, &new) {
                entry.path = to;
            }
        }
        self.tree.refresh()?;
        self.tree.reveal(&new);
        self.git.refresh();
        self.message = format!("Renamed to {name}");
        Ok(())
    }
    pub(super) fn confirmed(&mut self) -> io::Result<()> {
        let kind = self.dialog.take().unwrap().kind;
        let Kind::Trash(path) = kind else {
            return self.reload();
        };
        let real = resolve(path.parent().unwrap())?.join(path.file_name().unwrap());
        let name = label(&path);
        (self.files.trash)(&path)
            .map_err(|e| io::Error::other(format!("{name} was not deleted: {e}")))?;
        let mut open = false;
        for doc in &mut self.docs {
            if doc.path.as_ref().is_some_and(|p| p.starts_with(&real)) {
                doc.vanish();
                open = true;
            }
        }
        self.git.refresh();
        self.tree.refresh()?;
        self.message = format!(
            "Moved {name} to the trash{}",
            if open {
                "; its text stays open, unsaved"
            } else {
                ""
            }
        );
        Ok(())
    }
}
impl Drop for App {
    fn drop(&mut self) {
        self.shut_down();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Desk {
        _dir: tempfile::TempDir,
        root: PathBuf,
        state: PathBuf,
    }
    impl Desk {
        fn new(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().canonicalize().unwrap();
            let desk = Self {
                root: base.join("work"),
                state: base.join("state"),
                _dir: dir,
            };
            fs::create_dir(&desk.root).unwrap();
            for (name, text) in files {
                let path = desk.root.join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            desk
        }
        fn app(&self, names: &[&str], explicit: bool) -> App {
            let paths = names.iter().map(|n| self.root.join(n)).collect();
            let mut app = App::new(self.root.clone(), paths, names.is_empty()).unwrap();
            app.attach(Some(self.state.clone()), explicit, true);
            app
        }
        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.root.join(name)).unwrap()
        }
    }
    fn press(app: &mut App, code: K) -> io::Result<()> {
        app.key(KeyEvent::new(code, M::NONE))
    }
    fn fill(app: &mut App, text: &str) -> io::Result<()> {
        app.dialog.as_mut().unwrap().input.clear();
        app.dialog.as_mut().unwrap().cursor = 0;
        app.paste(text);
        press(app, K::Enter)
    }
    fn select(app: &mut App, path: &Path) {
        app.tree.reveal(path);
        app.focus = true;
    }
    fn names(app: &App) -> Vec<&str> {
        app.docs.iter().map(Document::name).collect()
    }

    #[test]
    fn creating_and_renaming_never_replace_or_escape() {
        let desk = Desk::new(&[("src/a.txt", "a"), ("src/b.txt", "b"), ("top.txt", "t")]);
        let mut app = desk.app(&[], false);
        select(&mut app, &desk.root.join("src"));
        press(&mut app, K::Char('n')).unwrap();
        assert!(fill(&mut app, "a.txt").is_err());
        // The dialog stays, so the name can be corrected.
        for bad in ["../x", "..", "", "sub/x"] {
            assert!(fill(&mut app, bad).is_err(), "{bad}");
        }
        fill(&mut app, "new.txt").unwrap();
        assert_eq!(app.doc().path, Some(desk.root.join("src/new.txt")));
        select(&mut app, &desk.root.join("src/a.txt"));
        press(&mut app, K::Char('N')).unwrap();
        fill(&mut app, "inner").unwrap();
        assert!(desk.root.join("src/inner").is_dir());

        select(&mut app, &desk.root.join("src/a.txt"));
        press(&mut app, K::Char('r')).unwrap();
        assert!(fill(&mut app, "b.txt").is_err());
        assert_eq!(
            (desk.read("src/a.txt"), desk.read("src/b.txt")),
            ("a".into(), "b".into())
        );
        fill(&mut app, "A.txt").unwrap();
        let listed: Vec<_> = fs::read_dir(desk.root.join("src"))
            .unwrap()
            .map(|e| label(&e.unwrap().path()))
            .collect();
        assert!(listed.contains(&"A.txt".into()) && !listed.contains(&"a.txt".into()));
        assert_eq!(desk.read("src/A.txt"), "a");
        assert_eq!(desk.read("top.txt"), "t");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_renamed_file_is_not_replaced() {
        let desk = Desk::new(&[("a", "text")]);
        let (file, link) = (desk.root.join("a"), desk.root.join("b"));
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(rename(&file, &link).is_err());
        assert!(link.is_symlink() && file.is_file());
    }

    #[test]
    fn windows_names_that_mean_something_else_are_rejected() {
        for bad in ["a:b", "con", "NUL.txt", "lpt1", "end.", "end ", "a\\b"] {
            assert!(check_name(bad, true).is_err(), "{bad}");
            assert!(check_name(bad, false).is_ok(), "{bad}");
        }
        for good in ["console", "com10", ".env", "файл.txt"] {
            assert!(check_name(good, true).is_ok(), "{good}");
        }
    }

    #[test]
    fn renaming_a_folder_keeps_the_buffers_beneath_it() {
        let desk = Desk::new(&[("one/deep/a.txt", "disk"), ("one2/b.txt", "b")]);
        let mut app = desk.app(&["one/deep/a.txt", "one2/b.txt"], true);
        app.switch(0);
        app.edit().insert("mine ");
        select(&mut app, &desk.root.join("one"));
        press(&mut app, K::Char('r')).unwrap();
        fill(&mut app, "two").unwrap();
        assert_eq!(app.docs[0].path, Some(desk.root.join("two/deep/a.txt")));
        assert_eq!(app.docs[1].path, Some(desk.root.join("one2/b.txt")));
        assert!(app.docs[0].dirty());
        assert!(!app.check_disk());
        let rows: Vec<_> = app.tree.rows.iter().map(|e| label(&e.path)).collect();
        assert!(rows.contains(&"deep".into()) && rows.contains(&"a.txt".into()));
        app.docs[0].history(false);
        assert_eq!(app.docs[0].text(), "disk");
        assert!(!app.docs[0].dirty());
        app.docs[0].history(true);
        app.run(Save).unwrap();
        assert_eq!(desk.read("two/deep/a.txt"), "mine disk");
        assert!(!desk.root.join("one").exists());
    }

    #[test]
    fn deleting_asks_and_leaves_the_text_open() {
        let desk = Desk::new(&[("a.txt", "text")]);
        let path = desk.root.join("a.txt");
        let mut app = desk.app(&["a.txt"], true);
        select(&mut app, &path);
        press(&mut app, K::Delete).unwrap();
        press(&mut app, K::Enter).unwrap();
        press(&mut app, K::Esc).unwrap();
        assert!(path.exists());
        press(&mut app, K::Delete).unwrap();
        assert!(press(&mut app, K::Char('y')).is_err());
        assert!(path.exists() && !app.doc().dirty());
        app.files.trash = |path| fs::rename(path, path.with_extension("trashed"));
        press(&mut app, K::Delete).unwrap();
        press(&mut app, K::Char('y')).unwrap();
        assert!(!path.exists());
        assert!(app.doc().dirty() && !app.check_disk());
        app.run(Close).unwrap();
        assert!(app.dialog.is_some());
        press(&mut app, K::Char('s')).unwrap();
        assert_eq!(desk.read("a.txt"), "text");
    }

    #[test]
    fn sessions_restore_tabs_and_cursors_and_explicit_files_leave_them_alone() {
        let desk = Desk::new(&[("a", "1\n2\n3"), ("b", "b"), ("c", "c"), ("d", "d")]);
        let mut app = desk.app(&["a", "b", "c"], false);
        app.switch(0);
        app.edit().goto(3, false);
        app.switch(1);
        // Discarding on the way out must not drop the file from the session.
        app.edit().insert("x");
        app.run(Quit).unwrap();
        press(&mut app, K::Char('d')).unwrap();
        assert!(app.done);
        drop(app);
        assert_eq!(desk.read("b"), "b");

        let mut app = desk.app(&["d"], true);
        assert_eq!(names(&app), ["d"]);
        app.run(Quit).unwrap();
        drop(app);

        fs::remove_file(desk.root.join("c")).unwrap();
        let app = desk.app(&[], false);
        assert_eq!(names(&app), ["a", "b"]);
        assert_eq!((app.active, app.docs[0].pos()), (1, 3));
        assert!(app.message.is_empty() && !app.docs[1].dirty());
    }

    #[test]
    fn a_crash_loses_nothing_and_never_writes_the_file() {
        let desk = Desk::new(&[("a", "disk"), ("b", "b")]);
        let mut app = desk.app(&["a"], true);
        app.edit().insert("mine ");
        app.run(New).unwrap();
        app.edit().insert("draft");
        drop(app); // Not `done`: the editor did not quit.
        assert_eq!(desk.read("a"), "disk");
        fs::write(desk.root.join("a"), "changed meanwhile").unwrap();

        let app = desk.app(&["b"], true);
        assert_eq!(names(&app), ["b"]);
        assert!(!app.message.is_empty());
        drop(app);
        let mut app = desk.app(&[], false);
        let mut texts: Vec<_> = app.docs.iter().map(|d| d.text().to_string()).collect();
        texts.sort();
        assert_eq!(texts, ["draft", "mine disk"]);
        assert!(app.docs.iter().all(Document::dirty));
        assert!(app.message.contains("2 unsaved buffers"));
        let i = app.docs.iter().position(|d| d.path.is_some()).unwrap();
        app.switch(i);
        app.run(Save).unwrap();
        assert!(matches!(
            app.dialog.as_ref().unwrap().kind,
            Kind::Overwrite(..)
        ));
        press(&mut app, K::Esc).unwrap();
        assert_eq!(desk.read("a"), "changed meanwhile");
        app.run(Quit).unwrap();
        press(&mut app, K::Char('d')).unwrap();
        press(&mut app, K::Char('d')).unwrap();
        assert!(app.done);
        drop(app);
        let app = desk.app(&[], false);
        assert!(app.docs.iter().all(|d| !d.dirty()));
        assert_eq!(app.docs[0].text(), "changed meanwhile");
    }

    #[test]
    fn a_backup_lives_only_while_its_buffer_is_unsaved() {
        let desk = Desk::new(&[("a", "disk")]);
        let count = |app: &mut App, now| {
            app.back_up(now);
            // Dropping the store waits for the worker.
            app.files.store.take();
            app.files.store = Some(Store::new(desk.state.clone()));
            fs::read_dir(desk.state.join("backups"))
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path().is_dir())
                .flat_map(|e| fs::read_dir(e.path()).unwrap())
                .count()
        };
        let mut app = desk.app(&["a"], true);
        app.edit().insert("mine ");
        assert_eq!(count(&mut app, false), 0);
        assert!(app.idle() < CHECK);
        assert_eq!(count(&mut app, true), 1);
        drop(app);

        for end in ["save", "undo", "close"] {
            let mut app = desk.app(&["a"], true);
            if end != "save" {
                app.edit().insert(end);
                app.back_up(true);
            }
            assert!(app.doc().dirty());
            match end {
                "save" => app
                    .save(app.doc().path.clone(), After::Stay, false)
                    .unwrap(),
                "undo" => app.edit().history(false),
                _ => app.finish(After::CloseTab),
            }
            assert_eq!(count(&mut app, false), 0, "{end}");
        }
    }

    #[test]
    fn closed_and_recent_files_come_back() {
        let desk = Desk::new(&[("a", "1\n2"), ("b", "b"), ("c", "c")]);
        let mut app = desk.app(&["a", "b"], true);
        app.switch(0);
        app.edit().goto(2, false);
        app.run(Close).unwrap();
        app.run(Close).unwrap();
        fs::remove_file(desk.root.join("b")).unwrap();
        app.run(Reopen).unwrap();
        assert_eq!((names(&app), app.doc().pos()), (vec!["a"], 2));
        assert!(app.run(Reopen).is_err());
        drop(app);

        let mut app = desk.app(&["c"], true);
        app.key(KeyEvent::new(K::Char('e'), M::ALT)).unwrap();
        assert_eq!(app.dialog.as_ref().unwrap().len(), 1);
        fill(&mut app, "a").unwrap();
        assert_eq!(names(&app), ["c", "a"]);
    }
}
