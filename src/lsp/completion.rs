use super::data::{Edit, edits, range};
use crate::{
    document::{Document, as_str},
    syntax,
};
use regex::Regex;
use serde_json::Value;
use std::{collections::HashSet, io, ops::Range, sync::LazyLock};

pub struct Suggestion {
    pub label: String,
    pub detail: String,
    pub kind: u8,
    filter: Option<String>,
    snippet: bool,
    // The primary edit is last, after any imports supplied by the server.
    edits: Vec<Edit>,
}

fn ident(lang: &str, c: char) -> bool {
    c == '_'
        || c.is_alphanumeric()
        || matches!(
            (lang, c),
            ("CSS" | "HTML", '-') | ("JavaScript" | "TypeScript", '$')
        )
}

fn word(doc: &Document) -> Option<Range<usize>> {
    let lang = syntax::language(doc.path.as_deref());
    let mut before = doc.text().chars_at(doc.pos());
    let mut start = doc.pos();
    while before.prev().is_some_and(|c| ident(lang, c)) {
        start -= 1;
        if doc.pos() - start > 256 {
            return None;
        }
    }
    let suffix = doc
        .text()
        .chars_at(doc.pos())
        .take(257)
        .take_while(|&c| ident(lang, c))
        .count();
    (suffix <= 256).then_some(start..doc.pos() + suffix)
}

fn keywords(lang: &str) -> &'static str {
    match lang {
        "Rust" => {
            "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while"
        }
        "JavaScript" | "TypeScript" => {
            "async await break case catch class const continue default else enum export extends false finally for from function if import in instanceof interface let new null of return static switch this throw true try type typeof undefined var while yield"
        }
        "Python" => {
            "and as assert async await break class continue def del elif else except False finally for from global if import in is lambda None not or pass raise return self True try while with yield"
        }
        "Go" => {
            "break case chan const continue default defer else fallthrough for func go if import interface map package range return select struct switch type var"
        }
        "C" | "C++" => {
            "auto break case char const continue default double else enum extern float for if int long return short sizeof static struct switch typedef unsigned void while"
        }
        _ => "",
    }
}

fn rank(filter: &str, prefix: &str, folded: &str) -> Option<u8> {
    if filter.starts_with(prefix) {
        return Some(0);
    }
    let lower = filter.to_lowercase();
    if lower.starts_with(folded) {
        return Some(1);
    }
    if lower.contains(folded) {
        return Some(2);
    }
    let mut chars = lower.chars();
    folded.chars().all(|c| chars.any(|f| f == c)).then_some(3)
}

impl Suggestion {
    pub fn local(doc: &Document, manual: bool) -> Vec<Self> {
        let Some(span) = word(doc) else {
            return Vec::new();
        };
        let prefix = as_str(doc.text().slice(span.start..doc.pos()));
        if !manual && (doc.pos() - span.start < 2 || !prefix.chars().any(char::is_alphabetic)) {
            return Vec::new();
        }
        let folded = prefix.to_lowercase();
        // Bound work even on minified files. Exclude both cut-off edge words.
        let lo = span.start.saturating_sub(8192);
        let hi = (span.end + 8192).min(doc.len());
        let text = as_str(doc.text().slice(lo..hi));
        let current = as_str(doc.text().slice(span.clone()));
        let mut seen = HashSet::new();
        let mut matches = Vec::new();
        let lang = syntax::language(doc.path.as_deref());
        let mut parts = text.split(|c| !ident(lang, c));
        if lo != 0 {
            parts.next();
        }
        if hi != doc.len() {
            parts.next_back();
        }
        let words = parts.map(|s| (s, 1, "buffer"));
        for (s, kind, detail) in words.chain(
            keywords(lang)
                .split_whitespace()
                .map(|s| (s, 14, "keyword")),
        ) {
            if s.len() < 2
                || s.len() > 128
                || s == current
                || s.starts_with(char::is_numeric)
                || !(s.starts_with(prefix.as_ref())
                    || if prefix.is_ascii() && s.is_ascii() {
                        s.get(..prefix.len())
                            .is_some_and(|p| p.eq_ignore_ascii_case(&prefix))
                    } else {
                        s.to_lowercase().starts_with(&folded)
                    })
                || !seen.insert(s)
            {
                continue;
            }
            matches.push((!s.starts_with(prefix.as_ref()), s.len(), s, kind, detail));
        }
        matches.sort_unstable();
        matches
            .into_iter()
            .take(40)
            .map(|(_, _, s, kind, detail)| Self {
                label: s.into(),
                detail: detail.into(),
                kind,
                filter: None,
                snippet: false,
                edits: vec![(span.clone(), s.into())],
            })
            .collect()
    }

    pub fn list(doc: &Document, value: &Value) -> Vec<Self> {
        let Some(span) = word(doc) else {
            return Vec::new();
        };
        let prefix = as_str(doc.text().slice(span.start..doc.pos()));
        let folded = prefix.to_lowercase();
        let mut items: Vec<_> = value
            .get("items")
            .unwrap_or(value)
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| {
                let label = item["label"].as_str()?.trim();
                let filter = item["filterText"].as_str().unwrap_or(label);
                let score = rank(filter, &prefix, &folded)?;
                let sort = item["sortText"].as_str().unwrap_or(label);
                Some(((score, item["preselect"] != true, sort), item, label))
            })
            .collect();
        items.sort_by_key(|(key, ..)| *key);
        let mut seen = HashSet::new();
        items
            .into_iter()
            .filter_map(|(_, item, label)| {
                let edit = &item["textEdit"];
                let region = if let Some(r) = edit.get("range").or_else(|| edit.get("replace")) {
                    range(doc, r).ok()?
                } else {
                    span.clone()
                };
                if region.start > doc.pos() || region.end < doc.pos() {
                    return None;
                }
                let text = edit["newText"]
                    .as_str()
                    .or_else(|| item["insertText"].as_str())
                    .unwrap_or(label);
                let detail = item["detail"]
                    .as_str()
                    .or_else(|| item["labelDetails"]["description"].as_str())
                    .and_then(|s| s.lines().next())
                    .unwrap_or_default();
                let mut changes = edits(doc, &item["additionalTextEdits"]).ok()?;
                if changes.is_empty()
                    && (doc.text().slice(region.clone()) == text
                        || !seen.insert((label, text, detail)))
                {
                    return None;
                }
                changes.push((region, text.into()));
                Some(Self {
                    label: label.into(),
                    detail: detail.into(),
                    kind: item["kind"].as_u64().unwrap_or_default() as u8,
                    filter: item["filterText"]
                        .as_str()
                        .filter(|s| *s != label)
                        .map(str::to_owned),
                    snippet: item["insertTextFormat"] == 2,
                    edits: changes,
                })
            })
            .take(80)
            .collect()
    }

    // Only rebase simple edits as the user extends a prefix. A new server response
    // is required for items carrying additional edits against the old snapshot.
    pub fn refine(items: &mut Vec<Self>, doc: &Document) {
        let Some(Range { start, .. }) = word(doc) else {
            items.clear();
            return;
        };
        let prefix = as_str(doc.text().slice(start..doc.pos()));
        let folded = prefix.to_lowercase();
        items.retain_mut(|item| {
            let [(r, text)] = item.edits.as_mut_slice() else {
                return false;
            };
            let filter = item.filter.as_deref().unwrap_or(&item.label);
            if r.start > doc.pos() - 1
                || r.end < doc.pos() - 1
                || rank(filter, &prefix, &folded).is_none()
            {
                return false;
            }
            r.end += 1;
            doc.text().slice(r.clone()) != text.as_str()
        });
    }

    pub fn accept(mut self, doc: &mut Document) -> io::Result<()> {
        let (_, text) = self.edits.last_mut().unwrap();
        let mut stops = Vec::new();
        let mut len = 0;
        if self.snippet {
            (*text, stops) = expand(text);
            len = text.chars().count();
        }
        doc.apply_edits(self.edits)?;
        if !stops.is_empty() {
            // apply_edits has already accounted for imports above the cursor.
            let start = doc.pos() - len;
            for r in &mut stops {
                r.start += start;
                r.end += start;
            }
            doc.set_tabstops(stops);
        }
        Ok(())
    }
}

// Keep stops in reverse navigation order so Tab only needs to pop one.
fn expand(snippet: &str) -> (String, Vec<Range<usize>>) {
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\\([\\$}])|\$(?:([0-9]+)|\{([0-9]+)(?::([^}]*)|\|([^,|]*)(?:,[^|]*)?\|)?\})")
            .unwrap()
    });
    let mut text = String::new();
    let mut end = 0;
    let mut stops = std::collections::BTreeMap::new();
    let mut offset = 0;
    for caps in TOKEN.captures_iter(snippet) {
        let m = caps.get(0).unwrap();
        let plain = &snippet[end..m.start()];
        text.push_str(plain);
        offset += plain.chars().count();
        end = m.end();
        if let Some(literal) = caps.get(1) {
            text.push_str(literal.as_str());
            offset += 1;
            continue;
        }
        let n = caps
            .get(2)
            .or_else(|| caps.get(3))
            .unwrap()
            .as_str()
            .parse::<u32>()
            .unwrap_or(u32::MAX);
        let order = if n == 0 { u32::MAX } else { n };
        let value = caps
            .get(4)
            .or_else(|| caps.get(5))
            .map_or("", |m| m.as_str());
        let start = offset;
        offset += value.chars().count();
        stops.entry(order).or_insert(start..offset);
        text.push_str(value);
    }
    text.push_str(&snippet[end..]);
    if !stops.is_empty() {
        let last = text.chars().count();
        stops.entry(u32::MAX).or_insert(last..last);
    }
    (text, stops.into_values().rev().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn snippet_tracks_unicode_arguments_and_import_as_one_edit() {
        let mut doc = Document::default();
        doc.insert("// note\npr");
        let value = json!({"items":[{
            "label":"print(…)", "insertTextFormat":2,
            "textEdit":{"newText":"print(${1:имя}, ${2|true,false|})$0",
                "replace":{"start":{"line":1,"character":0},"end":{"line":1,"character":2}}},
            "additionalTextEdits":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"newText":"use printer;\n"}]
        }]});
        Suggestion::list(&doc, &value)
            .pop()
            .unwrap()
            .accept(&mut doc)
            .unwrap();
        assert_eq!(doc.text(), "use printer;\n// note\nprint(имя, true)");
        assert_eq!(doc.text().slice(doc.selection()), "имя");
        doc.insert("x");
        doc.indent(false);
        assert_eq!(doc.text().slice(doc.selection()), "true");
        doc.insert("false");
        doc.indent(false);
        assert_eq!(doc.pos(), doc.len());
        assert_eq!(doc.text(), "use printer;\n// note\nprint(x, false)");
        for _ in 0..3 {
            doc.history(false);
        }
        assert_eq!(doc.text(), "// note\npr");
        assert!(!doc.in_snippet());
    }

    #[test]
    fn local_prefix_refines_without_duplicating_the_suffix() {
        let mut doc = Document::default();
        doc.insert("привет пример пример приет");
        doc.goto(doc.len() - 2, false);
        let mut items = Suggestion::local(&doc, false);
        assert_eq!(items.len(), 2);
        doc.type_char('м', false);
        Suggestion::refine(&mut items, &doc);
        assert_eq!(items.len(), 1);
        items.pop().unwrap().accept(&mut doc).unwrap();
        assert_eq!(doc.text(), "привет пример пример пример");
        doc.history(false);
        assert_eq!(doc.text(), "привет пример пример примет");
    }

    #[test]
    fn css_completion_matches_the_whole_hyphenated_property() {
        let mut doc = Document::default();
        doc.path = Some("style.css".into());
        doc.insert("background-col");
        let value = json!([{"label":"color"}, {"label":"background-color"}]);
        let items = Suggestion::list(&doc, &value);
        assert_eq!(items.len(), 1);
        items.into_iter().next().unwrap().accept(&mut doc).unwrap();
        assert_eq!(doc.text(), "background-color");
    }

    #[test]
    fn exact_prefix_beats_fuzzy_and_duplicate_results() {
        let mut doc = Document::default();
        doc.insert("pr");
        let value = json!([{"label":"parse","sortText":"0"},{"label":"print"},{"label":"print"},{"label":"pr"}]);
        let items = Suggestion::list(&doc, &value);
        assert_eq!(
            items.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(),
            ["print", "parse"]
        );
    }
}
