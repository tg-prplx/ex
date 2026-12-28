//! Lines of the open buffer that differ from the Git index.
use crate::document::Document;
use ropey::Rope;
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
use std::{
    io,
    ops::Range,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 4 << 20;
const PAUSE: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Added,
    Modified,
    // Lines were removed just above this one, or below the last one.
    Deleted,
}

#[derive(Debug, PartialEq)]
pub struct Hunk {
    pub rows: Range<usize>,
    pub old: Vec<String>,
}

// File, buffer revision and Git snapshot.
type Key = (PathBuf, u64, u64);
// Index contents, None when Git does not track the file.
type Base = Option<Arc<String>>;

#[derive(Default)]
pub struct Changes {
    rx: Option<Receiver<(Base, Vec<Hunk>)>>,
    wanted: Option<(Key, Instant)>,
    running: Option<Key>,
    done: Option<Key>,
    base: Base,
    hunks: Vec<Hunk>,
}
impl Changes {
    pub fn busy(&self) -> bool {
        self.wanted.is_some() || self.rx.is_some()
    }
    pub fn poll(&mut self, doc: &Document, snapshot: u64) -> bool {
        let mut redraw = false;
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok((base, hunks)) => {
                    self.rx = None;
                    self.done = self.running.take();
                    self.base = base;
                    redraw = self.hunks != hunks;
                    self.hunks = hunks;
                }
                Err(TryRecvError::Empty) => (),
                Err(TryRecvError::Disconnected) => {
                    self.rx = None;
                    self.done = self.running.take();
                }
            }
        }
        // The first snapshot is still on its way.
        let Some(path) = doc.path.as_ref().filter(|_| snapshot > 0) else {
            self.wanted = None;
            return redraw;
        };
        let same = |key: &Option<Key>| {
            key.as_ref()
                .is_some_and(|(p, r, s)| p == path && *r == doc.revision() && *s == snapshot)
        };
        if same(&self.done) || same(&self.running) {
            self.wanted = None;
            return redraw;
        }
        let key = (path.clone(), doc.revision(), snapshot);
        let since = match &self.wanted {
            Some((wanted, since)) if *wanted == key => *since,
            _ => Instant::now(),
        };
        let known = self
            .done
            .as_ref()
            .is_some_and(|(p, _, s)| p == path && *s == snapshot);
        if self.rx.is_some() || (known && since.elapsed() < PAUSE) {
            self.wanted = Some((key, since));
            return redraw;
        }
        let base = known.then(|| self.base.clone());
        let (file, text) = (path.clone(), doc.text().clone());
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let base = base.unwrap_or_else(|| index(&file).map(Arc::new));
            let hunks = base.as_ref().map_or_else(Vec::new, |b| diff(b, &text));
            let _ = tx.send((base, hunks));
        });
        self.rx = Some(rx);
        self.running = Some(key);
        self.wanted = None;
        redraw
    }
    // Slightly stale marks are fine while typing, marks of another file are not.
    fn hunks(&self, doc: &Document) -> &[Hunk] {
        match (&self.done, &doc.path) {
            (Some((file, ..)), Some(path)) if file == path => &self.hunks,
            _ => &[],
        }
    }
    pub fn mark(&self, doc: &Document, row: usize) -> Option<Mark> {
        let hunks = self.hunks(doc);
        let last = doc.text().len_lines() - 1;
        let at = hunks.partition_point(|h| h.rows.end.max(h.rows.start + 1) <= row);
        // A deletion after the last line has no line of its own.
        let hunk = hunks.get(at).filter(|h| h.rows.start.min(last) <= row)?;
        Some(if hunk.rows.is_empty() {
            Mark::Deleted
        } else if hunk.old.is_empty() {
            Mark::Added
        } else {
            Mark::Modified
        })
    }
    pub fn next(&self, doc: &Document, backwards: bool) -> Option<usize> {
        let last = doc.text().len_lines() - 1;
        let mut rows = self.hunks(doc).iter().map(|h| h.rows.start.min(last));
        let row = doc.row();
        if backwards {
            let rows: Vec<_> = rows.collect();
            rows.iter()
                .rev()
                .find(|&&r| r < row)
                .or(rows.last())
                .copied()
        } else {
            let first = rows.clone().next();
            rows.find(|&r| r > row).or(first)
        }
    }
    pub fn revert(&self, doc: &mut Document) -> io::Result<()> {
        let current = self.done.as_ref().is_some_and(|(p, r, _)| {
            Some(p) == doc.path.as_ref() && *r == doc.revision() && self.rx.is_none()
        });
        if !current {
            return Err(io::Error::other("Still comparing with Git, try again"));
        }
        let (row, last) = (doc.row(), doc.text().len_lines() - 1);
        let hunk = self
            .hunks
            .iter()
            .find(|h| h.rows.contains(&row) || (h.rows.is_empty() && h.rows.start.min(last) == row))
            .ok_or_else(|| io::Error::other("No Git change on this line"))?;
        doc.apply_edits(vec![restore(doc, hunk)])
    }
}

fn restore(doc: &Document, hunk: &Hunk) -> (Range<usize>, String) {
    let (rows, eol) = (&hunk.rows, doc.eol());
    if rows.end < doc.text().len_lines() {
        let text = hunk.old.iter().map(|l| format!("{l}{eol}")).collect();
        return (doc.start(rows.start)..doc.start(rows.end), text);
    }
    // The last line has no break of its own, so work with the one before it.
    if rows.start > 0 {
        let from = doc.start(rows.start - 1) + doc.line(rows.start - 1).len_chars();
        let text = hunk.old.iter().map(|l| format!("{eol}{l}")).collect();
        return (from..doc.len(), text);
    }
    (0..doc.len(), hunk.old.join(eol))
}

fn index(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let out = crate::platform::command("git", None)
        .ok()?
        .args(["cat-file", "blob", &format!(":./{name}")])
        .current_dir(path.parent()?)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.len() > MAX_BYTES {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

// Line endings are ignored: Git may convert them on checkout.
fn lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}
fn diff(base: &str, text: &Rope) -> Vec<Hunk> {
    if text.len_bytes() > MAX_BYTES {
        return Vec::new();
    }
    let text = text.to_string();
    let (old, new) = (lines(base), lines(&text));
    let deadline = Instant::now() + Duration::from_millis(500);
    capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(deadline))
        .into_iter()
        .filter(|op| !matches!(op, DiffOp::Equal { .. }))
        .map(|op| Hunk {
            rows: op.new_range(),
            old: old[op.old_range()].iter().map(|l| l.to_string()).collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare(base: &str, text: &str) -> (Document, Changes) {
        let mut doc = Document::default();
        doc.path = Some("file".into());
        doc.crlf = text.contains("\r\n");
        doc.insert(text);
        let changes = Changes {
            done: Some(("file".into(), doc.revision(), 1)),
            hunks: diff(base, doc.text()),
            ..Changes::default()
        };
        (doc, changes)
    }

    #[test]
    fn marks_follow_the_kind_of_change() {
        use Mark::*;
        let (doc, changes) = compare("a\nb\nc\nd\n", "a\r\nB\r\nc\r\nd\r\nnew\r\n");
        let marks: Vec<_> = (0..6).map(|r| changes.mark(&doc, r)).collect();
        assert_eq!(marks, [None, Some(Modified), None, None, Some(Added), None]);
        let (doc, changes) = compare("a\nb\nc", "a\nc");
        assert_eq!(changes.mark(&doc, 1), Some(Deleted));
        assert_eq!(changes.mark(&doc, 0), None);
        let (doc, changes) = compare("a\nb\nc", "a");
        assert_eq!(changes.mark(&doc, 0), Some(Deleted));
        assert!(compare("a\nb\n", "a\r\nb\r\n").1.hunks.is_empty());
    }

    #[test]
    fn reverting_every_change_restores_the_index() {
        for (base, text) in [
            ("a\nb\nc\nd\n", "a\nB\nc\nd\nnew\n"),
            ("a\nb\nc", "a\nc"),
            ("a\nb\nc", "a"),
            ("a", "a\nb\nc"),
            ("a\nb\n", "a\nb"),
            ("a\nb", "a\nb\n"),
            ("one\ntwo", "three"),
            ("ю\nя\n", ""),
            ("x\ny\nz\n", "new\nx\nz\n"),
        ] {
            for crlf in [false, true] {
                let convert = |s: &str| {
                    if crlf {
                        s.replace('\n', "\r\n")
                    } else {
                        s.into()
                    }
                };
                let (mut doc, mut changes) = compare(base, &convert(text));
                doc.crlf = crlf;
                while let Some(row) = changes.next(&doc, false) {
                    doc.goto(doc.start(row), false);
                    changes.revert(&mut doc).unwrap();
                    changes.hunks = diff(base, doc.text());
                    changes.done = Some(("file".into(), doc.revision(), 1));
                }
                assert_eq!(doc.text(), convert(base).as_str(), "{base:?} {text:?}");
            }
        }
    }

    #[test]
    fn stale_comparisons_are_not_reverted() {
        let (mut doc, changes) = compare("a\nb", "a\nc");
        doc.insert("!");
        assert!(changes.revert(&mut doc).is_err());
        assert_eq!(doc.text(), "a\nc!");
    }
}
