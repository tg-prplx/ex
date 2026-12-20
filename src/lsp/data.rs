use crate::document::Document;
use serde_json::{Value, json};
use std::{
    io,
    ops::Range,
    path::{Path, PathBuf},
};
use url::Url;

pub(super) fn uri(path: &Path) -> String {
    Url::from_file_path(path).unwrap().to_string()
}
pub(super) fn path(value: &Value) -> Option<PathBuf> {
    Url::parse(value.as_str()?).ok()?.to_file_path().ok()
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
fn range(doc: &Document, r: &Value) -> io::Result<Range<usize>> {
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

pub struct Suggestion {
    pub label: String,
    pub detail: String,
    pub kind: u8,
    pub edits: Vec<Edit>,
}
impl Suggestion {
    pub fn list(doc: &Document, value: &Value) -> Vec<Self> {
        let mut start = doc.pos();
        while start > doc.start(doc.row())
            && (doc.text().char(start - 1) == '_' || doc.text().char(start - 1).is_alphanumeric())
        {
            start -= 1;
        }
        let prefix = doc
            .text()
            .slice(start..doc.pos())
            .to_string()
            .to_lowercase();
        let mut items: Vec<_> = value
            .get("items")
            .unwrap_or(value)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let label = item["label"].as_str()?;
                let filter = item["filterText"].as_str().unwrap_or(label).to_lowercase();
                let mut chars = filter.chars();
                if !prefix.chars().all(|c| chars.any(|f| f == c)) {
                    return None;
                }
                let rank = (
                    !filter.starts_with(&prefix),
                    item["sortText"].as_str().unwrap_or(label),
                );
                Some((rank, item, label))
            })
            .collect();
        items.sort_by_key(|(rank, ..)| *rank);
        items
            .into_iter()
            .filter_map(|(_, item, label)| {
                let edit = &item["textEdit"];
                let region = if let Some(r) = edit.get("range").or_else(|| edit.get("replace")) {
                    range(doc, r).ok()?
                } else {
                    start..doc.pos()
                };
                let text = if item["insertTextFormat"] == 2 {
                    label
                } else {
                    edit["newText"]
                        .as_str()
                        .or_else(|| item["insertText"].as_str())
                        .unwrap_or(label)
                };
                let mut changes = edits(doc, &item["additionalTextEdits"]).ok()?;
                changes.push((region, text.to_owned()));
                let kind = item["kind"].as_u64().unwrap_or_default() as u8;
                Some(Self {
                    label: label.trim().to_owned(),
                    detail: item["detail"]
                        .as_str()
                        .unwrap_or_default()
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .into(),
                    kind,
                    edits: changes,
                })
            })
            .take(80)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
