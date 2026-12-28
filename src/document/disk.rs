use super::*;
use serde::{Deserialize, Serialize};
use std::time::Instant;

pub type Stamp = (SystemTime, u64);
// No undo state has this revision, so the buffer stays unsaved whatever is undone.
const UNSAVED: u64 = u64::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub row: usize,
    pub col: usize,
    pub top: usize,
}

#[derive(Default)]
pub struct Disk {
    pub backup: Option<u64>,
    pub backed: Option<u64>,
    // Revision, first change without a backup, last change.
    pub edited: Option<(u64, Instant, Instant)>,
    warned: Option<Stamp>,
    retry: bool,
    // What the file and the saved revision were before the file disappeared.
    gone: Option<(u64, Option<Stamp>)>,
}
impl Disk {
    pub(super) fn settle(&mut self) {
        self.warned = None;
        self.gone = None;
    }
}

pub enum Change {
    Reloaded,
    Kept,
    Gone,
    Unreadable(io::Error),
}

impl Document {
    pub fn recovered(
        path: Option<PathBuf>,
        text: Rope,
        crlf: bool,
        stamp: Option<Stamp>,
        place: Place,
    ) -> Self {
        let mut doc = Self {
            path,
            crlf,
            unit: Indent::detect(&text),
            stamp,
            saved: UNSAVED,
            ..Self::default()
        };
        doc.state.text = text;
        doc.set_place(place);
        doc
    }
    pub fn stamp(&self) -> Option<Stamp> {
        self.stamp
    }
    pub fn place(&self) -> Place {
        let row = self.row();
        Place {
            row,
            col: self.pos() - self.start(row),
            top: self.top,
        }
    }
    pub fn set_place(&mut self, place: Place) {
        let row = place.row.min(self.text().len_lines() - 1);
        self.top = place.top.min(row);
        self.goto(self.snap(self.start(row) + place.col, row), false);
    }
    // Keep a position on its row, at a grapheme boundary and before the line break.
    fn snap(&self, pos: usize, row: usize) -> usize {
        let start = self.start(row);
        let prefix = self
            .text()
            .slice(start..pos.min(start + self.line(row).len_chars()));
        self.at(row, column(&as_str(prefix)))
    }
    // The file is gone: saving creates it again, and until then nothing here is saved.
    pub fn vanish(&mut self) {
        self.disk.gone.get_or_insert((self.saved, self.stamp));
        self.saved = UNSAVED;
        self.stamp = None;
    }
    pub fn check(&mut self) -> Option<Change> {
        let current = match fs::metadata(self.path.as_ref()?) {
            Ok(meta) => Some(stamp(&meta).ok()?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        if current.is_some()
            && let Some((saved, stamp)) = self.disk.gone.take()
        {
            (self.saved, self.stamp) = (saved, stamp);
        }
        if current == self.stamp {
            self.disk.warned = None;
            return None;
        }
        let Some(now) = current else {
            self.vanish();
            return Some(Change::Gone);
        };
        let first = self.disk.warned != Some(now);
        if self.dirty() {
            self.disk.warned = Some(now);
            return first.then_some(Change::Kept);
        }
        if !first && !self.disk.retry {
            return None;
        }
        match self.reload() {
            Ok(changed) => changed.then_some(Change::Reloaded),
            Err(e) => {
                // The writer may still hold the file; unsupported content will not improve.
                self.disk.retry = e.raw_os_error().is_some();
                self.disk.warned = Some(now);
                first.then_some(Change::Unreadable(e))
            }
        }
    }
    // The old text stays in the undo history. Returns whether the text changed.
    pub fn reload(&mut self) -> io::Result<bool> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| io::Error::other("This buffer has no file"))?;
        let new = Self::open(path)?;
        if new.stamp.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} no longer exists on disk", self.name()),
            ));
        }
        let changed = new.text() != self.text();
        if changed {
            let (old, text) = (self.text(), new.text());
            let same = old
                .chars()
                .zip(text.chars())
                .take_while(|(a, b)| a == b)
                .count();
            let tail = old
                .chars_at(old.len_chars())
                .reversed()
                .zip(text.chars_at(text.len_chars()).reversed())
                .take(old.len_chars().min(text.len_chars()) - same)
                .take_while(|(a, b)| a == b)
                .count();
            let carry = |pos: usize| {
                if pos <= same {
                    return (text.char_to_line(pos), pos);
                }
                if pos >= old.len_chars() - tail {
                    let pos = pos + text.len_chars() - old.len_chars();
                    return (text.char_to_line(pos), pos);
                }
                let row = old.char_to_line(pos);
                let col = pos - old.line_to_char(row);
                let row = row.min(text.len_lines() - 1);
                (row, text.line_to_char(row) + col)
            };
            let (anchor, cursor) = (carry(self.state.anchor), carry(self.pos()));
            let shift = cursor.0 as isize - self.row() as isize;
            self.checkpoint(None, self.text().char_to_line(same));
            self.crlf = new.crlf;
            self.unit = new.unit;
            self.state.text = new.state.text;
            self.goto(self.snap(anchor.1, anchor.0), false);
            self.goto(self.snap(cursor.1, cursor.0), true);
            self.top = self.top.saturating_add_signed(shift);
        }
        self.stamp = new.stamp;
        self.saved = self.state.revision;
        self.group = None;
        self.disk.settle();
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(text: &str) -> (tempfile::TempDir, PathBuf, Document) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        fs::write(&path, text).unwrap();
        let doc = Document::open(path.clone()).unwrap();
        (dir, path, doc)
    }

    #[test]
    fn clean_buffers_follow_the_file_and_the_cursor_follows_its_text() {
        let (_dir, path, mut doc) = open("one\ntwo\nthree\n");
        doc.goto(6, false);
        assert!(doc.check().is_none());
        fs::write(&path, "zero\nand\none\ntwo\nthree\n").unwrap();
        assert!(matches!(doc.check(), Some(Change::Reloaded)));
        assert_eq!((doc.row(), doc.col(), doc.dirty()), (3, 2, false));
        // Between \r and \n is not a position, however the common text lines up.
        doc.goto(3, false);
        fs::write(&path, "nada").unwrap();
        assert!(matches!(doc.check(), Some(Change::Reloaded)));
        assert_eq!(doc.pos(), 3);
        fs::write(&path, "ab\n").unwrap();
        doc.check();
        doc.goto(2, false);
        fs::write(&path, "cb\r\n").unwrap();
        assert!(matches!(doc.check(), Some(Change::Reloaded)));
        assert_eq!((doc.pos(), doc.crlf), (2, true));
        doc.history(false);
        assert!(doc.dirty());
        assert_eq!(doc.text(), "ab\n");
    }

    #[test]
    fn dirty_buffers_are_warned_about_once_per_change_and_never_touched() {
        let (_dir, path, mut doc) = open("disk");
        doc.insert("mine ");
        fs::write(&path, "changed").unwrap();
        assert!(matches!(doc.check(), Some(Change::Kept)));
        assert!(doc.check().is_none());
        fs::write(&path, "changed again").unwrap();
        assert!(matches!(doc.check(), Some(Change::Kept)));
        assert_eq!(doc.text(), "mine disk");
        assert_eq!(
            doc.save(path.clone(), false).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(doc.reload().unwrap());
        assert_eq!(
            (doc.text().to_string(), doc.dirty()),
            ("changed again".into(), false)
        );
        doc.history(false);
        assert_eq!(doc.text(), "mine disk");
    }

    #[test]
    fn a_vanished_file_leaves_an_unsaved_buffer_until_it_returns() {
        let (_dir, path, mut doc) = open("text");
        let moved = path.with_extension("moved");
        fs::rename(&path, &moved).unwrap();
        assert!(matches!(doc.check(), Some(Change::Gone)));
        assert!(doc.check().is_none());
        assert!(doc.dirty());
        assert!(doc.reload().is_err());
        assert_eq!(doc.text(), "text");
        fs::rename(&moved, &path).unwrap();
        assert!(doc.check().is_none());
        assert!(!doc.dirty());
        fs::remove_file(&path).unwrap();
        doc.check();
        doc.save(path.clone(), false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "text");
        assert!(!doc.dirty() && doc.check().is_none());
        // Content that cannot be shown never replaces the buffer.
        fs::write(&path, b"a\0b").unwrap();
        assert!(matches!(doc.check(), Some(Change::Unreadable(_))));
        assert!(doc.check().is_none());
        assert_eq!(doc.text(), "text");
    }
}
