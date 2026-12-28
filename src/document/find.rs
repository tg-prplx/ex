use super::*;
use regex::{Captures, Regex, RegexBuilder};

#[derive(Clone, Copy, PartialEq)]
pub struct Options {
    pub case: bool,
    pub word: bool,
    pub regex: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            case: true,
            word: false,
            regex: false,
        }
    }
}

pub enum Matcher {
    Literal(String, Pattern),
    // The flag enables capture references in replacements.
    Regex(Regex, bool),
}
impl Matcher {
    pub fn new(query: &str, options: Options) -> io::Result<Self> {
        if query.is_empty() {
            return Err(io::Error::other("Empty search"));
        }
        if options == Options::default() {
            return Ok(Self::Literal(query.into(), Pattern::new(query)));
        }
        let build = |source: &str| {
            RegexBuilder::new(source)
                .case_insensitive(!options.case)
                .multi_line(true)
                .crlf(true)
                .build()
                .map_err(|e| {
                    let e = e.to_string();
                    let line = e.lines().last().unwrap_or_default();
                    io::Error::other(format!(
                        "Invalid regex: {}",
                        line.trim_start_matches("error: ")
                    ))
                })
        };
        let mut source = if options.regex {
            // Validate before wrapping: "a)(b" must not become valid.
            build(query)?;
            format!("(?:{query})")
        } else {
            regex::escape(query)
        };
        if options.word {
            // A literal like "foo(" has no word boundary to check on its punctuation side.
            let edge = |c: Option<char>| {
                options.regex || c.is_some_and(|c| c == '_' || c.is_alphanumeric())
            };
            if edge(query.chars().next()) {
                source.insert_str(0, r"\b{start-half}");
            }
            if edge(query.chars().next_back()) {
                source.push_str(r"\b{end-half}");
            }
        }
        Ok(Self::Regex(build(&source)?, options.regex))
    }
    // Byte ranges of the visible matches in one line.
    pub fn highlights(&self, line: &str) -> Vec<Range<usize>> {
        match self {
            Self::Literal(query, _) => line
                .match_indices(query.as_str())
                .map(|(at, s)| at..at + s.len())
                .collect(),
            Self::Regex(re, _) => re
                .find_iter(line)
                .map(|m| m.range())
                .filter(|r| !r.is_empty())
                .collect(),
        }
    }
}

// A zero-length match between \r and \n would split a line break.
fn splits_break(s: &str, r: &Range<usize>) -> bool {
    r.is_empty() && s[..r.start].ends_with('\r') && s[r.start..].starts_with('\n')
}
fn matches<'a>(re: &'a Regex, s: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    re.find_iter(s)
        .map(|m| m.range())
        .filter(move |r| !splits_break(s, r))
}

enum Part {
    Text(String),
    Group(usize),
}
// $1, ${1}, ${name} and $$. Unlike Captures::expand, "$1a" is group 1 followed by "a", and
// references to missing groups stay in the text instead of silently vanishing.
fn template(re: &Regex, value: &str) -> Vec<Part> {
    let reference = Regex::new(r"\$(?:(\$)|(\d+)|\{(\w+)\})").unwrap();
    let mut parts = Vec::new();
    let mut end = 0;
    for c in reference.captures_iter(value) {
        let whole = c.get(0).unwrap();
        parts.push(Part::Text(value[end..whole.start()].into()));
        end = whole.end();
        let name = c.get(2).or_else(|| c.get(3)).map_or("", |m| m.as_str());
        let group = name
            .parse()
            .ok()
            .filter(|&n| n < re.captures_len())
            .or_else(|| re.capture_names().position(|n| n == Some(name)));
        parts.push(match group {
            Some(n) => Part::Group(n),
            None if c.get(1).is_some() => Part::Text("$".into()),
            None => Part::Text(whole.as_str().into()),
        });
    }
    parts.push(Part::Text(value[end..].into()));
    parts
}
fn expand(parts: &[Part], c: &Captures, out: &mut String) {
    for part in parts {
        match part {
            Part::Text(s) => out.push_str(s),
            Part::Group(n) => out.push_str(c.get(*n).map_or("", |m| m.as_str())),
        }
    }
}

const COUNT: usize = 9999;
const COUNT_BYTES: usize = 8 << 20;

#[derive(Debug, PartialEq)]
pub struct Found {
    // One-based, or None when the match lies beyond the counting limits.
    pub index: Option<usize>,
    pub total: usize,
    pub more: bool,
}
impl Found {
    fn count(starts: impl Iterator<Item = usize>, at: usize) -> Self {
        let (mut index, mut total, mut more, mut last) = (0, 0, false, 0);
        for start in starts {
            if total == COUNT {
                more = true;
                break;
            }
            total += 1;
            last = start;
            index += usize::from(start <= at);
        }
        Self {
            index: (!more || last >= at).then_some(index.max(1)),
            total,
            more,
        }
    }
    pub fn label(&self) -> String {
        match self.index {
            Some(i) => format!(
                "Match {i} of {}{}",
                self.total,
                if self.more { "+" } else { "" }
            ),
            None => "Match found".into(),
        }
    }
}

impl Document {
    pub fn find(&mut self, matcher: &Matcher, backwards: bool) -> Option<Found> {
        let sel = self.selection();
        let countable = self.text().len_bytes() <= COUNT_BYTES;
        let unknown = Found {
            index: None,
            total: 0,
            more: true,
        };
        let (range, found) = match matcher {
            Matcher::Literal(_, pattern) => {
                let all = || pattern.positions(self.text().slice(..));
                let at = if backwards {
                    pattern
                        .positions(self.text().slice(..sel.start))
                        .last()
                        .or_else(|| all().last())
                } else {
                    pattern
                        .positions(self.text().slice(sel.end..))
                        .next()
                        .map(|pos| pos + sel.end)
                        .or_else(|| all().next())
                }?;
                let found = if countable {
                    Found::count(all(), at)
                } else {
                    unknown
                };
                (at..at + pattern.chars.len(), found)
            }
            Matcher::Regex(re, _) => {
                let s = self.text().to_string();
                let bytes = self.text().char_to_byte(sel.start)..self.text().char_to_byte(sel.end);
                let range = if backwards {
                    matches(re, &s)
                        .take_while(|r| r.start <= bytes.start)
                        .filter(|r| r.end <= bytes.start && *r != bytes)
                        .last()
                        .or_else(|| matches(re, &s).last())
                } else {
                    // An empty match at the cursor was already visited; step past it.
                    let mut from = Some(bytes.end);
                    let mut next = None;
                    while let Some(at) = from
                        && let Some(m) = re.find_at(&s, at)
                    {
                        if m.range() != bytes && !splits_break(&s, &m.range()) {
                            next = Some(m.range());
                            break;
                        }
                        from = s[m.end()..].chars().next().map(|c| m.end() + c.len_utf8());
                    }
                    next.or_else(|| matches(re, &s).next())
                }?;
                let found = if countable {
                    Found::count(matches(re, &s).map(|r| r.start), range.start)
                } else {
                    unknown
                };
                (
                    self.text().byte_to_char(range.start)..self.text().byte_to_char(range.end),
                    found,
                )
            }
        };
        self.select(range);
        Some(found)
    }
    pub fn replace_all(&mut self, matcher: &Matcher, value: &str) -> usize {
        let (re, captures) = match matcher {
            Matcher::Literal(query, pattern) => {
                return if query == value {
                    0
                } else {
                    self.replace_literal(pattern, value)
                };
            }
            Matcher::Regex(re, captures) => (re, *captures),
        };
        let s = self.text().to_string();
        let parts = if captures {
            template(re, value)
        } else {
            vec![Part::Text(value.into())]
        };
        let mut out = String::with_capacity(s.len());
        let (mut end, mut count) = (0, 0);
        let mut first = None;
        for c in re.captures_iter(&s) {
            let range = c.get(0).unwrap().range();
            if splits_break(&s, &range) {
                continue;
            }
            out.push_str(&s[end..range.start]);
            expand(&parts, &c, &mut out);
            end = range.end;
            count += 1;
            first.get_or_insert((range.start, out.len()));
        }
        if let Some((start, cursor)) = first {
            let cursor = out[..cursor].chars().count();
            out.push_str(&s[end..]);
            self.checkpoint(None, self.text().byte_to_line(start));
            self.state.text = Rope::from_str(&out);
            self.goto(cursor, false);
        }
        count
    }
    fn replace_literal(&mut self, pattern: &Pattern, value: &str) -> usize {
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
pub struct Pattern {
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
