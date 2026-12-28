use crate::document::{Document, Place, Stamp, resolve};
use ropey::Rope;
use serde::{Deserialize, Serialize};
use std::{
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime},
};
use tempfile::NamedTempFile;

const VERSION: u32 = 1;
const RECENT: usize = 100;

// File names need not be Unicode; keep readable text where they are.
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum Name {
    Text(String),
    Raw(OsString),
}
impl From<&Path> for Name {
    fn from(path: &Path) -> Self {
        match path.to_str() {
            Some(s) => Self::Text(s.into()),
            None => Self::Raw(path.into()),
        }
    }
}
impl From<Name> for PathBuf {
    fn from(name: Name) -> Self {
        match name {
            Name::Text(s) => s.into(),
            Name::Raw(s) => s.into(),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Tab {
    path: Name,
    #[serde(default)]
    place: Place,
}
#[derive(Serialize, Deserialize)]
struct Tabs {
    version: u32,
    root: Name,
    active: Option<usize>,
    files: Vec<Tab>,
}
#[derive(Serialize, Deserialize)]
struct Recent {
    version: u32,
    files: Vec<Name>,
}
// The first line of a backup; the text follows as it is in the buffer.
#[derive(Serialize, Deserialize)]
struct Header {
    version: u32,
    root: Name,
    path: Option<Name>,
    stamp: Option<Stamp>,
    crlf: bool,
    place: Place,
    written: SystemTime,
}

#[derive(Default)]
pub struct Session {
    pub active: Option<usize>,
    pub files: Vec<(PathBuf, Place)>,
}

pub struct Recovered {
    pub path: Option<PathBuf>,
    pub doc: Document,
    written: SystemTime,
}

enum Job {
    Backup(PathBuf, Box<Header>, Rope),
    Remove(PathBuf),
    Recent(Vec<PathBuf>),
}

// Every running editor owns one directory of backups. The lock beside it is taken before
// the directory exists and is released by the system even after a crash, so a directory
// whose lock is free has no living owner.
struct Instance {
    dir: PathBuf,
    lock: PathBuf,
    _held: File,
}

pub struct Store {
    dir: PathBuf,
    instance: Option<Instance>,
    live: Vec<u64>,
    next: u64,
    tx: Option<Sender<Job>>,
    errors: Receiver<io::Error>,
    worker: Option<JoinHandle<()>>,
}

pub fn state_dir() -> Option<PathBuf> {
    let var = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    var("XDG_STATE_HOME")
        .or_else(|| cfg!(windows).then(|| var("LOCALAPPDATA")).flatten())
        .or_else(|| env::home_dir().map(|p| p.join(".local").join("state")))
        .map(|p| p.join("ex"))
}

fn create_private(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

// Temporary files are private to the user on Unix, and stay so when they are persisted.
fn write(
    path: &Path,
    fill: impl FnOnce(&mut BufWriter<&File>) -> io::Result<()>,
) -> io::Result<()> {
    let dir = path.parent().unwrap();
    create_private(dir)?;
    let file = NamedTempFile::new_in(dir)?;
    let mut out = BufWriter::new(file.as_file());
    fill(&mut out)?;
    out.flush()?;
    drop(out);
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}
fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write(path, |out| {
        serde_json::to_writer_pretty(&mut *out, value)?;
        writeln!(out)
    })
}

fn read_recent(path: &Path) -> Vec<PathBuf> {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Recent>(&bytes).ok())
        .filter(|r| r.version == VERSION)
        .map_or_else(Vec::new, |r| r.files.into_iter().map(Into::into).collect())
}

fn work(dir: &Path, job: Job) -> io::Result<()> {
    match job {
        Job::Backup(path, header, text) => write(&path, |out| {
            serde_json::to_writer(&mut *out, &header)?;
            writeln!(out)?;
            text.write_to(out)
        }),
        Job::Remove(path) => match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
        // Another editor may have added files since, so merge instead of replacing the list.
        Job::Recent(mut files) => {
            let path = dir.join("recent.json");
            for file in read_recent(&path) {
                if !files.contains(&file) {
                    files.push(file);
                }
            }
            files.truncate(RECENT);
            write_json(
                &path,
                &Recent {
                    version: VERSION,
                    files: files.iter().map(|p| p.as_path().into()).collect(),
                },
            )
        }
    }
}

fn lock(path: &Path, new: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).create_new(new);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    file.try_lock()?;
    Ok(file)
}

impl Instance {
    fn new(backups: &Path) -> io::Result<Self> {
        create_private(backups)?;
        let time = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mut n = 0;
        let (name, held) = loop {
            let name = format!("{}-{time:x}-{n}", std::process::id());
            match lock(&backups.join(format!("{name}.lock")), true) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
                result => break (name, result?),
            }
        };
        let instance = Self {
            dir: backups.join(&name),
            lock: backups.join(format!("{name}.lock")),
            _held: held,
        };
        create_private(&instance.dir)?;
        Ok(instance)
    }
    fn claim(dir: PathBuf) -> io::Result<Self> {
        let mut lock_path = dir.clone().into_os_string();
        lock_path.push(".lock");
        // Another starting editor may be looking through this directory for a moment.
        let mut tries = 0;
        let held = loop {
            match lock(Path::new(&lock_path), false) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && tries < 5 => tries += 1,
                result => break result?,
            }
            thread::sleep(Duration::from_millis(4));
        };
        Ok(Self {
            dir,
            lock: lock_path.into(),
            _held: held,
        })
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        // Only an empty directory goes; the lock must outlive it.
        match fs::remove_dir(&self.dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => (),
            _ => {
                let _ = fs::remove_file(&self.lock);
            }
        }
    }
}

impl Store {
    pub fn new(dir: PathBuf) -> Self {
        let (tx, jobs) = mpsc::channel();
        let (failed, errors) = mpsc::channel();
        let base = dir.clone();
        let worker = thread::Builder::new()
            .name("ex-state".into())
            .spawn(move || {
                for job in jobs {
                    if let Err(e) = work(&base, job) {
                        let _ = failed.send(e);
                    }
                }
            })
            .ok();
        Self {
            dir,
            instance: None,
            live: Vec::new(),
            next: 0,
            tx: Some(tx),
            errors,
            worker,
        }
    }
    fn send(&self, job: Job) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
    }
    pub fn error(&self) -> Option<io::Error> {
        self.errors.try_iter().last()
    }
    // FNV-1a: the name must stay the same across builds of the editor.
    fn session_path(&self, root: &Path) -> PathBuf {
        let hash = root
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .fold(0xcbf29ce484222325u64, |h, &b| {
                (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
            });
        self.dir.join("sessions").join(format!("{hash:016x}.json"))
    }
    pub fn session(&self, root: &Path) -> Session {
        let root = resolve(root).unwrap_or_else(|_| root.into());
        fs::read(self.session_path(&root))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Tabs>(&bytes).ok())
            .filter(|t| t.version == VERSION && PathBuf::from(t.root.clone()) == root)
            .map_or_else(Session::default, |t| Session {
                active: t.active,
                files: t
                    .files
                    .into_iter()
                    .map(|t| (t.path.into(), t.place))
                    .collect(),
            })
    }
    pub fn save_session(&self, root: &Path, session: &Session) -> io::Result<()> {
        let root = resolve(root).unwrap_or_else(|_| root.into());
        write_json(
            &self.session_path(&root),
            &Tabs {
                version: VERSION,
                root: root.as_path().into(),
                active: session.active,
                files: session
                    .files
                    .iter()
                    .map(|(path, place)| Tab {
                        path: path.as_path().into(),
                        place: *place,
                    })
                    .collect(),
            },
        )
    }
    pub fn recent(&self) -> Vec<PathBuf> {
        read_recent(&self.dir.join("recent.json"))
    }
    pub fn touch(&self, files: Vec<PathBuf>) {
        self.send(Job::Recent(files));
    }

    fn own(&mut self) -> io::Result<PathBuf> {
        if self.instance.is_none() {
            self.instance = Some(Instance::new(&self.dir.join("backups"))?);
        }
        Ok(self.instance.as_ref().unwrap().dir.clone())
    }
    pub fn back_up(&mut self, doc: &mut Document, root: &Path) -> io::Result<()> {
        let dir = self.own()?;
        let id = *doc.disk.backup.get_or_insert_with(|| {
            self.next += 1;
            self.live.push(self.next);
            self.next
        });
        let header = Header {
            version: VERSION,
            root: resolve(root)
                .unwrap_or_else(|_| root.into())
                .as_path()
                .into(),
            path: doc.path.as_deref().map(Into::into),
            // Without a stamp the save asks before replacing a file, which is safe.
            stamp: doc.stamp().filter(|s| s.0 >= SystemTime::UNIX_EPOCH),
            crlf: doc.crlf,
            place: doc.place(),
            written: SystemTime::now(),
        };
        self.send(Job::Backup(
            dir.join(format!("{id}.bak")),
            Box::new(header),
            doc.text().clone(),
        ));
        Ok(())
    }
    // Drop the backups of buffers that are saved, discarded or closed.
    pub fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        let Some(instance) = &self.instance else {
            return;
        };
        let dir = &instance.dir;
        let (live, done): (Vec<_>, Vec<_>) = self.live.iter().partition(|&&id| keep(id));
        self.live = live;
        for id in done {
            self.send(Job::Remove(dir.join(format!("{id}.bak"))));
        }
    }
    // Take over wanted backups whose editor is gone, newest first. They move into the
    // directory of this instance, so they survive another crash.
    pub fn recover(&mut self, wanted: impl Fn(&Path, Option<&Path>) -> bool) -> Vec<Recovered> {
        let mut found = Vec::new();
        let own = self.instance.as_ref().map(|i| i.dir.clone());
        let dirs = fs::read_dir(self.dir.join("backups"));
        for entry in dirs.into_iter().flatten().flatten() {
            let dir = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) || Some(&dir) == own.as_ref() {
                continue;
            }
            let Ok(orphan) = Instance::claim(dir) else {
                continue;
            };
            let files: Vec<_> = fs::read_dir(&orphan.dir).into_iter().flatten().collect();
            for entry in files.into_iter().flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "bak") {
                    // An interrupted write; its owner is gone.
                    let _ = fs::remove_file(path);
                } else if let Some(mut item) = read_backup(&path, &wanted) {
                    if let Ok(dir) = self.own() {
                        self.next += 1;
                        if fs::rename(&path, dir.join(format!("{}.bak", self.next))).is_ok() {
                            self.live.push(self.next);
                            item.doc.disk.backup = Some(self.next);
                            item.doc.disk.backed = Some(item.doc.revision());
                        }
                    }
                    found.push(item);
                }
            }
        }
        found.sort_by_key(|item| std::cmp::Reverse(item.written));
        found
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

// A backup that cannot be read stays where it is.
fn read_backup(path: &Path, wanted: impl Fn(&Path, Option<&Path>) -> bool) -> Option<Recovered> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut line = Vec::new();
    file.read_until(b'\n', &mut line).ok()?;
    let header: Header = serde_json::from_slice(&line).ok()?;
    let path = header.path.map(PathBuf::from);
    if header.version != VERSION || !wanted(&PathBuf::from(header.root), path.as_deref()) {
        return None;
    }
    let text = Rope::from_reader(file).ok()?;
    let doc = Document::recovered(path.clone(), text, header.crlf, header.stamp, header.place);
    Some(Recovered {
        path,
        doc,
        written: header.written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(text: &str) -> Document {
        let mut doc = Document::default();
        doc.insert(text);
        doc
    }
    fn texts(items: &[Recovered]) -> Vec<String> {
        items.iter().map(|i| i.doc.text().to_string()).collect()
    }

    #[test]
    fn backups_of_a_living_editor_are_left_alone_and_orphans_are_taken_once() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let state = root.join("state");
        let mut first = Store::new(state.clone());
        let mut doc = draft("héllo\r\nworld");
        doc.crlf = true;
        first.back_up(&mut doc, root).unwrap();
        let mut second = Store::new(state.clone());
        assert!(second.recover(|_, _| true).is_empty());
        drop(first);
        assert!(second.recover(|_, _| false).is_empty());
        let found = second.recover(|_, _| true);
        assert_eq!(texts(&found), ["héllo\r\nworld"]);
        assert!(found[0].doc.dirty() && found[0].doc.crlf);
        assert_eq!(found[0].doc.place(), doc.place());
        let mut third = Store::new(state.clone());
        assert!(third.recover(|_, _| true).is_empty());
        // Still there after a second crash, until the buffer is finished with.
        drop(second);
        let found = third.recover(|_, _| true);
        assert_eq!(found.len(), 1);
        third.retain(|id| Some(id) == found[0].doc.disk.backup);
        third.retain(|_| false);
        drop(third);
        assert_eq!(fs::read_dir(state.join("backups")).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn state_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::new(dir.path().join("state"));
        store.back_up(&mut draft("secret"), dir.path()).unwrap();
        let own = store.own().unwrap();
        drop(store);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&own), 0o700);
        assert_eq!(mode(&own.join("1.bak")), 0o600);
    }

    #[test]
    fn corrupt_or_unwritable_state_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let store = Store::new(state.clone());
        let session = Session {
            active: Some(0),
            files: vec![(dir.path().join("a"), Place::default())],
        };
        store.save_session(dir.path(), &session).unwrap();
        assert_eq!(store.session(dir.path()).files.len(), 1);
        let path = store.session_path(&resolve(dir.path()).unwrap());
        for junk in ["", "{", "[]", "{\"version\":9}"] {
            fs::write(&path, junk).unwrap();
            fs::write(state.join("recent.json"), junk).unwrap();
            assert!(store.session(dir.path()).files.is_empty());
            assert!(store.recent().is_empty());
        }
        let orphan = state.join("backups").join("1-0");
        fs::create_dir_all(&orphan).unwrap();
        fs::write(orphan.join("1.bak"), "{\"version\":1").unwrap();
        let mut store = store;
        assert!(store.recover(|_, _| true).is_empty());
        assert!(orphan.join("1.bak").exists());

        let blocked = dir.path().join("file");
        fs::write(&blocked, "").unwrap();
        let mut store = Store::new(blocked.join("ex"));
        assert!(store.back_up(&mut draft("x"), dir.path()).is_err());
        assert!(store.save_session(dir.path(), &session).is_err());
        assert!(store.recover(|_, _| true).is_empty());
    }

    #[test]
    fn recent_files_merge_between_editors() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (Store::new(dir.path().into()), Store::new(dir.path().into()));
        a.touch(vec!["/one".into()]);
        drop(a);
        b.touch(vec!["/two".into()]);
        b.touch(vec!["/one".into()]);
        drop(b);
        assert_eq!(
            Store::new(dir.path().into()).recent(),
            [PathBuf::from("/one"), "/two".into()]
        );
    }
}
