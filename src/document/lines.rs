use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Indent {
    pub tabs: bool,
    pub width: usize,
}
impl Default for Indent {
    fn default() -> Self {
        Self {
            tabs: false,
            width: TAB,
        }
    }
}
impl Indent {
    pub fn text(self) -> String {
        if self.tabs {
            "\t".into()
        } else {
            " ".repeat(self.width)
        }
    }
    pub fn label(self) -> String {
        if self.tabs {
            "Tabs".into()
        } else {
            format!("Spaces: {}", self.width)
        }
    }
    // Count how far lines step in from the previous one; odd steps are comment or
    // argument alignment.
    pub fn detect(text: &Rope) -> Self {
        let (mut tabs, mut spaces, mut previous) = (0, 0, 0);
        let mut steps = [(4, 0), (2, 0), (8, 0)];
        for line in text.lines().take(10_000) {
            let n = line.chars().take_while(|&c| c == ' ').count();
            match line.get_char(n) {
                None | Some('\r' | '\n') => continue,
                Some('\t') if n == 0 => tabs += 1,
                _ if n % 2 == 0 => {
                    spaces += usize::from(n > 0);
                    if let Some((_, count)) = steps.iter_mut().find(|(w, _)| previous + w == n) {
                        *count += 1;
                    }
                    previous = n;
                }
                _ => (),
            }
        }
        if tabs > spaces {
            return Self {
                tabs: true,
                width: TAB,
            };
        }
        let mut best = steps[0];
        for step in steps {
            if step.1 > best.1 {
                best = step;
            }
        }
        Self {
            tabs: false,
            width: best.0,
        }
    }
}

impl Document {
    // Rebuild the text from sorted, disjoint edits, keeping the selection and its direction.
    fn rewrite(&mut self, edits: &[(Range<usize>, &str)]) {
        let Some((first, _)) = edits.first() else {
            return;
        };
        let mut builder = RopeBuilder::new();
        let mut end = 0;
        for (range, s) in edits {
            for chunk in self.text().slice(end..range.start).chunks() {
                builder.append(chunk);
            }
            builder.append(s);
            end = range.end;
        }
        for chunk in self.text().slice(end..).chunks() {
            builder.append(chunk);
        }
        let shift = |pos: usize| {
            edits
                .iter()
                .take_while(|(r, _)| r.start < pos)
                .fold(pos, |at, (r, s)| {
                    at + s.chars().count() - (r.end.min(pos) - r.start)
                })
        };
        let (anchor, cursor) = (shift(self.state.anchor), shift(self.pos()));
        self.checkpoint(None, self.text().char_to_line(first.start));
        self.state.text = builder.finish();
        self.goto(anchor, false);
        self.goto(cursor, true);
    }
    pub fn toggle_eol(&mut self) {
        let crlf = !self.crlf;
        let mut edits = Vec::new();
        let mut previous = '\0';
        for (i, c) in self.text().chars().enumerate() {
            if c == '\n' && (previous == '\r') != crlf {
                edits.push(if crlf { (i..i, "\r") } else { (i - 1..i, "") });
            }
            previous = c;
        }
        // The checkpoint must record the old setting. Without line breaks there is no text
        // change to undo, only a new default for the next one.
        self.rewrite(&edits);
        self.crlf = crlf;
    }
    pub fn trim_trailing(&mut self) -> usize {
        let mut edits = Vec::new();
        let mut start = 0;
        for line in self.text().lines() {
            let next = start + line.len_chars();
            let (mut end, mut chars) = (next, line.chars_at(line.len_chars()));
            let mut last = chars.prev();
            for c in ['\n', '\r'] {
                if last == Some(c) && (c == '\n' || end < next) {
                    end -= 1;
                    last = chars.prev();
                }
            }
            let mut from = end;
            while matches!(last, Some(' ' | '\t')) {
                from -= 1;
                last = chars.prev();
            }
            if from < end {
                edits.push((from..end, ""));
            }
            start = next;
        }
        self.rewrite(&edits);
        edits.len()
    }
    pub fn delete_lines(&mut self) {
        let (first, last) = self.selected_rows();
        let col = self.col();
        let range = if last + 1 < self.text().len_lines() {
            self.start(first)..self.start(last + 1)
        } else if first > 0 {
            // The last line has no break of its own, so take the one before it.
            self.start(first - 1) + self.line(first - 1).len_chars()..self.len()
        } else {
            0..self.len()
        };
        if range.is_empty() {
            return;
        }
        self.replace(range, "", None);
        let row = first.min(self.text().len_lines() - 1);
        self.goto(self.at(row, col), false);
    }
    pub fn join_lines(&mut self) -> bool {
        let (first, last) = self.selected_rows();
        let last = last.max(first + 1);
        let rows = self.text().len_lines();
        // Do not swallow the final line break.
        if last >= rows
            || (last == first + 1 && last + 1 == rows && self.line(last).len_chars() == 0)
        {
            return false;
        }
        let mut joined = as_str(self.line(first)).into_owned();
        let mut at = 0;
        for row in first + 1..=last {
            joined.truncate(joined.trim_end_matches([' ', '\t']).len());
            at = joined.len();
            let line = as_str(self.line(row));
            let tail = line.trim_start_matches([' ', '\t']);
            if joined.is_empty() {
                joined.push_str(&line);
            } else if !tail.is_empty() {
                joined.push(' ');
                joined.push_str(tail);
            }
        }
        let start = self.start(first);
        let end = self.start(last) + self.line(last).len_chars();
        let pos = start + joined[..at].chars().count();
        self.replace(start..end, &joined, None);
        self.goto(pos, false);
        true
    }
    pub fn sort_lines(&mut self) -> bool {
        let (first, last) = self.selected_rows();
        if first == last {
            return false;
        }
        let mut lines: Vec<_> = (first..=last).map(|row| as_str(self.line(row))).collect();
        lines.sort();
        // Breaks stay where they were, so the last line remains unterminated.
        let mut sorted = String::new();
        for (row, line) in (first..=last).zip(&lines) {
            sorted.push_str(line);
            if row < last {
                let end = self.start(row) + self.line(row).len_chars();
                sorted.extend(self.text().slice(end..self.start(row + 1)).chunks());
            }
        }
        let range = self.start(first)..self.start(last) + self.line(last).len_chars();
        if self.text().slice(range.clone()) != sorted.as_str() {
            self.replace(range.clone(), &sorted, None);
        }
        self.select(range);
        true
    }
    pub fn change_case(&mut self, upper: bool) -> bool {
        let sel = self.selection();
        if sel.is_empty() {
            return false;
        }
        let old = self.text().slice(sel.clone()).to_string();
        let new = if upper {
            old.to_uppercase()
        } else {
            old.to_lowercase()
        };
        if new != old {
            self.replace(sel.clone(), &new, None);
            self.select(sel.start..sel.start + new.chars().count());
        }
        true
    }
    pub fn home(&mut self, extend: bool) {
        let start = self.start(self.row());
        let line = self.line(self.row());
        let indent = line.chars().take_while(|c| c.is_whitespace()).count();
        let text = start + indent;
        let blank = indent == line.len_chars();
        self.goto(
            if blank || self.pos() == text {
                start
            } else {
                text
            },
            extend,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        let mut doc = Document {
            crlf: text.contains("\r\n"),
            ..Document::default()
        };
        doc.insert(text);
        doc.goto(0, false);
        doc
    }
    fn matcher(query: &str, case: bool, word: bool, regex: bool) -> Matcher {
        Matcher::new(query, Options { case, word, regex }).unwrap()
    }

    #[test]
    fn regex_find_uses_char_offsets_and_wraps() {
        let mut d = doc("юж é1\r\nкот é22\r\né333");
        let m = matcher(r"é(\d+)$", true, false, true);
        let mut seen = Vec::new();
        for _ in 0..4 {
            let found = d.find(&m, false).unwrap();
            seen.push((d.selection(), found.index.unwrap(), found.total));
        }
        assert_eq!(
            seen,
            [(3..5, 1, 3), (11..14, 2, 3), (16..20, 3, 3), (3..5, 1, 3)]
        );
        d.find(&m, true).unwrap();
        assert_eq!(d.selection(), 16..20);
        d.find(&m, true).unwrap();
        assert_eq!(d.selection(), 11..14);
    }

    #[test]
    fn case_and_word_options_are_unicode_aware() {
        let mut d = doc("Кот котик КОТ f(x) $a");
        assert!(d.find(&matcher("кот", true, true, false), false).is_none());
        let m = matcher("кот", false, true, false);
        assert_eq!(d.find(&m, false).unwrap().total, 2);
        d.find(&m, false).unwrap();
        assert_eq!(d.selection(), 10..13);
        // Punctuation at the edge of a whole-word query does not need a boundary.
        assert!(d.find(&matcher("f(", true, true, false), false).is_some());
        assert_eq!(d.replace_all(&m, "$0"), 2);
        assert_eq!(d.text(), "$0 котик $0 f(x) $a");
        d.history(false);
        assert_eq!(d.text(), "Кот котик КОТ f(x) $a");
    }

    #[test]
    fn zero_length_matches_advance_and_keep_crlf_whole() {
        let mut d = doc("ю\r\n\r\nb");
        let m = matcher("^", true, false, true);
        let mut seen = Vec::new();
        for _ in 0..3 {
            d.find(&m, false).unwrap();
            seen.push(d.pos());
        }
        assert_eq!(seen, [3, 5, 0]);
        d.find(&m, true).unwrap();
        assert_eq!(d.pos(), 5);
        assert_eq!(d.replace_all(&m, "> "), 3);
        assert_eq!(d.text(), "> ю\r\n> \r\n> b");
        let mut d = doc("a\r\nb");
        assert_eq!(d.replace_all(&matcher("x*", true, false, true), "-"), 4);
        assert_eq!(d.text(), "-a-\r\n-b-");
        let mut d = doc("");
        assert_eq!(d.find(&m, false).unwrap().total, 1);
        assert_eq!(d.find(&m, true).unwrap().total, 1);
    }

    #[test]
    fn regex_replacement_expands_captures_in_one_undo() {
        let mut d = doc("имя=1\nx=2");
        let m = matcher(r"(\w+)=(?P<v>\d)", true, false, true);
        assert_eq!(d.replace_all(&m, "$2a:${v}:$1 $$1 $9 $x"), 2);
        assert_eq!(d.text(), "1a:1:имя $1 $9 $x\n2a:2:x $1 $9 $x");
        d.history(false);
        assert_eq!(d.text(), "имя=1\nx=2");
    }

    #[test]
    fn invalid_regex_is_an_error() {
        let options = Options {
            regex: true,
            word: true,
            ..Options::default()
        };
        for query in ["(", "a)(b", "[", r"\", "*", r"\w{9999}{9999}"] {
            let e = Matcher::new(query, options).err().unwrap().to_string();
            assert!(e.starts_with("Invalid regex: ") && !e.contains('\n'), "{e}");
        }
    }

    #[test]
    fn match_count_is_capped() {
        let mut d = doc(&"a ".repeat(COUNTED));
        let m = matcher("a", true, false, false);
        assert_eq!(d.find(&m, false).unwrap().label(), "Match 1 of 9999+");
        d.goto(0, false);
        assert_eq!(d.find(&m, true).unwrap().label(), "Match found");
    }
    const COUNTED: usize = 10_050;

    #[test]
    fn line_commands_keep_breaks_and_last_line() {
        let mut d = doc("б\r\nв\r\nа");
        let end = d.len();
        d.select(0..end);
        assert!(d.sort_lines());
        assert_eq!(d.text(), "а\r\nб\r\nв");
        d.goto(d.len(), false);
        d.delete_lines();
        assert_eq!((d.text().to_string().as_str(), d.pos()), ("а\r\nб", 4));
        d.goto(0, false);
        d.delete_lines();
        assert_eq!(d.text(), "б");
        d.delete_lines();
        assert_eq!(d.text(), "");
        let revision = d.revision();
        d.delete_lines();
        assert_eq!(d.revision(), revision);
        for expected in ["б", "а\r\nб", "а\r\nб\r\nв", "б\r\nв\r\nа"] {
            d.history(false);
            assert_eq!(d.text(), expected);
        }
        let mut d = doc("a\nb\nc\n");
        d.select(0..4);
        d.delete_lines();
        assert_eq!(d.text(), "c\n");
    }

    #[test]
    fn join_collapses_indentation_but_keeps_final_break() {
        let mut d = doc("  é, \r\n\t\tb\r\n\r\n  c\r\n");
        assert!(d.join_lines());
        assert_eq!(d.text(), "  é, b\r\n\r\n  c\r\n");
        assert_eq!(d.pos(), 4);
        let end = d.len();
        d.select(0..end);
        assert!(d.join_lines());
        assert_eq!(d.text(), "  é, b c\r\n");
        assert!(!d.join_lines());
        d.history(false);
        d.history(false);
        assert_eq!(d.text(), "  é, \r\n\t\tb\r\n\r\n  c\r\n");
    }

    #[test]
    fn trim_keeps_breaks_selection_and_undo() {
        let mut d = doc("ю  \r\n \t\r\nb \nc\t");
        d.goto(d.len(), false);
        d.goto(2, true);
        assert_eq!(d.trim_trailing(), 4);
        assert_eq!(d.text(), "ю\r\n\r\nb\nc");
        assert_eq!((d.state.anchor, d.pos()), (d.len(), 1));
        assert_eq!(d.trim_trailing(), 0);
        d.history(false);
        assert_eq!(d.text(), "ю  \r\n \t\r\nb \nc\t");
    }

    #[test]
    fn eol_toggle_follows_undo_and_redo() {
        let mut d = doc("ю\r\nb\nc");
        d.select(3..5);
        d.toggle_eol();
        assert_eq!((d.text().to_string().as_str(), d.crlf), ("ю\nb\nc", false));
        assert_eq!(d.selection(), 2..4);
        d.toggle_eol();
        assert_eq!(
            (d.text().to_string().as_str(), d.crlf),
            ("ю\r\nb\r\nc", true)
        );
        assert_eq!(d.selection(), 3..6);
        d.history(false);
        assert!(!d.crlf);
        d.history(false);
        assert_eq!((d.text().to_string().as_str(), d.crlf), ("ю\r\nb\nc", true));
        d.history(true);
        assert_eq!((d.text().to_string().as_str(), d.crlf), ("ю\nb\nc", false));
        d.history(true);
        assert!(d.crlf);
    }

    #[test]
    fn case_change_handles_growing_text() {
        let mut d = doc("aßю z");
        assert!(!d.change_case(true));
        d.select(0..3);
        assert!(d.change_case(true));
        assert_eq!(d.text(), "ASSЮ z");
        assert_eq!(d.selection(), 0..4);
        d.history(false);
        assert_eq!(d.text(), "aßю z");
    }

    #[test]
    fn indentation_is_detected_and_used() {
        let detect = |s| Indent::detect(&Rope::from_str(s));
        assert_eq!(detect(""), Indent::default());
        assert_eq!(
            detect("a\n  b\n    c\n\n  d\n"),
            Indent {
                tabs: false,
                width: 2
            }
        );
        assert_eq!(
            detect("a\n        b\nc\n        d"),
            Indent {
                tabs: false,
                width: 8
            }
        );
        assert_eq!(detect("/*\n * x\n */\nf {\n    b\n}\n"), Indent::default());
        let tabs = detect("a {\n\tb\n\t\tc\n  d\n");
        assert!(tabs.tabs);

        let mut d = doc("f {");
        d.unit = tabs;
        d.goto(3, false);
        d.newline();
        d.indent(false);
        assert_eq!(d.text(), "f {\n\t\t");
        let mut d = doc("a\nb {");
        d.unit.width = 2;
        d.select(0..4);
        d.indent(false);
        assert_eq!(d.text(), "  a\n  b {");
        d.goto(d.len(), false);
        d.newline();
        assert_eq!(d.text(), "  a\n  b {\n    ");
        d.type_char('x', true);
        d.indent(false);
        assert_eq!(d.col(), 6);
        d.indent(true);
        assert_eq!(d.text(), "  a\n  b {\n  x ");
    }

    #[test]
    fn home_toggles_between_text_and_margin() {
        let mut d = doc("x\n \tюю\n   ");
        d.goto(6, false);
        d.home(true);
        assert_eq!(d.selection(), 4..6);
        d.home(true);
        assert_eq!(d.selection(), 2..6);
        d.home(false);
        assert_eq!(d.selection(), 4..4);
        d.goto(d.len(), false);
        d.home(false);
        assert_eq!(d.pos(), 7);
    }
}
