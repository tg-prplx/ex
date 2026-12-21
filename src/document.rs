use std::{
    borrow::Cow,
    collections::VecDeque,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Write},
    ops::Range,
    path::{Path, PathBuf},
    time::SystemTime,
};

use ropey::{Rope, RopeBuilder, RopeSlice};
use tempfile::NamedTempFile;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};
use unicode_width::UnicodeWidthStr;

pub const TAB: usize = 4;

pub fn width(g: &str, x: usize) -> usize {
    if g == "\t" {
        TAB - x % TAB
    } else {
        g.width().max(1)
    }
}

pub fn column(s: &str) -> usize {
    s.graphemes(true).fold(0, |x, g| x + width(g, x))
}

pub fn as_str(slice: RopeSlice<'_>) -> Cow<'_, str> {
    match slice.as_str() {
        Some(s) => Cow::Borrowed(s),
        None => Cow::Owned(slice.to_string()),
    }
}

// A grapheme (including CRLF) can span multiple rope chunks.
fn step(text: &Rope, pos: usize, forward: bool) -> usize {
    let byte = text.char_to_byte(pos);
    let mut cursor = GraphemeCursor::new(byte, text.len_bytes(), true);
    let (mut chunk, mut offset, ..) = text.chunk_at_byte(byte);
    loop {
        let result = if forward {
            cursor.next_boundary(chunk, offset)
        } else {
            cursor.prev_boundary(chunk, offset)
        };
        let at = match result {
            Ok(Some(n)) => return text.byte_to_char(n),
            Ok(None) => return pos,
            Err(GraphemeIncomplete::NextChunk) => offset + chunk.len(),
            Err(GraphemeIncomplete::PrevChunk) => offset - 1,
            Err(GraphemeIncomplete::PreContext(n)) => {
                let (ctx, start, ..) = text.chunk_at_byte(n - 1);
                cursor.provide_context(&ctx[..n - start], start);
                continue;
            }
            Err(GraphemeIncomplete::InvalidOffset) => unreachable!(),
        };
        (chunk, offset, ..) = text.chunk_at_byte(at);
    }
}

#[derive(Clone, Default)]
struct State {
    text: Rope,
    cursor: usize,
    anchor: usize,
    revision: u64,
}

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Typing,
    Backspace,
}

#[derive(Default)]
pub struct Document {
    pub path: Option<PathBuf>,
    pub top: usize,
    pub left: usize,
    pub crlf: bool,
    pub reparse_from: usize,
    stamp: Option<(SystemTime, u64)>,
    state: State,
    preferred_col: Option<usize>,
    tabstops: Vec<Range<usize>>,
    paired_at: Option<(u64, usize)>,
    undo: VecDeque<State>,
    redo: Vec<State>,
    group: Option<Group>,
    saved: u64,
    revision: u64,
}

pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            let path = std::path::absolute(path)?;
            match (path.parent(), path.file_name()) {
                (Some(dir), Some(name)) => Ok(dir.canonicalize()?.join(name)),
                _ => Err(e),
            }
        }
        result => result,
    }
}

fn stamp(meta: &fs::Metadata) -> io::Result<(SystemTime, u64)> {
    Ok((meta.modified()?, meta.len()))
}

impl Document {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let mut doc = Self::default();
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {
                let text = Rope::from_reader(BufReader::new(File::open(&path)?))?;
                if text.bytes().take(8192).any(|b| b == 0) {
                    return Err(io::Error::other("Binary file"));
                }
                doc.stamp = Some(stamp(&meta)?);
                let first = text.line(0);
                doc.crlf = first.len_chars() >= 2 && first.slice(first.len_chars() - 2..) == "\r\n";
                doc.state.text = text;
            }
            Ok(_) => return Err(io::Error::other("Not a regular file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        doc.path = Some(path);
        Ok(doc)
    }

    pub fn save(&mut self, path: PathBuf, overwrite: bool) -> io::Result<()> {
        let meta = match fs::metadata(&path) {
            Ok(m) if m.is_file() => Some(m),
            Ok(_) => return Err(io::Error::other("Not a regular file")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let current = meta.as_ref().map(stamp).transpose()?;
        let same = self.path.as_ref() == Some(&path);
        if !overwrite
            && (if same {
                current != self.stamp
            } else {
                meta.is_some()
            })
        {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "File exists or changed on disk",
            ));
        }
        let tmp = NamedTempFile::new_in(path.parent().unwrap())?;
        {
            let mut out = BufWriter::new(tmp.as_file());
            self.text().write_to(&mut out)?;
            out.flush()?;
        }
        if let Some(meta) = meta {
            if meta.permissions().readonly() {
                return Err(io::Error::other("Read-only file"));
            }
            tmp.as_file().set_permissions(meta.permissions())?;
        }
        tmp.as_file().sync_all()?;
        let file = if current.is_some() {
            tmp.persist(&path)?
        } else {
            tmp.persist_noclobber(&path)?
        };
        self.stamp = Some(stamp(&file.metadata()?)?);
        self.path = Some(path);
        self.saved = self.state.revision;
        self.group = None;
        Ok(())
    }

    pub fn name(&self) -> &str {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .unwrap_or("Untitled")
    }
    pub fn revision(&self) -> u64 {
        self.state.revision
    }

    // Server edits refer to one immutable snapshot. Validate the entire batch before
    // touching the buffer, then work backwards so offsets stay valid.
    pub fn apply_edits(&mut self, mut edits: Vec<(Range<usize>, String)>) -> io::Result<()> {
        if edits.is_empty() {
            return Ok(());
        }
        edits.sort_by_key(|(r, _)| (r.start, r.end));
        let mut end = 0;
        for (r, _) in &edits {
            if r.start < end || r.start > r.end || r.end > self.len() {
                return Err(io::Error::other("Invalid or overlapping text edits"));
            }
            end = r.end;
        }
        self.checkpoint(None, self.text().char_to_line(edits[0].0.start));
        let mut pos = self.pos();
        for (range, text) in edits.into_iter().rev() {
            if pos >= range.start {
                pos = range.start + text.chars().count() + pos.saturating_sub(range.end);
            }
            let at = range.start;
            self.state.text.remove(range);
            self.state.text.insert(at, &text);
        }
        self.goto(pos, false);
        Ok(())
    }

    pub fn dirty(&self) -> bool {
        self.saved != self.state.revision
    }
    pub fn text(&self) -> &Rope {
        &self.state.text
    }
    pub fn len(&self) -> usize {
        self.text().len_chars()
    }
    pub fn pos(&self) -> usize {
        self.state.cursor
    }
    pub fn row(&self) -> usize {
        self.text().char_to_line(self.pos())
    }
    pub fn start(&self, row: usize) -> usize {
        self.text().line_to_char(row)
    }
    pub fn eol(&self) -> &'static str {
        if self.crlf { "\r\n" } else { "\n" }
    }
    pub fn line(&self, row: usize) -> RopeSlice<'_> {
        let line = self.text().line(row);
        let mut n = line.len_chars();
        if n > 0 && line.char(n - 1) == '\n' {
            n -= 1;
            if n > 0 && line.char(n - 1) == '\r' {
                n -= 1;
            }
        }
        line.slice(..n)
    }
    pub fn col(&self) -> usize {
        let prefix = self.text().slice(self.start(self.row())..self.pos());
        if prefix.len_bytes() == prefix.len_chars()
            && !prefix.chunks().any(|s| s.as_bytes().contains(&b'\t'))
        {
            return prefix.len_bytes();
        }
        column(&as_str(prefix))
    }
    pub fn at(&self, row: usize, x: usize) -> usize {
        if row >= self.text().len_lines() {
            return self.len();
        }
        let mut pos = self.start(row);
        let mut col = 0;
        for g in as_str(self.line(row)).graphemes(true) {
            col += width(g, col);
            if col > x {
                break;
            }
            pos += g.chars().count();
        }
        pos
    }
    pub fn selection(&self) -> Range<usize> {
        let a = self.state.anchor;
        a.min(self.pos())..a.max(self.pos())
    }
    pub fn select(&mut self, range: Range<usize>) {
        self.goto(range.start, false);
        self.goto(range.end, true);
    }
    pub fn goto(&mut self, pos: usize, extend: bool) {
        self.tabstops.clear();
        self.paired_at = None;
        self.group = None;
        self.preferred_col = None;
        self.state.cursor = pos;
        if !extend {
            self.state.anchor = pos;
        }
    }
    pub fn vertical(&mut self, delta: isize, extend: bool) {
        let col = self.preferred_col.unwrap_or_else(|| self.col());
        let row = self
            .row()
            .saturating_add_signed(delta)
            .min(self.text().len_lines() - 1);
        self.goto(self.at(row, col), extend);
        self.preferred_col = Some(col);
    }
    fn neighbor(&self, forward: bool, word: bool) -> usize {
        let mut pos = step(self.text(), self.pos(), forward);
        if word {
            while pos > 0 && pos < self.len() {
                let a = self.text().char(pos - 1);
                let b = self.text().char(pos);
                if (a.is_whitespace() && !b.is_whitespace())
                    || (!a.is_whitespace()
                        && !b.is_whitespace()
                        && (a.is_alphanumeric() || a == '_') != (b.is_alphanumeric() || b == '_'))
                {
                    break;
                }
                pos = step(self.text(), pos, forward);
            }
        }
        pos
    }
    pub fn horizontal(&mut self, forward: bool, word: bool, extend: bool) {
        let sel = self.selection();
        let pos = if extend || sel.is_empty() {
            self.neighbor(forward, word)
        } else if forward {
            sel.end
        } else {
            sel.start
        };
        self.goto(pos, extend);
    }

    // Rope clones share all unmodified nodes; an undo entry is a snapshot, not a file copy.
    fn checkpoint(&mut self, group: Option<Group>, first_row: usize) {
        self.reparse_from = self.reparse_from.min(first_row);
        if group.is_none() || group != self.group {
            if self.undo.len() == 512 {
                self.undo.pop_front();
            }
            self.undo.push_back(self.state.clone());
        }
        self.group = group;
        self.redo.clear();
        self.preferred_col = None;
        self.revision += 1;
        self.state.revision = self.revision;
    }
    pub fn history(&mut self, redo: bool) {
        self.tabstops.clear();
        self.paired_at = None;
        let next = if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        };
        if let Some(next) = next {
            self.reparse_from = 0;
            let old = std::mem::replace(&mut self.state, next);
            if redo {
                self.undo.push_back(old);
            } else {
                self.redo.push(old);
            }
            self.group = None;
            self.preferred_col = None;
        }
    }
    fn replace(&mut self, range: Range<usize>, s: &str, group: Option<Group>) {
        if range.is_empty() && s.is_empty() {
            return;
        }
        let start = range.start;
        let inserted = s.chars().count();
        if self
            .tabstops
            .iter()
            .any(|r| r.start < range.end && r.end > start)
        {
            self.tabstops.clear();
        }
        for r in &mut self.tabstops {
            if r.start >= range.end {
                r.start = r.start - range.len() + inserted;
                r.end = r.end - range.len() + inserted;
            }
        }
        self.checkpoint(group, self.text().char_to_line(start));
        if !range.is_empty() {
            self.state.text.remove(range);
        }
        if !s.is_empty() {
            self.state.text.insert(start, s);
        }
        self.state.cursor = start + inserted;
        self.state.anchor = self.pos();
    }
    pub fn insert(&mut self, s: &str) {
        self.replace(self.selection(), s, None);
    }
    pub fn paste(&mut self, s: &str) {
        if s.contains(['\n', '\r']) {
            let s = s.replace("\r\n", "\n").replace('\r', "\n");
            if self.crlf {
                self.insert(&s.replace('\n', "\r\n"));
            } else {
                self.insert(&s);
            }
        } else {
            self.insert(s);
        }
    }
    pub fn type_char(&mut self, c: char, code: bool) {
        let sel = self.selection();
        if code {
            let next = self.text().get_char(sel.end);
            if sel.is_empty() && ")]}\"'`".contains(c) && next == Some(c) {
                self.goto(sel.end + 1, false);
                return;
            }
            let close = match c {
                '(' => Some(')'),
                '[' => Some(']'),
                '{' => Some('}'),
                '"' | '\'' | '`' => Some(c),
                _ => None,
            };
            let apostrophe =
                c == '\'' && sel.start > 0 && self.text().char(sel.start - 1).is_alphanumeric();
            if let Some(pair) = close
                && (!sel.is_empty()
                    || (!apostrophe
                        && next.is_none_or(|n| n.is_whitespace() || ")]}:,;".contains(n))))
            {
                let wrapped = format!("{c}{}{pair}", self.text().slice(sel.clone()));
                self.insert(&wrapped);
                self.select(sel.start + 1..sel.end + 1);
                if sel.is_empty() {
                    self.paired_at = Some((self.revision(), self.pos()));
                }
                return;
            }
        }
        let group = (!c.is_whitespace()).then_some(Group::Typing);
        self.replace(sel, c.encode_utf8(&mut [0; 4]), group);
    }
    pub fn delete(&mut self, forward: bool, word: bool) {
        let mut sel = self.selection();
        if !sel.is_empty() {
            self.insert("");
            return;
        }
        if !forward && !word && self.paired_at == Some((self.revision(), self.pos())) {
            self.replace(sel.start - 1..sel.end + 1, "", None);
            return;
        }
        if forward {
            sel.end = self.neighbor(true, word);
        } else {
            sel.start = self.neighbor(false, word);
        }
        self.replace(sel, "", (!forward && !word).then_some(Group::Backspace));
    }
    pub fn newline(&mut self) {
        let sel = self.selection();
        let start = self.start(self.text().char_to_line(sel.start));
        let indent: String = self
            .text()
            .slice(start..sel.start)
            .chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .collect();
        let left = sel.start.checked_sub(1).map(|p| self.text().char(p));
        let right = self.text().get_char(sel.end);
        let mut line = format!("{}{indent}", self.eol());
        if matches!(left, Some('{' | '[' | '(' | ':')) {
            line.push_str(if indent.starts_with('\t') {
                "\t"
            } else {
                "    "
            });
        }
        let pos = sel.start + line.chars().count();
        if matches!(
            (left, right),
            (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')'))
        ) {
            line.push_str(self.eol());
            line.push_str(&indent);
        }
        self.insert(&line);
        self.goto(pos, false);
    }
    pub fn line_range(&self) -> Range<usize> {
        self.start(self.row())..self.start(self.row() + 1)
    }
    pub fn duplicate(&mut self) {
        let mut range = self.selection();
        let whole = range.is_empty();
        if whole {
            range = self.line_range();
        }
        let mut s = self.text().slice(range.clone()).to_string();
        if whole && !s.ends_with('\n') {
            s.insert_str(0, self.eol());
        }
        let pos = self.pos() + s.chars().count();
        self.replace(range.end..range.end, &s, None);
        self.goto(pos, false);
    }
    fn selected_rows(&self) -> (usize, usize) {
        let sel = self.selection();
        (
            self.text().char_to_line(sel.start),
            self.text()
                .char_to_line(sel.end.saturating_sub(1).max(sel.start)),
        )
    }
    pub fn move_lines(&mut self, down: bool) {
        let (first, last) = self.selected_rows();
        if (!down && first == 0) || (down && last + 1 == self.text().len_lines()) {
            return;
        }
        let first = if down { first } else { first - 1 };
        let last = if down { last + 1 } else { last };
        let split = if down { last } else { first + 1 };
        let start = self.start(first);
        let mid = self.start(split);
        let before_break = self.start(split - 1) + self.line(split - 1).len_chars();
        let end = self.start(last) + self.line(last).len_chars();
        let mut selection = self.selection();
        let shift = if down {
            (end - before_break) as isize
        } else {
            -((mid - start) as isize)
        };
        let s = format!(
            "{}{}{}",
            self.text().slice(mid..end),
            self.text().slice(before_break..mid),
            self.text().slice(start..before_break)
        );
        self.replace(start..end, &s, None);
        selection.start = selection.start.saturating_add_signed(shift);
        selection.end = selection.end.saturating_add_signed(shift).min(self.len());
        self.select(selection);
    }
    pub fn comment(&mut self, marker: &str) {
        let (first, last) = self.selected_rows();
        let mut lines = Vec::new();
        let mut uncomment = true;
        for row in first..=last {
            let line = self.line(row);
            let indent = line.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
            if indent == line.len_chars() && first != last {
                continue;
            }
            let tail = line.slice(indent..);
            let marked = tail.chars().take(marker.len()).eq(marker.chars());
            uncomment &= marked;
            let n = marker.len() + usize::from(tail.get_char(marker.len()) == Some(' '));
            lines.push((self.start(row) + indent, n));
        }
        if lines.is_empty() {
            return;
        }
        let mut sel = self.selection();
        let prefix = format!("{marker} ");
        self.checkpoint(None, first);
        for (at, n) in lines.into_iter().rev() {
            if uncomment {
                self.state.text.remove(at..at + n);
            } else {
                self.state.text.insert(at, &prefix);
            }
            for pos in [&mut sel.start, &mut sel.end] {
                if *pos >= at {
                    *pos = if uncomment {
                        pos.saturating_sub(n).max(at)
                    } else {
                        *pos + prefix.len()
                    };
                }
            }
        }
        self.select(sel);
    }
    pub fn set_tabstops(&mut self, stops: Vec<Range<usize>>) {
        self.tabstops = stops;
        self.next_tabstop();
    }
    pub fn in_snippet(&self) -> bool {
        !self.tabstops.is_empty()
    }
    fn next_tabstop(&mut self) {
        if let Some(range) = self.tabstops.pop() {
            let rest = std::mem::take(&mut self.tabstops);
            self.select(range);
            self.tabstops = rest;
        }
    }
    pub fn indent(&mut self, outdent: bool) {
        if !outdent && self.in_snippet() {
            self.next_tabstop();
            return;
        }
        let sel = self.selection();
        if !outdent && sel.is_empty() {
            self.insert(&"    "[..TAB - self.col() % TAB]);
            return;
        }
        let (first, last) = self.selected_rows();
        let mut updated = sel;
        let mut changed = false;
        for row in (first..=last).rev() {
            let at = self.start(row);
            let n = if outdent {
                if self.text().get_char(at) == Some('\t') {
                    1
                } else {
                    self.line(row)
                        .chars()
                        .take(TAB)
                        .take_while(|&c| c == ' ')
                        .count()
                }
            } else {
                TAB
            };
            if n == 0 {
                continue;
            }
            if !changed {
                self.checkpoint(None, first);
                changed = true;
            }
            if outdent {
                self.state.text.remove(at..at + n);
            } else {
                self.state.text.insert(at, "    ");
            }
            for pos in [&mut updated.start, &mut updated.end] {
                if *pos >= at {
                    *pos = if outdent {
                        pos.saturating_sub(n).max(at)
                    } else {
                        *pos + n
                    };
                }
            }
        }
        self.select(updated);
    }

    pub fn find(&mut self, query: &str, backwards: bool) -> bool {
        if query.is_empty() {
            return false;
        }
        let sel = self.selection();
        let pattern = Pattern::new(query);
        let found = if backwards {
            pattern
                .positions(self.text().slice(..sel.start))
                .last()
                .or_else(|| pattern.positions(self.text().slice(..)).last())
        } else {
            pattern
                .positions(self.text().slice(sel.end..))
                .next()
                .map(|pos| pos + sel.end)
                .or_else(|| pattern.positions(self.text().slice(..)).next())
        };
        if let Some(at) = found {
            self.select(at..at + pattern.chars.len());
            true
        } else {
            false
        }
    }
    pub fn replace_all(&mut self, query: &str, value: &str) -> usize {
        if query.is_empty() || query == value {
            return 0;
        }
        let pattern = Pattern::new(query);
        let mut builder = RopeBuilder::new();
        let mut end = 0;
        let mut count = 0;
        let mut first = None;
        for at in pattern.positions(self.text().slice(..)) {
            first.get_or_insert(at);
            for chunk in self.text().slice(end..at).chunks() {
                builder.append(chunk);
            }
            builder.append(value);
            end = at + pattern.chars.len();
            count += 1;
        }
        if let Some(pos) = first {
            for chunk in self.text().slice(end..).chunks() {
                builder.append(chunk);
            }
            self.checkpoint(None, self.text().char_to_line(pos));
            self.state.text = builder.finish();
            self.goto(pos + value.chars().count(), false);
        }
        count
    }
}

// Stream non-overlapping literal matches across chunk boundaries in linear time.
struct Pattern {
    chars: Vec<char>,
    prefix: Vec<usize>,
}
impl Pattern {
    fn new(query: &str) -> Self {
        let chars: Vec<_> = query.chars().collect();
        let mut prefix = vec![0; chars.len()];
        for i in 1..chars.len() {
            let mut j = prefix[i - 1];
            while j > 0 && chars[i] != chars[j] {
                j = prefix[j - 1];
            }
            prefix[i] = j + usize::from(chars[i] == chars[j]);
        }
        Self { chars, prefix }
    }
    fn positions<'a>(&'a self, text: RopeSlice<'a>) -> impl Iterator<Item = usize> + 'a {
        let mut n = 0;
        text.chars().enumerate().filter_map(move |(i, c)| {
            while n > 0 && self.chars[n] != c {
                n = self.prefix[n - 1];
            }
            n += usize::from(self.chars[n] == c);
            if n == self.chars.len() {
                n = 0;
                Some(i + 1 - self.chars.len())
            } else {
                None
            }
        })
    }
}
