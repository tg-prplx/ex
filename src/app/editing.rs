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
    pub(super) fn matching_bracket(&mut self) {
        let doc = self.edit();
        if let Some(at) = syntax::matching(doc, doc.pos()) {
            doc.goto(at, false);
        } else {
            self.message = "No matching bracket at cursor".into();
        }
    }
}
