use crate::document::{Document, as_str};
use ropey::Rope;
use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
};
use syntect::{
    easy::ScopeRegionIterator,
    parsing::{ParseState, Scope, ScopeStack, SyntaxSet},
};

pub fn language(path: Option<&Path>) -> &'static str {
    let Some(path) = path else {
        return "Plain Text";
    };
    match path.file_name().and_then(|n| n.to_str()) {
        Some("Dockerfile" | "Containerfile") => return "Dockerfile",
        Some("Makefile" | "GNUmakefile") => return "Makefile",
        Some(".zshrc" | ".bashrc" | ".env" | ".profile" | ".bash_profile") => return "Shell",
        Some(".gitignore" | ".gitconfig") => return "Git",
        Some("Cargo.lock") => return "TOML",
        _ => (),
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
    {
        "rs" => "Rust",
        "go" => "Go",
        "js" | "mjs" | "jsx" | "cjs" => "JavaScript",
        "ts" | "tsx" | "mts" | "cts" => "TypeScript",
        "py" | "pyw" | "pyi" => "Python",
        "swift" => "Swift",
        "c" | "h" => "C",
        "cpp" | "hpp" | "cc" | "cxx" | "hxx" => "C++",
        "cs" => "C#",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "php" => "PHP",
        "rb" => "Ruby",
        "lua" => "Lua",
        "sql" => "SQL",
        "sh" | "bash" | "zsh" | "fish" => "Shell",
        "md" | "markdown" | "mdx" => "Markdown",
        "json" | "jsonc" => "JSON",
        "toml" => "TOML",
        "yml" | "yaml" => "YAML",
        "html" | "htm" => "HTML",
        "vue" => "Vue",
        "xml" | "svg" => "XML",
        "css" | "scss" | "sass" => "CSS",
        "zig" => "Zig",
        "dart" => "Dart",
        "ex" | "exs" => "Elixir",
        "hs" => "Haskell",
        "scala" => "Scala",
        "r" | "R" => "R",
        "ini" | "cfg" => "INI",
        "graphql" | "gql" => "GraphQL",
        "diff" | "patch" => "Diff",
        "tex" => "LaTeX",
        "vim" => "Vim Script",
        _ => "Plain Text",
    }
}

pub fn comment_marker(lang: &str) -> &'static str {
    match lang {
        "Python" | "Ruby" | "Shell" | "TOML" | "YAML" | "Dockerfile" | "Makefile" | "Git"
        | "Elixir" | "R" | "GraphQL" => "#",
        "SQL" | "Lua" | "Haskell" => "--",
        "INI" => ";",
        "LaTeX" => "%",
        "Vim Script" => "\"",
        _ => "//",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Text,
    Comment,
    Keyword,
    Flow,
    Type,
    Function,
    String,
    Number,
    Variable,
    Constant,
    Operator,
    Tag,
    Attribute,
    Escape,
    Heading,
    Italic,
    Bold,
    Link,
    Added,
    Removed,
    Bracket(u8),
}

// Resolve a scope once per grammar, not once per occurrence. Unstyled meta scopes
// inherit their parent; interpolation deliberately re-enters code inside a string.
fn classify(s: &str) -> Option<Role> {
    use Role::*;
    Some(
        if s.starts_with("comment") || s.starts_with("punctuation.definition.comment") {
            Comment
        } else if s.starts_with("constant.character.escape")
            || s.starts_with("constant.other.placeholder")
            || s.starts_with("punctuation.section.interpolation")
            || s.starts_with("punctuation.definition.template-expression")
        {
            Escape
        } else if s.starts_with("meta.interpolation") || s.starts_with("source.") {
            Text
        } else if s.starts_with("string")
            || s.starts_with("punctuation.definition.string")
            || s.starts_with("markup.raw")
        {
            String
        } else if s.starts_with("keyword.control") || s.starts_with("keyword.other.import") {
            Flow
        } else if s.starts_with("keyword.operator") {
            Operator
        } else if s.starts_with("support.type.property-name") {
            Attribute
        } else if s.starts_with("storage.type.primitive")
            || s.starts_with("support.type")
            || s.starts_with("support.class")
            || s.starts_with("entity.name.type")
            || s.starts_with("entity.name.class")
            || s.starts_with("entity.other.inherited-class")
            || s.starts_with("entity.name.struct")
            || s.starts_with("entity.name.trait")
        {
            Type
        } else if s.starts_with("storage")
            || s.starts_with("keyword")
            || s.starts_with("constant.language")
            || s.starts_with("variable.language")
        {
            Keyword
        } else if s.starts_with("constant.numeric") {
            Number
        } else if s.starts_with("constant")
            || s.starts_with("support.constant")
            || s.starts_with("variable.other.constant")
        {
            Constant
        } else if s.starts_with("entity.name.function")
            || s.starts_with("support.function")
            || s.starts_with("variable.function")
            || s.starts_with("entity.name.macro")
            || s.starts_with("support.macro")
        {
            Function
        } else if s.starts_with("entity.name.tag") || s.starts_with("punctuation.definition.tag") {
            Tag
        } else if s.starts_with("entity.other.attribute")
            || s.starts_with("meta.mapping.key")
            || s.starts_with("entity.name.label")
        {
            Attribute
        } else if s.starts_with("variable")
            || s.starts_with("entity.name.namespace")
            || s.starts_with("support.variable")
        {
            Variable
        } else if s.starts_with("markup.heading") || s.starts_with("entity.name.section") {
            Heading
        } else if s.starts_with("markup.bold") {
            Bold
        } else if s.starts_with("markup.italic") {
            Italic
        } else if s.starts_with("markup.underline.link") || s.starts_with("meta.link") {
            Link
        } else if s.starts_with("markup.inserted") {
            Added
        } else if s.starts_with("markup.deleted") || s.starts_with("invalid.illegal") {
            Removed
        } else {
            return None;
        },
    )
}

pub struct Token {
    pub end: usize,
    pub role: Role,
}
#[derive(Default)]
struct Paint {
    first: usize,
    rows: Vec<Vec<Token>>,
    pairs: Vec<(usize, usize)>,
}

#[derive(Clone)]
struct State {
    parser: ParseState,
    stack: ScopeStack,
    depth: usize,
}
struct Job {
    id: u64,
    path: PathBuf,
    text: Rope,
    rows: Range<usize>,
    changed: usize,
}
const STRIDE: usize = 32;

struct Engine {
    syntaxes: SyntaxSet,
    roles: HashMap<Scope, Option<Role>>,
    mapping_key: Scope,
    checkpoints: Vec<State>,
}
impl Engine {
    fn new() -> Self {
        Self {
            syntaxes: two_face::syntax::extra_newlines(),
            roles: HashMap::new(),
            mapping_key: Scope::new("meta.mapping.key").unwrap(),
            checkpoints: Vec::new(),
        }
    }
    fn start(&self, path: &Path) -> State {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let ext = match ext {
            "pyi" | "pyw" => "py",
            "mts" | "cts" => "ts",
            "cjs" | "mjs" => "js",
            "mdx" => "md",
            "jsonc" => "json",
            "lock" if language(Some(path)) == "TOML" => "toml",
            other => other,
        };
        let syntax = self
            .syntaxes
            .find_syntax_by_extension(ext)
            .or_else(|| {
                path.file_name()
                    .and_then(|s| s.to_str())
                    .and_then(|s| self.syntaxes.find_syntax_by_extension(s))
            })
            .or_else(|| {
                self.syntaxes
                    .find_syntax_by_token(match language(Some(path)) {
                        "Shell" => "sh",
                        "Vue" => "html",
                        "Git" => "gitignore",
                        s => s,
                    })
            })
            .unwrap_or_else(|| self.syntaxes.find_syntax_plain_text());
        State {
            parser: ParseState::new(syntax),
            stack: ScopeStack::new(),
            depth: 0,
        }
    }
    fn paint(&mut self, job: &Job, latest: &AtomicU64) -> Option<Paint> {
        if job.changed == 0 {
            self.checkpoints.clear();
        } else {
            self.checkpoints.truncate(job.changed / STRIDE + 1);
        }
        if self.checkpoints.is_empty() {
            self.checkpoints.push(self.start(&job.path));
        }
        let block = (job.rows.start / STRIDE).min(self.checkpoints.len() - 1);
        let mut state = self.checkpoints[block].clone();
        let mut result = Paint {
            first: job.rows.start,
            rows: Vec::with_capacity(job.rows.len()),
            pairs: Vec::new(),
        };
        let mut opens = Vec::new();
        let start = block * STRIDE;
        let mut pos = job.text.line_to_char(start);
        let code = matches!(
            language(Some(&job.path)),
            "Rust" | "C" | "C++" | "Python" | "Go" | "Swift" | "Java" | "Kotlin" | "C#"
        );
        for (row, line) in (start..job.rows.end).zip(job.text.lines_at(start)) {
            if latest.load(Ordering::Relaxed) != job.id {
                return None;
            }
            if row % STRIDE == 0 && row / STRIDE == self.checkpoints.len() {
                self.checkpoints.push(state.clone());
            }
            let visible = row >= job.rows.start;
            let mut tokens = Vec::new();
            // Avoid feeding an unbounded minified line to a backtracking grammar.
            let s = as_str(line.slice(..line.len_chars().min(16384)));
            let mut byte = 0;
            let mut char_at = pos;
            if let Ok(ops) = state.parser.parse_line(&s, &self.syntaxes) {
                for (part, op) in ScopeRegionIterator::new(&ops, &s) {
                    if state.stack.apply(op).is_err() {
                        break;
                    }
                    if part.is_empty()
                        || (!visible && !part.contains(['(', ')', '[', ']', '{', '}']))
                    {
                        continue;
                    }
                    let mut role = state
                        .stack
                        .as_slice()
                        .iter()
                        .rev()
                        .find_map(|scope| {
                            *self
                                .roles
                                .entry(*scope)
                                .or_insert_with(|| classify(&scope.build_string()))
                        })
                        .unwrap_or(Role::Text);
                    if role == Role::String
                        && state
                            .stack
                            .as_slice()
                            .iter()
                            .any(|&s| self.mapping_key.is_prefix_of(s))
                    {
                        role = Role::Attribute;
                    } else if visible && code && role == Role::Text {
                        // Some grammars deliberately leave ordinary identifiers unscoped.
                        let word = part.trim();
                        if word.starts_with(char::is_alphabetic)
                            && word.chars().all(|c| c == '_' || c.is_alphanumeric())
                        {
                            role = if s[byte + part.len()..].starts_with('(') {
                                Role::Function
                            } else if word.starts_with(char::is_uppercase) {
                                Role::Type
                            } else {
                                Role::Variable
                            };
                        }
                    }
                    if !matches!(
                        role,
                        Role::String | Role::Comment | Role::Escape | Role::Link | Role::Attribute
                    ) {
                        for (index, (i, c)) in part.char_indices().enumerate() {
                            let open = matches!(c, '(' | '[' | '{');
                            if !open && !matches!(c, ')' | ']' | '}') {
                                continue;
                            }
                            if !open {
                                state.depth = state.depth.saturating_sub(1);
                            }
                            if visible {
                                let at = char_at + index;
                                if open {
                                    opens.push((c, at));
                                } else if let Some((left, from)) = opens.pop()
                                    && matches!((left, c), ('(', ')') | ('[', ']') | ('{', '}'))
                                {
                                    result.pairs.push((from, at));
                                }
                                add(&mut tokens, byte + i, role);
                                add(
                                    &mut tokens,
                                    byte + i + 1,
                                    Role::Bracket((state.depth % 3) as u8),
                                );
                            }
                            if open {
                                state.depth += 1;
                            }
                        }
                    }
                    byte += part.len();
                    if visible {
                        char_at += part.chars().count();
                        add(&mut tokens, byte, role);
                    }
                }
            }
            pos += line.len_chars();
            if visible {
                result.rows.push(tokens);
            }
        }
        Some(result)
    }
}
fn add(tokens: &mut Vec<Token>, end: usize, role: Role) {
    if end == 0 {
        return;
    }
    if let Some(last) = tokens.last_mut() {
        if last.end >= end {
            return;
        }
        if last.role == role {
            last.end = end;
            return;
        }
    }
    tokens.push(Token { end, role });
}

// Only the active viewport owns colored runs. Rope snapshots share unchanged
// storage and an obsolete parse is cancelled at the next line boundary.
pub struct Highlighter {
    tx: Sender<Job>,
    rx: Receiver<(u64, Paint)>,
    serial: Arc<AtomicU64>,
    path: Option<PathBuf>,
    range: Range<usize>,
    paint: Paint,
    busy: bool,
}
impl Default for Highlighter {
    fn default() -> Self {
        let (tx, jobs) = mpsc::channel::<Job>();
        let (results, rx) = mpsc::channel();
        let serial = Arc::new(AtomicU64::new(0));
        let latest = serial.clone();
        thread::spawn(move || {
            let mut engine = None;
            for job in jobs {
                let engine = engine.get_or_insert_with(Engine::new);
                if let Some(paint) = engine.paint(&job, &latest)
                    && results.send((job.id, paint)).is_err()
                {
                    break;
                }
            }
        });
        Self {
            tx,
            rx,
            serial,
            path: None,
            range: 0..0,
            paint: Paint::default(),
            busy: false,
        }
    }
}
impl Highlighter {
    pub fn request(&mut self, doc: &mut Document, height: usize) {
        let rows = doc.top..(doc.top + height).min(doc.text().len_lines());
        let changed = std::mem::replace(&mut doc.reparse_from, usize::MAX);
        let switched = self.path != doc.path;
        if !switched && self.range == rows && changed == usize::MAX {
            return;
        }
        if switched {
            self.paint = Paint::default();
            self.path.clone_from(&doc.path);
        }
        self.range = rows.clone();
        let id = self.serial.fetch_add(1, Ordering::Relaxed) + 1;
        self.busy = false;
        if let Some(path) = &doc.path
            && language(Some(path)) != "Plain Text"
        {
            self.busy = self
                .tx
                .send(Job {
                    id,
                    path: path.clone(),
                    text: doc.text().clone(),
                    rows,
                    changed: if switched { 0 } else { changed },
                })
                .is_ok();
        }
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    pub fn poll(&mut self) -> bool {
        while let Ok((id, paint)) = self.rx.try_recv() {
            if id == self.serial.load(Ordering::Relaxed) {
                self.paint = paint;
                self.busy = false;
                return true;
            }
        }
        false
    }
    pub fn tokens(&self, row: usize) -> &[Token] {
        self.paint
            .rows
            .get(row.wrapping_sub(self.paint.first))
            .map_or(&[], Vec::as_slice)
    }
    pub fn pair(&self, cursor: usize) -> Option<(usize, usize)> {
        self.paint
            .pairs
            .iter()
            .copied()
            .find(|&(a, b)| a == cursor || b == cursor)
            .or_else(|| {
                self.paint
                    .pairs
                    .iter()
                    .copied()
                    .find(|&(a, b)| a + 1 == cursor || b + 1 == cursor)
            })
    }
}

fn partner(pairs: &[(usize, usize)], at: usize) -> Option<usize> {
    pairs
        .iter()
        .find_map(|&(a, b)| (a == at).then_some(b).or((b == at).then_some(a)))
}
const PARSE_LINES: usize = 4000;
const PARSE_BYTES: usize = 256 << 10;

// Finds the partner of the bracket at or just before the cursor anywhere in the file. The
// grammar tells code from strings and comments; plain text and large files count brackets.
pub fn matching(doc: &Document, pos: usize) -> Option<usize> {
    let text = doc.text();
    let bracket = |at: usize| text.get_char(at).filter(|c| "()[]{}".contains(*c));
    let (at, c) = [Some(pos), pos.checked_sub(1)]
        .into_iter()
        .flatten()
        .find_map(|at| bracket(at).map(|c| (at, c)))?;
    if let Some(path) = &doc.path
        && language(Some(path)) != "Plain Text"
        && text.len_lines() <= PARSE_LINES
        && text.len_bytes() <= PARSE_BYTES
    {
        let job = Job {
            id: 0,
            path: path.clone(),
            text: text.clone(),
            rows: 0..text.len_lines(),
            changed: 0,
        };
        if let Some(paint) = Engine::new().paint(&job, &AtomicU64::new(0))
            && let Some(other) = partner(&paint.pairs, at)
        {
            return Some(other);
        }
    }
    let i = "([{)]}".find(c)?;
    let other = "([{)]}".as_bytes()[(i + 3) % 6] as char;
    let mut chars = text.chars_at(if i < 3 { at } else { at + 1 });
    let mut depth = 0;
    for n in 0.. {
        let next = if i < 3 { chars.next() } else { chars.prev() }?;
        if next == c {
            depth += 1;
        } else if next == other {
            depth -= 1;
            if depth == 0 {
                return Some(if i < 3 { at + n } else { at - n });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn paint(
        engine: &mut Engine,
        path: &str,
        text: &str,
        rows: Range<usize>,
        changed: usize,
    ) -> Paint {
        let job = Job {
            id: 1,
            path: path.into(),
            text: Rope::from_str(text),
            rows,
            changed,
        };
        engine.paint(&job, &AtomicU64::new(1)).unwrap()
    }
    fn role(p: &Paint, row: usize, byte: usize) -> Role {
        p.rows[row - p.first]
            .iter()
            .find(|t| t.end > byte)
            .unwrap()
            .role
    }
    #[test]
    fn matching_reaches_offscreen_brackets_and_ignores_literals() {
        let mut doc = Document::default();
        let text = format!("fn ю() {{\n{}    '}}';\n}}\n", "    a();\n".repeat(500));
        doc.insert(&text);
        let (open, close) = (7, text.chars().count() - 2);
        doc.path = Some("a.rs".into());
        assert_eq!(matching(&doc, open), Some(close));
        assert_eq!(matching(&doc, close + 1), Some(open));
        assert_eq!(matching(&doc, 1), None);
        // Plain text just counts, so the quoted bracket closes the block.
        doc.path = None;
        assert_eq!(matching(&doc, open), Some(close - 4));
        assert_eq!(matching(&doc, close), None);
        assert_eq!(matching(&doc, 5), Some(4));
    }
    #[test]
    fn multiline_context_survives_scrolling_and_is_invalidated_by_edits() {
        let mut engine = Engine::new();
        let body = format!(
            "{}fn demo() {{}}\n*/\nfn main() {{}}\n",
            "word\n".repeat(75)
        );
        let p = paint(&mut engine, "sample.rs", &format!("/*\n{body}"), 75..79, 0);
        assert_eq!(role(&p, 76, 3), Role::Comment);
        assert_eq!(role(&p, 78, 3), Role::Function);
        let p = paint(
            &mut engine,
            "sample.rs",
            &format!("/*\n{body}"),
            76..77,
            usize::MAX,
        );
        assert_eq!(role(&p, 76, 3), Role::Comment);
        let p = paint(&mut engine, "sample.rs", &format!("//\n{body}"), 76..77, 0);
        assert_eq!(role(&p, 76, 3), Role::Function);
    }
    #[test]
    fn quoted_keys_are_distinct_from_values_and_do_not_change_bracket_depth() {
        let mut engine = Engine::new();
        let p = paint(
            &mut engine,
            "theme.json",
            "{\"[key\": \"[text]\", \"a\": []}",
            0..1,
            0,
        );
        assert_eq!(role(&p, 0, 3), Role::Attribute);
        assert_eq!(role(&p, 0, 11), Role::String);
        assert_eq!(p.pairs.len(), 2);
        let p = paint(
            &mut engine,
            "lib.rs",
            "let цвета = vec![\"синий\"];",
            0..1,
            0,
        );
        assert_eq!(role(&p, 0, "let цвета = ".len()), Role::Function);
    }
    #[test]
    fn brackets_skip_python_strings_and_comments_and_use_character_offsets() {
        let mut engine = Engine::new();
        let text = "x = '''первая\n[строка]'''\ny = func([1]) # (ignored)\n";
        let p = paint(&mut engine, "demo.py", text, 0..3, 0);
        assert_eq!(role(&p, 1, 1), Role::String);
        assert_eq!(role(&p, 2, 8), Role::Bracket(0));
        assert_eq!(role(&p, 2, 9), Role::Bracket(1));
        assert_eq!(role(&p, 2, 10), Role::Number);
        let pos = text.chars().position(|c| c == '(').unwrap();
        assert_eq!(p.pairs, vec![(pos + 1, pos + 3), (pos, pos + 4)]);
    }
}
