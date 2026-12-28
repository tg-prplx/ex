use super::*;
use crate::document::Matcher;

impl App {
    pub(super) fn search(&mut self, backwards: bool) -> io::Result<()> {
        if self.query.is_empty() {
            self.prompt(Kind::Search);
            return Ok(());
        }
        let matcher = Matcher::new(&self.query, self.find)?;
        self.message = match self.edit().find(&matcher, backwards) {
            Some(found) => format!(
                "{}   F3 next   Shift+F3 previous   Esc clear",
                found.label()
            ),
            None => "No matches".into(),
        };
        Ok(())
    }
    // Keep the dialog and its text when the pattern is invalid.
    pub(super) fn set_query(&mut self, kind: Kind, query: String) -> io::Result<()> {
        if let Err(e) = Matcher::new(&query, self.find) {
            self.prompt(kind);
            self.dialog.as_mut().unwrap().insert(&query);
            return Err(e);
        }
        self.query = query;
        Ok(())
    }
    pub(super) fn replace_all(&mut self, value: &str) -> io::Result<()> {
        let matcher = Matcher::new(&self.query, self.find)?;
        let count = self.edit().replace_all(&matcher, value);
        self.message = format!("Replaced {count} matches");
        Ok(())
    }
    pub(super) fn find_option(&mut self, action: Action) {
        let (name, on) = match action {
            FindCase => ("Match case", &mut self.find.case),
            FindWord => ("Whole word", &mut self.find.word),
            _ => ("Regular expression", &mut self.find.regex),
        };
        *on = !*on;
        self.message = format!("{name}: {}", if *on { "on" } else { "off" });
    }
    pub(super) fn edit_lines(&mut self, action: Action) {
        let doc = self.edit();
        let message = match action {
            DeleteLine => {
                doc.delete_lines();
                ""
            }
            JoinLines if !doc.join_lines() => "No line below to join",
            SortLines if !doc.sort_lines() => "Select at least two lines to sort",
            Uppercase | Lowercase if !doc.change_case(action == Uppercase) => {
                "Select text to change its case"
            }
            TrimLines => match doc.trim_trailing() {
                0 => "No trailing whitespace",
                n => {
                    self.message = format!("Trimmed {n} {}", if n == 1 { "line" } else { "lines" });
                    return;
                }
            },
            LineEndings => {
                doc.toggle_eol();
                if doc.crlf {
                    "Line endings: CRLF"
                } else {
                    "Line endings: LF"
                }
            }
            _ => "",
        };
        self.message = message.into();
    }
    pub(super) fn go_to_change(&mut self, backwards: bool) {
        let doc = &self.docs[self.active];
        match self.changes.next(doc, backwards) {
            Some(row) => {
                let pos = doc.start(row);
                self.edit().goto(pos, false);
            }
            None => self.message = "No Git changes in this file".into(),
        }
    }
    pub(super) fn save_all(&mut self) -> io::Result<()> {
        let mut saved = 0;
        let mut failed = Vec::new();
        for doc in self.docs.iter_mut().filter(|d| d.dirty()) {
            // Untitled buffers need a name, so they stay as they are.
            let Some(path) = doc.path.clone() else {
                failed.push("Untitled needs a name (F2)".into());
                continue;
            };
            match doc.save(path, false) {
                Ok(()) => {
                    saved += 1;
                    self.lsp.flush(doc, true);
                }
                Err(e) => failed.push(format!("{}: {e}", doc.name())),
            }
        }
        if saved > 0 {
            self.git.refresh();
        }
        if !failed.is_empty() {
            return Err(io::Error::other(failed.join("   ")));
        }
        self.message = format!(
            "Saved {saved} {}",
            if saved == 1 { "file" } else { "files" }
        );
        Ok(())
    }
    // Compute every edit before changing any buffer. Files that were closed open as
    // unsaved tabs, so nothing reaches the disk without a save.
    pub(super) fn renamed(&mut self, value: &serde_json::Value) -> io::Result<()> {
        let mut open = Vec::new();
        let mut closed = Vec::new();
        for (path, edits) in crate::lsp::workspace_edit(value)? {
            let path = resolve(&path)?;
            if let Some(i) = self
                .docs
                .iter()
                .position(|d| d.path.as_ref() == Some(&path))
            {
                open.push((i, crate::lsp::edits(&self.docs[i], &edits)?));
            } else if path.is_file() {
                let mut doc = Document::open(path)?;
                doc.apply_edits(crate::lsp::edits(&doc, &edits)?)?;
                closed.push(doc);
            } else {
                return Err(io::Error::other(format!("{} is missing", path.display())));
            }
        }
        let count = open.len() + closed.len();
        if count == 0 {
            self.message = "Nothing to rename".into();
            return Ok(());
        }
        for (i, edits) in &open {
            self.docs[*i].check_edits(edits)?;
        }
        for (i, edits) in open {
            self.docs[i].apply_edits(edits)?;
            self.lsp.flush(&self.docs[i], false);
        }
        self.docs.extend(closed);
        self.message = format!(
            "Renamed in {count} {}   Alt+S save all",
            if count == 1 { "file" } else { "files" }
        );
        Ok(())
    }
    pub(super) fn matching_bracket(&mut self) {
        let doc = self.edit();
        if let Some(at) = syntax::matching(doc, doc.pos()) {
            doc.goto(at, false);
        } else {
            self.message = "No matching bracket at cursor".into();
        }
    }
}
