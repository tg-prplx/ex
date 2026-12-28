use crate::document::Document;
use serde_json::{Value, json};
use std::{
    io,
    ops::Range,
    path::{Path, PathBuf},
};
use url::Url;

pub(super) fn uri(path: &Path) -> String {
    // Fails for relative paths and Windows device paths, which no server can open.
    Url::from_file_path(path).map_or_else(|()| "file:///".into(), Into::into)
}
pub(super) fn path(value: &Value) -> Option<PathBuf> {
    let path = Url::parse(value.as_str()?).ok()?.to_file_path().ok()?;
    Some(crate::platform::normalize(path))
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Point {
    pub row: usize,
    pub utf16: usize,
}
impl Point {
    pub fn from(doc: &Document, pos: usize) -> Self {
        let row = doc.text().char_to_line(pos);
        Self {
            row,
            utf16: doc.text().slice(doc.start(row)..pos).len_utf16_cu(),
        }
    }
    pub fn offset(self, doc: &Document) -> Option<usize> {
        if self.row >= doc.text().len_lines() {
            return (self.row == doc.text().len_lines() && self.utf16 == 0).then_some(doc.len());
        }
        let line = doc.line(self.row);
        let n = line.try_utf16_cu_to_char(self.utf16).ok()?;
        (line.char_to_utf16_cu(n) == self.utf16).then(|| doc.start(self.row) + n)
    }
    pub(super) fn parse(value: &Value) -> Option<Self> {
        Some(Self {
            row: value["line"].as_u64()? as usize,
            utf16: value["character"].as_u64()? as usize,
        })
    }
    pub(super) fn json(self) -> Value {
        json!({"line":self.row,"character":self.utf16})
    }
}

#[derive(Clone)]
pub struct Target {
    pub path: PathBuf,
    pub point: Point,
    pub label: String,
}
impl Target {
    pub fn location(loc: &Value) -> Option<Self> {
        let path = path(&loc["uri"]).or_else(|| path(&loc["targetUri"]))?;
        let point = Point::parse(&loc["range"]["start"])
            .or_else(|| Point::parse(&loc["targetSelectionRange"]["start"]))?;
        let label = path.file_name()?.to_string_lossy().into_owned();
        Some(Self { path, point, label })
    }
    pub fn symbols(items: &Value, file: &Path, targets: &mut Vec<Self>) {
        for item in items.as_array().into_iter().flatten() {
            let loc = item.get("location").unwrap_or(item);
            let point = Point::parse(&item["selectionRange"]["start"])
                .or_else(|| Point::parse(&loc["range"]["start"]));
            if let Some(point) = point
                && let Some(name) = item["name"].as_str()
            {
                targets.push(Self {
                    path: path(&loc["uri"]).unwrap_or_else(|| file.to_owned()),
                    point,
                    label: name.into(),
                });
            }
            Self::symbols(&item["children"], file, targets);
        }
    }
}

pub struct Diagnostic {
    pub start: Point,
    pub end: Point,
    pub severity: u8,
    pub message: String,
}
impl Diagnostic {
    pub(super) fn parse(d: &Value) -> Option<Self> {
        Some(Self {
            start: Point::parse(&d["range"]["start"])?,
            end: Point::parse(&d["range"]["end"])?,
            severity: d["severity"].as_u64().unwrap_or(1) as u8,
            message: d["message"].as_str()?.replace(['\n', '\r'], " "),
        })
    }
}

pub fn hover(value: &Value) -> String {
    match value {
        Value::Array(values) => values.iter().map(hover).collect::<Vec<_>>().join("\n"),
        Value::String(s) => s.clone(),
        _ => value["value"].as_str().unwrap_or_default().into(),
    }
}

pub type Edit = (Range<usize>, String);
pub(super) fn range(doc: &Document, r: &Value) -> io::Result<Range<usize>> {
    let at = |v: &Value| {
        Point::parse(v)
            .and_then(|p| p.offset(doc))
            .ok_or_else(|| io::Error::other("Invalid server edit range"))
    };
    Ok(at(&r["start"])?..at(&r["end"])?)
}
pub fn edits(doc: &Document, items: &Value) -> io::Result<Vec<Edit>> {
    items
        .as_array()
        .into_iter()
        .flatten()
        .map(|edit| {
            let text = edit["newText"]
                .as_str()
                .ok_or_else(|| io::Error::other("Missing edit text"))?;
            Ok((range(doc, &edit["range"])?, text.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn server_uris_name_the_same_path() {
        let dir = tempfile::tempdir().unwrap();
        let file = crate::platform::canonicalize(dir.path())
            .unwrap()
            .join("a b #я.rs");
        assert_eq!(path(&json!(uri(&file))), Some(file));
        assert_eq!(uri(Path::new("relative")), "file:///");
        assert_eq!(path(&json!("untitled:one")), None);
    }
    #[cfg(windows)]
    #[test]
    fn windows_uris_match_editor_paths() {
        let file = PathBuf::from(r"C:\Users\x y\a.rs");
        for text in [
            "file:///c%3A/Users/x%20y/a.rs",
            "file:///C:/Users/x%20y/a.rs",
        ] {
            let parsed = path(&json!(text)).unwrap();
            assert_eq!(parsed.as_os_str(), file.as_os_str());
        }
        let share = PathBuf::from(r"\\server\share\a.rs");
        assert_eq!(path(&json!(uri(&share))), Some(share));
        assert_eq!(uri(Path::new(r"\\.\COM1")), "file:///");
    }
    #[test]
    fn utf16_edits_handle_surrogates_and_crlf() {
        let mut doc = Document::default();
        doc.insert("a𝄞б\r\nword");
        assert_eq!(Point::from(&doc, 2).utf16, 3);
        assert_eq!(Point { row: 0, utf16: 2 }.offset(&doc), None);
        let v = json!([{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":4}},"newText":"long"},{"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":4}},"newText":"ok"}]);
        doc.apply_edits(edits(&doc, &v).unwrap()).unwrap();
        assert_eq!(doc.text(), "a𝄞long\r\nok");
        doc.history(false);
        assert_eq!(doc.text(), "a𝄞б\r\nword");
        assert!(
            doc.apply_edits(vec![(0..2, "x".into()), (1..3, "y".into())])
                .is_err()
        );
        assert_eq!(doc.text(), "a𝄞б\r\nword");
    }
}
