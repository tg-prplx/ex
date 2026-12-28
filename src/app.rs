mod editing;
pub mod files;
mod intelligence;
use crate::{
    document::{Document, resolve},
    explorer::{Explorer, Finder},
    syntax,
    ui::{Appearance, Minimap},
};
use crate::{
    git::Git,
    lsp::{Lsp, Point, Request, Target},
    search::{Hit, Search},
};
use crossterm::event::{
    KeyCode as K, KeyEvent, KeyModifiers as M, MouseButton, MouseEvent, MouseEventKind as Mouse,
};
pub use intelligence::Popup;
use std::{
    io,
    path::{Path, PathBuf},
};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    New,
    Open,
    Quick,
    Save,
    SaveAs,
    Close,
    Quit,
    Next,
    Prev,
    Toggle,
    Focus,
    Refresh,
    Find,
    Again,
    Previous,
    Replace,
    Go,
    Undo,
    Redo,
    Copy,
    Cut,
    Paste,
    Select,
    Line,
    Duplicate,
    Comment,
    MoveUp,
    MoveDown,
    DeleteLine,
    JoinLines,
    SortLines,
    TrimLines,
    Uppercase,
    Lowercase,
    LineEndings,
    Bracket,
    FindCase,
    FindWord,
    FindRegex,
    Project,
    Changes,
    Problems,
    Back,
    Zen,
    Theme,
    Icons,
    MinimapToggle,
    Whitespace,
    ToggleAi,
    TriggerAi,
    Palette,
    LspRequest(Request),
    Restart,
    NewFile,
    NewFolder,
    RenameEntry,
    DeleteEntry,
    Reload,
    Reopen,
    Recent,
    SaveAll,
    NextChange,
    PrevChange,
    Revert,
}
use Action::*;

pub const COMMANDS: &[(Action, &str, &str)] = &[
    (Quick, "Go to File", "Ctrl+P"),
    (Project, "Search in Files", "Ctrl+J"),
    (
        LspRequest(Request::Completion),
        "Trigger Suggestions",
        "Ctrl+Space",
    ),
    (TriggerAi, "AI: Suggest Inline", "Alt+\\"),
    (ToggleAi, "Toggle AI Completion", ""),
    (LspRequest(Request::Hover), "Show Hover", "F4"),
    (LspRequest(Request::Definition), "Go to Definition", "F12"),
    (
        LspRequest(Request::References),
        "Find All References",
        "Shift+F12",
    ),
    (Back, "Go Back", "Alt+B"),
    (LspRequest(Request::Symbols), "Go to Symbol in File", "F6"),
    (LspRequest(Request::Format), "Format Document", "Alt+F"),
    (Problems, "Show Problems", "F8"),
    (Changes, "Git: Changed Files", "F9"),
    (NextChange, "Git: Next Change", "Alt+N"),
    (PrevChange, "Git: Previous Change", "Alt+P"),
    (Revert, "Git: Revert Change at Cursor", ""),
    (LspRequest(Request::Rename), "Rename Symbol…", "Shift+F2"),
    (Theme, "Cycle Color Theme", "F10"),
    (Icons, "Toggle Nerd Font Icons", ""),
    (MinimapToggle, "Toggle Minimap", "F7"),
    (Whitespace, "Toggle Render Whitespace", ""),
    (Zen, "Toggle Zen Mode", "F11"),
    (Restart, "Restart Language Servers", ""),
    (Open, "Open or Create by Path", "Ctrl+O"),
    (New, "New Text File", "Ctrl+N"),
    (Recent, "Open Recent…", "Alt+E"),
    (Reopen, "Reopen Closed Tab", "Ctrl+T"),
    (Reload, "Reload from Disk", ""),
    (NewFile, "Explorer: New File…", "N"),
    (NewFolder, "Explorer: New Folder…", "Shift+N"),
    (RenameEntry, "Explorer: Rename…", "R"),
    (DeleteEntry, "Explorer: Delete…", "Delete"),
    (Save, "Save", "Ctrl+S"),
    (SaveAs, "Save As…", "F2"),
    (SaveAll, "Save All", "Alt+S"),
    (Find, "Find", "Ctrl+F"),
    (Again, "Find Next", "F3"),
    (Previous, "Find Previous", "Shift+F3"),
    (Replace, "Replace All…", "Ctrl+R"),
    (Go, "Go to Line…", "Ctrl+G"),
    (Toggle, "Toggle Explorer", "Ctrl+B"),
    (Focus, "Focus Explorer / Editor", "Ctrl+E"),
    (Refresh, "Refresh Explorer", "F5"),
    (Next, "Next Tab", "Alt+Right"),
    (Prev, "Previous Tab", "Alt+Left"),
    (Undo, "Undo", "Ctrl+Z"),
    (Redo, "Redo", "Ctrl+Y"),
    (Copy, "Copy", "Ctrl+C"),
    (Cut, "Cut", "Ctrl+X"),
    (Paste, "Paste", "Ctrl+V"),
    (Select, "Select All", "Ctrl+A"),
    (Line, "Select Line", "Ctrl+L"),
    (Duplicate, "Duplicate Selection or Line", "Ctrl+D"),
    (Comment, "Toggle Line Comment", "Ctrl+/"),
    (MoveUp, "Move Line Up", "Alt+Up"),
    (MoveDown, "Move Line Down", "Alt+Down"),
    (DeleteLine, "Delete Line", "Alt+K"),
    (JoinLines, "Join Lines", "Alt+J"),
    (SortLines, "Sort Selected Lines", ""),
    (TrimLines, "Trim Trailing Whitespace", ""),
    (Uppercase, "Uppercase Selection", ""),
    (Lowercase, "Lowercase Selection", ""),
    (LineEndings, "Toggle Line Endings LF/CRLF", ""),
    (Bracket, "Go to Matching Bracket", "Alt+M"),
    (FindCase, "Find: Toggle Match Case", ""),
    (FindWord, "Find: Toggle Whole Word", ""),
    (FindRegex, "Find: Toggle Regular Expression", ""),
    (Close, "Close Tab", "Ctrl+W"),
    (Quit, "Quit", "Ctrl+Q"),
];

#[derive(Clone, Copy, PartialEq)]
pub enum After {
    Stay,
    CloseTab,
    Exit,
}
#[derive(PartialEq)]
pub enum Kind {
    Palette,
    Files,
    Project,
    Targets(&'static str),
    Path,
    SavePath(After),
    Search,
    Pattern,
    Replacement,
    LineNumber,
    Unsaved(After),
    Overwrite(PathBuf, After),
    // Folder, and whether to create a folder in it.
    Create(PathBuf, bool),
    Rename(PathBuf),
    Trash(PathBuf),
    Reload,
    Recent,
    Symbol,
}

pub struct Dialog {
    pub kind: Kind,
    pub input: String,
    pub cursor: usize,
    pub selected: usize,
    pub commands: Vec<usize>,
    pub files: Vec<PathBuf>,
    pub hits: Vec<Hit>,
    pub targets: Vec<Target>,
    pub filtered: Vec<usize>,
}
impl Dialog {
    pub fn len(&self) -> usize {
        self.files.len() + self.commands.len() + self.hits.len() + self.filtered.len()
    }
    pub fn confirm(&self) -> bool {
        matches!(
            self.kind,
            Kind::Unsaved(_) | Kind::Overwrite(..) | Kind::Trash(_) | Kind::Reload
        )
    }
    fn update(&mut self, finder: Option<&Finder>) {
        if self.kind == Kind::Palette {
            let query = self.input.to_lowercase();
            self.commands = COMMANDS
                .iter()
                .enumerate()
                .filter_map(|(i, (_, name, key))| {
                    (name.to_lowercase().contains(&query) || key.to_lowercase().contains(&query))
                        .then_some(i)
                })
                .collect();
        } else if matches!(self.kind, Kind::Targets(_) | Kind::Recent) {
            let query = self.input.to_lowercase();
            self.filtered = self
                .targets
                .iter()
                .enumerate()
                .filter_map(|(i, t)| {
                    (query.is_empty()
                        || t.label.to_lowercase().contains(&query)
                        || t.path.to_string_lossy().to_lowercase().contains(&query))
                    .then_some(i)
                })
                .collect();
        } else if self.kind == Kind::Files
            && let Some(finder) = finder
        {
            self.files = finder.matches(&self.input);
        }
        self.selected = self.selected.min(self.len().saturating_sub(1));
    }
    fn insert(&mut self, s: &str) {
        let s = s.lines().next().unwrap_or_default();
        self.input.insert_str(self.cursor, s);
        self.cursor += s.len();
    }
    fn key(&mut self, k: KeyEvent) {
        let prev = || {
            self.input[..self.cursor]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        };
        let next = || {
            self.cursor
                + self.input[self.cursor..]
                    .graphemes(true)
                    .next()
                    .map_or(0, str::len)
        };
        match k.code {
            K::Left => self.cursor = prev(),
            K::Right => self.cursor = next(),
            K::Home => self.cursor = 0,
            K::End => self.cursor = self.input.len(),
            K::Backspace => {
                let p = prev();
                self.input.drain(p..self.cursor);
                self.cursor = p;
            }
            K::Delete => {
                self.input.drain(self.cursor..next());
            }
            K::Char('u') if k.modifiers.contains(M::CONTROL) => {
                self.input.clear();
                self.cursor = 0;
            }
            K::Char(c) if !k.modifiers.intersects(M::CONTROL | M::ALT | M::SUPER) => {
                self.insert(c.encode_utf8(&mut [0; 4]))
            }
            _ => return,
        }
        self.selected = 0;
    }
}

#[derive(Default)]
pub struct View {
    pub side: usize,
    pub text_x: usize,
    pub height: usize,
    pub tabs: Vec<(std::ops::Range<usize>, usize)>,
    pub choices: Option<(ratatui::layout::Rect, usize)>,
    pub buttons: Vec<(ratatui::layout::Rect, Action)>,
    pub editor_y: usize,
    pub minimap: Minimap,
    pub syntax: syntax::Highlighter,
}

pub struct App {
    pub docs: Vec<Document>,
    pub active: usize,
    pub tree: Explorer,
    pub sidebar: bool,
    pub focus: bool,
    pub dialog: Option<Dialog>,
    pub message: String,
    pub error: bool,
    pub query: String,
    pub find: crate::document::Options,
    pub view: View,
    pub follow: bool,
    pub done: bool,
    pub lsp: Lsp,
    pub git: Git,
    pub changes: crate::changes::Changes,
    pub popup: Option<Popup>,
    pub inline: crate::inline::Inline,
    pub zen: bool,
    pub appearance: Appearance,
    pub searcher: Option<Search>,
    completion_due: Option<std::time::Instant>,
    back: Vec<(PathBuf, Point)>,
    finder: Option<Finder>,
    dragging: bool,
    clipboard: crate::platform::Clipboard,
    files: files::Files,
}

impl App {
    pub fn new(root: PathBuf, paths: Vec<PathBuf>, directory: bool) -> io::Result<Self> {
        let mut app = Self {
            docs: vec![Document::default()],
            active: 0,
            git: Git::new(&root),
            changes: Default::default(),
            lsp: Lsp::default(),
            popup: None,
            inline: crate::inline::Inline::default(),
            zen: false,
            appearance: Appearance::load()?,
            searcher: None,
            completion_due: None,
            back: Vec::new(),
            files: files::Files::new(&root),
            tree: Explorer::new(root),
            sidebar: true,
            focus: false,
            dialog: None,
            message: String::new(),
            error: false,
            query: String::new(),
            find: Default::default(),
            view: View::default(),
            follow: true,
            done: false,
            finder: None,
            dragging: false,
            clipboard: crate::platform::Clipboard::default(),
        };
        for path in paths {
            app.open(&path)
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
        }
        app.switch(0);
        app.focus = directory && app.doc().path.is_none();
        Ok(app)
    }
    pub fn doc(&self) -> &Document {
        &self.docs[self.active]
    }
    fn edit(&mut self) -> &mut Document {
        &mut self.docs[self.active]
    }
    pub fn indexing(&self) -> bool {
        self.finder.as_ref().is_some_and(Finder::busy)
    }
    pub fn poll_files(&mut self) {
        if let Some(finder) = self.finder.as_mut()
            && finder.update()
            && let Some(dialog) = self.dialog.as_mut()
        {
            dialog.update(Some(finder));
        }
    }
    fn prompt(&mut self, kind: Kind) {
        if kind == Kind::Files {
            self.finder = Some(Finder::new(&self.tree.root));
        }
        let mut dialog = Dialog {
            kind,
            input: String::new(),
            cursor: 0,
            selected: 0,
            commands: Vec::new(),
            files: Vec::new(),
            targets: Vec::new(),
            hits: Vec::new(),
            filtered: Vec::new(),
        };
        dialog.update(self.finder.as_ref());
        self.dialog = Some(dialog);
    }
    fn search_project(&mut self) {
        if let Some(dialog) = &mut self.dialog
            && dialog.kind == Kind::Project
        {
            dialog.hits.clear();
            dialog.selected = 0;
            self.searcher =
                (!dialog.input.is_empty()).then(|| Search::new(&self.tree.root, &dialog.input));
        }
    }
    fn dismiss(&mut self) {
        self.dialog = None;
        self.searcher = None;
        self.finder = None;
    }
    fn switch(&mut self, index: usize) {
        self.clear_assist();
        if let Some(doc) = self.docs.get(self.active) {
            self.lsp.flush(doc, false);
        }
        self.active = index;
        self.docs[index].reparse_from = 0;
        self.focus = false;
        self.follow = true;
        if let Some(path) = &self.docs[index].path {
            self.tree.reveal(path);
        }
    }
    fn open(&mut self, path: &Path) -> io::Result<()> {
        let path = resolve(path)?;
        if let Some(i) = self
            .docs
            .iter()
            .position(|doc| doc.path.as_ref() == Some(&path))
        {
            self.switch(i);
            return Ok(());
        }
        let doc = Document::open(path.clone())?;
        self.files.touch(&path);
        if self.doc().path.is_none() && !self.doc().dirty() && self.doc().len() == 0 {
            self.docs[self.active] = doc;
            self.switch(self.active);
        } else {
            self.docs.push(doc);
            self.switch(self.docs.len() - 1);
        }
        Ok(())
    }
    fn save(&mut self, path: Option<PathBuf>, after: After, overwrite: bool) -> io::Result<()> {
        let Some(path) = path else {
            self.prompt(Kind::SavePath(after));
            return Ok(());
        };
        if self
            .docs
            .iter()
            .enumerate()
            .any(|(i, d)| i != self.active && d.path.as_ref() == Some(&path))
        {
            return Err(io::Error::other("Already open in another tab"));
        }
        let previous = self.doc().path.clone();
        match self.edit().save(path.clone(), overwrite) {
            Err(e) if !overwrite && e.kind() == io::ErrorKind::AlreadyExists => {
                self.prompt(Kind::Overwrite(path, after))
            }
            Err(e) => return Err(e),
            Ok(()) => {
                if let Some(old) = previous
                    && old != path
                {
                    self.lsp.close(&old);
                }
                self.lsp.flush(&self.docs[self.active], true);
                self.git.refresh();
                self.tree.reveal(&path);
                self.files.touch(&path);
                self.message = format!("Saved {}", self.doc().name());
                self.finish(after);
            }
        }
        Ok(())
    }
    fn finish(&mut self, after: After) {
        if after == After::Stay {
            return;
        }
        let doc = self.docs.remove(self.active);
        if let Some(file) = &doc.path {
            self.lsp.close(file);
        }
        self.retire(&doc);
        if after == After::Exit {
            if let Some(i) = self.docs.iter().position(Document::dirty) {
                self.switch(i);
                self.prompt(Kind::Unsaved(after));
            } else {
                self.done = true;
            }
        } else {
            if self.docs.is_empty() {
                self.docs.push(Document::default());
            }
            self.switch(self.active.min(self.docs.len() - 1));
        }
    }
    fn run(&mut self, action: Action) -> io::Result<()> {
        if !matches!(
            action,
            Focus | Toggle | Refresh | NewFile | NewFolder | RenameEntry | DeleteEntry
        ) {
            self.focus = false;
        }
        match action {
            New => {
                self.docs.push(Document::default());
                self.switch(self.docs.len() - 1);
            }
            Palette => self.prompt(Kind::Palette),
            NewFile | NewFolder | RenameEntry | DeleteEntry | Reload | Reopen | Recent => {
                self.run_files(action)?
            }
            Project => self.prompt(Kind::Project),
            Changes => self.changes(),
            Problems => self.problems(),
            SaveAll => self.save_all()?,
            NextChange | PrevChange => self.go_to_change(action == PrevChange),
            Revert => {
                self.changes.revert(&mut self.docs[self.active])?;
                self.message = "Reverted to the Git version   Ctrl+Z undo".into();
            }
            LspRequest(kind) => self.ask_server(kind)?,
            Restart => {
                self.lsp = Lsp::default();
                self.message = "Restarting language servers".into();
            }
            Zen => self.zen = !self.zen,
            ToggleAi => {
                if !self.appearance.ai && !crate::inline::installed() {
                    return Err(io::Error::other(if crate::inline::SUPPORTED {
                        "Install Wisp: sh scripts/install-wisp.sh"
                    } else {
                        "AI completion needs a Mac with Apple silicon"
                    }));
                }
                self.inline = crate::inline::Inline::default();
                self.appearance.ai = !self.appearance.ai;
                self.appearance.save()?;
                self.message = if self.appearance.ai {
                    "Wisp: on"
                } else {
                    "Wisp: off"
                }
                .into();
            }
            TriggerAi => {
                if !self.appearance.ai {
                    return Err(io::Error::other("F1: Toggle AI Completion"));
                }
                if !self.doc().selection().is_empty() || self.doc().in_snippet() {
                    return Err(io::Error::other(
                        "Finish the snippet or clear the selection first",
                    ));
                }
                self.inline.schedule(true);
            }
            Theme | Icons | MinimapToggle | Whitespace => {
                let prefs = &mut self.appearance;
                self.message = match action {
                    Theme => {
                        prefs.theme = prefs.theme.next();
                        format!("Theme: {}", prefs.theme.name())
                    }
                    Icons => {
                        prefs.icons = !prefs.icons;
                        format!(
                            "Nerd Font icons: {}",
                            if prefs.icons { "on" } else { "off" }
                        )
                    }
                    MinimapToggle => {
                        prefs.minimap = !prefs.minimap;
                        format!(
                            "Minimap: {}",
                            if prefs.minimap {
                                "on for long files in wide windows"
                            } else {
                                "off"
                            }
                        )
                    }
                    _ => {
                        prefs.whitespace = !prefs.whitespace;
                        format!(
                            "Whitespace: {}",
                            if prefs.whitespace {
                                "visible"
                            } else {
                                "hidden"
                            }
                        )
                    }
                };
                prefs.save()?;
            }
            Back => {
                if let Some((path, point)) = self.back.pop() {
                    self.jump(&path, point)?;
                } else {
                    self.message = "No earlier location".into();
                }
            }
            Open => self.prompt(Kind::Path),
            Quick => self.prompt(Kind::Files),
            Save => self.save(self.doc().path.clone(), After::Stay, false)?,
            SaveAs => self.prompt(Kind::SavePath(After::Stay)),
            Close if self.doc().dirty() => self.prompt(Kind::Unsaved(After::CloseTab)),
            Close => self.finish(After::CloseTab),
            Quit => {
                self.remember_tabs();
                if let Some(index) = self.docs.iter().position(Document::dirty) {
                    if !self.doc().dirty() {
                        self.switch(index);
                    }
                    self.prompt(Kind::Unsaved(After::Exit));
                } else {
                    self.done = true;
                }
            }
            Next => self.switch((self.active + 1) % self.docs.len()),
            Prev => self.switch((self.active + self.docs.len() - 1) % self.docs.len()),
            Toggle => {
                self.sidebar = self.zen || !self.sidebar;
                self.zen = false;
                self.focus = false;
            }
            Focus => {
                self.zen = false;
                self.focus = !self.focus;
                self.sidebar = true;
            }
            Refresh => {
                self.tree.refresh()?;
                self.git.refresh();
            }
            Find => self.prompt(Kind::Search),
            Again | Previous => self.search(action == Previous)?,
            Replace => self.prompt(Kind::Pattern),
            Go => self.prompt(Kind::LineNumber),
            Undo | Redo => self.edit().history(action == Redo),
            Select => {
                let len = self.doc().len();
                self.edit().select(0..len);
            }
            Line => {
                let range = self.doc().line_range();
                self.edit().select(range);
            }
            Duplicate => self.edit().duplicate(),
            MoveUp | MoveDown => self.edit().move_lines(action == MoveDown),
            DeleteLine | JoinLines | SortLines | TrimLines | Uppercase | Lowercase
            | LineEndings => self.edit_lines(action),
            Bracket => self.matching_bracket(),
            FindCase | FindWord | FindRegex => self.find_option(action),
            Comment => {
                let marker = syntax::comment_marker(syntax::language(self.doc().path.as_deref()));
                self.edit().comment(marker);
            }
            Copy | Cut => {
                let mut sel = self.doc().selection();
                if sel.is_empty() {
                    sel = self.doc().line_range();
                }
                if !sel.is_empty() {
                    let text = self.doc().text().slice(sel.clone()).to_string();
                    self.clipboard.set(&text)?;
                    if action == Cut {
                        self.edit().select(sel);
                        self.edit().insert("");
                    }
                    self.message = if action == Cut { "Cut" } else { "Copied" }.into();
                }
            }
            Paste => {
                let text = self.clipboard.get()?;
                self.paste(&text);
            }
        }
        Ok(())
    }
    fn submit(&mut self) -> io::Result<()> {
        let dialog = self.dialog.take().unwrap();
        self.finder = None;
        self.searcher = None;
        let s = dialog.input;
        match dialog.kind {
            Kind::Palette => {
                if let Some(&i) = dialog.commands.get(dialog.selected) {
                    self.run(COMMANDS[i].0)?;
                }
            }
            Kind::Files => {
                if let Some(file) = dialog.files.get(dialog.selected) {
                    self.open(&self.tree.root.join(file))?;
                }
            }
            Kind::Project => {
                if let Some(hit) = dialog.hits.get(dialog.selected) {
                    self.remember();
                    self.open(&hit.path)?;
                    let row = hit.row.min(self.doc().text().len_lines() - 1);
                    let pos = self.doc().start(row) + hit.col.min(self.doc().line(row).len_chars());
                    self.edit().goto(pos, false);
                }
            }
            Kind::Targets(_) => {
                if let Some(&i) = dialog.filtered.get(dialog.selected) {
                    let target = &dialog.targets[i];
                    self.remember();
                    self.jump(&target.path, target.point)?;
                }
            }
            Kind::Symbol if s.trim().is_empty() => (),
            Kind::Symbol => {
                self.lsp.rename(&self.docs[self.active], s.trim())?;
                self.message = "Language server…".into();
            }
            Kind::Recent => {
                if let Some(&i) = dialog.filtered.get(dialog.selected) {
                    self.open(&dialog.targets[i].path)?;
                }
            }
            Kind::Create(..) | Kind::Rename(_) => self.submit_name(dialog.kind, s)?,
            Kind::Path | Kind::SavePath(_) if s.is_empty() => (),
            Kind::Path | Kind::SavePath(_) => {
                let path = if let Some(rest) = s
                    .strip_prefix("~/")
                    .or_else(|| s.strip_prefix(r"~\").filter(|_| cfg!(windows)))
                {
                    std::env::home_dir()
                        .ok_or_else(|| io::Error::other("No home directory"))?
                        .join(rest)
                } else {
                    self.tree.root.join(&s)
                };
                if let Kind::SavePath(after) = dialog.kind {
                    self.save(Some(resolve(&path)?), after, false)?;
                } else if path.is_dir() {
                    self.tree = Explorer::new(crate::platform::canonicalize(&path)?);
                    self.git = Git::new(&self.tree.root);
                    self.lsp = Lsp::default();
                    self.zen = false;
                    self.sidebar = true;
                    self.focus = true;
                } else {
                    self.open(&path)?;
                }
            }
            Kind::Search => {
                if !s.is_empty() {
                    self.set_query(Kind::Search, s)?;
                }
                self.search(false)?;
            }
            Kind::Pattern if !s.is_empty() => {
                self.set_query(Kind::Pattern, s)?;
                self.prompt(Kind::Replacement);
            }
            Kind::Replacement => self.replace_all(&s)?,
            Kind::LineNumber => {
                let row = s
                    .trim()
                    .parse::<usize>()
                    .ok()
                    .filter(|n| *n > 0 && *n <= self.doc().text().len_lines())
                    .ok_or_else(|| io::Error::other("Invalid line number"))?;
                let pos = self.doc().start(row - 1);
                self.edit().goto(pos, false);
            }
            _ => (),
        }
        Ok(())
    }
    fn dialog_key(&mut self, k: KeyEvent) -> io::Result<()> {
        let dialog = self.dialog.as_mut().unwrap();
        match (&dialog.kind, k.code) {
            (_, K::Esc) => self.dismiss(),
            (_, K::Char('q')) if k.modifiers.contains(M::CONTROL) && !dialog.confirm() => {
                self.dismiss();
                self.run(Quit)?;
            }
            (Kind::Unsaved(after), K::Char('s' | 'S') | K::Enter) => {
                let after = *after;
                self.dismiss();
                self.save(self.doc().path.clone(), after, false)?;
            }
            (Kind::Unsaved(after), K::Char('d' | 'D')) => {
                let after = *after;
                self.dismiss();
                self.finish(after);
            }
            (Kind::Overwrite(path, after), K::Char('y' | 'Y')) => {
                let path = path.clone();
                let after = *after;
                self.dismiss();
                self.save(Some(path), after, true)?;
            }
            (Kind::Trash(_) | Kind::Reload, K::Char('y' | 'Y')) => self.confirmed()?,
            _ if dialog.confirm() => (),
            (Kind::Search | Kind::Pattern, K::Char(c @ ('c' | 'w' | 'r')))
                if k.modifiers.contains(M::ALT) && !k.modifiers.contains(M::CONTROL) =>
            {
                self.find_option(match c {
                    'c' => FindCase,
                    'w' => FindWord,
                    _ => FindRegex,
                });
                self.message.clear();
            }
            (_, K::Enter) => self.submit()?,
            (_, K::Up | K::Down | K::Tab) if dialog.len() > 0 => {
                let n = dialog.len();
                dialog.selected = (dialog.selected + if k.code == K::Up { n - 1 } else { 1 }) % n;
            }
            (_, K::Char('v')) if k.modifiers.contains(M::CONTROL) => {
                let text = self.clipboard.get()?;
                self.paste(&text);
            }
            _ => {
                dialog.key(k);
                dialog.update(self.finder.as_ref());
                if matches!(k.code, K::Char(_) | K::Backspace | K::Delete) {
                    self.search_project();
                }
            }
        }
        Ok(())
    }
    pub fn paste(&mut self, s: &str) {
        self.clear_assist();
        if let Some(d) = self.dialog.as_mut() {
            if !d.confirm() {
                d.insert(s);
                d.selected = 0;
                d.update(self.finder.as_ref());
                self.search_project();
            }
        } else if !self.focus {
            self.edit().paste(s);
            self.follow = true;
        }
    }
    fn tree_open(&mut self) -> io::Result<()> {
        if let Some(path) = self.tree.activate()? {
            self.open(&path)?;
        }
        Ok(())
    }
    pub fn key(&mut self, k: KeyEvent) -> io::Result<()> {
        let mut k = crate::input::normalize(k, cfg!(windows));
        // Answers and explorer commands are single letters, not text.
        if let K::Char(c) = k.code
            && self.dialog.as_ref().map_or(self.focus, Dialog::confirm)
        {
            k.code = K::Char(crate::input::latin(c));
        }
        self.message.clear();
        self.error = false;
        self.follow = true;
        if self.dialog.is_some() {
            return self.dialog_key(k);
        }
        if self.popup_key(k)? {
            return Ok(());
        }
        let ctrl = k.modifiers.intersects(M::CONTROL | M::SUPER);
        let alt = k.modifiers.contains(M::ALT);
        let shift = k.modifiers.contains(M::SHIFT);
        if k.code == K::F(1)
            || (ctrl && (k.code == K::Char('k') || (shift && matches!(k.code, K::Char('p' | 'P')))))
        {
            self.prompt(Kind::Palette);
            return Ok(());
        }
        let action = match k.code {
            K::F(2) if shift => LspRequest(Request::Rename),
            K::F(2) => SaveAs,
            K::F(3) if shift => Previous,
            K::F(3) => Again,
            K::F(5) => Refresh,
            K::F(4) => LspRequest(Request::Hover),
            K::F(6) => LspRequest(Request::Symbols),
            K::F(7) => MinimapToggle,
            K::F(10) => Theme,
            K::F(8) => Problems,
            K::F(9) => Changes,
            K::F(11) => Zen,
            K::F(12) if shift => LspRequest(Request::References),
            K::F(12) => LspRequest(Request::Definition),
            K::Char('\\') if alt => TriggerAi,
            K::Char('b') if alt => Back,
            K::Char('k') if alt => DeleteLine,
            K::Char('j') if alt => JoinLines,
            K::Char('m') if alt => Bracket,
            K::Char('e') if alt => Recent,
            K::Char('s') if alt => SaveAll,
            K::Char('n') if alt => NextChange,
            K::Char('p') if alt => PrevChange,
            K::Char('f') if alt => LspRequest(Request::Format),
            K::Null => LspRequest(Request::Completion),
            K::Char('f' | 'F') if ctrl && shift => Project,
            K::Right if alt => Next,
            K::Left if alt => Prev,
            K::Tab if ctrl => Next,
            K::BackTab if ctrl => Prev,
            K::Up if alt => MoveUp,
            K::Down if alt => MoveDown,
            K::Char(c) if ctrl => match c.to_ascii_lowercase() {
                's' if shift => SaveAs,
                's' => Save,
                'n' => New,
                't' => Reopen,
                'o' => Open,
                'p' => Quick,
                'j' => Project,
                ' ' | '@' => LspRequest(Request::Completion),
                'q' => Quit,
                'w' => Close,
                'a' => Select,
                'l' => Line,
                'd' => Duplicate,
                'z' if shift => Redo,
                'z' => Undo,
                'y' => Redo,
                'c' => Copy,
                'x' => Cut,
                'v' => Paste,
                'b' => Toggle,
                'e' => Focus,
                'f' => Find,
                'g' => Go,
                'r' | 'h' => Replace,
                '/' | '_' => Comment,
                _ => return Ok(()),
            },
            _ if self.focus => {
                match k.code {
                    K::Up => self.tree.move_by(-1),
                    K::Down => self.tree.move_by(1),
                    K::Left => self.tree.left(),
                    K::Right => self.tree.right()?,
                    K::Enter => self.tree_open()?,
                    K::Esc | K::Tab => self.focus = false,
                    K::Char('N') if !alt => self.run(NewFolder)?,
                    K::Char('n') if !alt => self.run(if shift { NewFolder } else { NewFile })?,
                    K::Char('r' | 'R') if !alt => self.run(RenameEntry)?,
                    K::Delete => self.run(DeleteEntry)?,
                    _ => (),
                }
                return Ok(());
            }
            _ => {
                let page = self.view.height.saturating_sub(1).max(1) as isize;
                let doc = self.edit();
                match k.code {
                    K::Left | K::Right => doc.horizontal(k.code == K::Right, ctrl, shift),
                    K::Up => doc.vertical(-1, shift),
                    K::Down => doc.vertical(1, shift),
                    K::PageUp => doc.vertical(-page, shift),
                    K::PageDown => doc.vertical(page, shift),
                    K::Home if ctrl => doc.goto(0, shift),
                    K::Home => doc.home(shift),
                    K::End => doc.goto(
                        if ctrl {
                            doc.len()
                        } else {
                            doc.start(doc.row()) + doc.line(doc.row()).len_chars()
                        },
                        shift,
                    ),
                    K::Enter => {
                        doc.newline();
                        if self.appearance.ai {
                            self.inline.schedule(false);
                        }
                    }
                    K::Backspace | K::Delete => {
                        doc.delete(k.code == K::Delete, ctrl);
                        if !ctrl && k.code == K::Backspace {
                            self.schedule_completion();
                        }
                    }
                    K::Tab | K::BackTab => doc.indent(shift || k.code == K::BackTab),
                    K::Char(c) if !alt && !c.is_control() => {
                        doc.type_char(c, syntax::language(doc.path.as_deref()) != "Plain Text");
                        self.schedule_completion();
                    }
                    K::Esc => doc.goto(doc.pos(), false),
                    _ => (),
                }
                return Ok(());
            }
        };
        self.run(action)
    }
    pub fn mouse(&mut self, m: MouseEvent) -> io::Result<()> {
        let (x, y) = (m.column as usize, m.row as usize);
        if let Some(dialog) = self.dialog.as_mut() {
            if m.kind == Mouse::Down(MouseButton::Left)
                && let Some((rect, top)) = self.view.choices
                && rect.contains((m.column, m.row).into())
            {
                dialog.selected = top + y - rect.y as usize;
                self.follow = true;
                self.submit()?;
            }
            return Ok(());
        }
        let down = m.kind == Mouse::Down(MouseButton::Left);
        // The extra preview rows are not part of the document.
        let preview_rows = self.inline.text.bytes().filter(|&b| b == b'\n').count();
        if let Some(Popup::Complete {
            items, selected, ..
        }) = &mut self.popup
            && let Some((rect, from)) = self.view.choices
            && rect.contains((m.column, m.row).into())
        {
            let key = match m.kind {
                Mouse::ScrollDown => K::Down,
                Mouse::ScrollUp => K::Up,
                Mouse::Down(MouseButton::Left) => {
                    *selected = (from + y - rect.y as usize).min(items.len() - 1);
                    K::Tab
                }
                _ => return Ok(()),
            };
            return self.key(KeyEvent::new(key, M::NONE));
        }
        if matches!(m.kind, Mouse::ScrollDown | Mouse::ScrollUp) {
            self.clear_assist();
        }
        if down {
            self.dragging = false;
            self.clear_assist();
            if let Some((_, action)) = self
                .view
                .buttons
                .iter()
                .find(|(rect, _)| rect.contains((m.column, m.row).into()))
            {
                return self.run(*action);
            }
        }
        let view = &self.view;
        let start = view.editor_y;
        match m.kind {
            Mouse::Up(_) => self.dragging = false,
            Mouse::ScrollUp | Mouse::ScrollDown => {
                let delta = if m.kind == Mouse::ScrollUp { -3 } else { 3 };
                if x < view.side {
                    self.tree.move_by(delta);
                } else {
                    self.follow = false;
                    let max = self.doc().text().len_lines().saturating_sub(view.height);
                    self.edit().top = self.doc().top.saturating_add_signed(delta).min(max);
                }
            }
            Mouse::Down(MouseButton::Left) | Mouse::Drag(MouseButton::Left)
                if !self.dragging && view.minimap.hit(m.column, m.row).is_some() =>
            {
                let row = view.minimap.hit(m.column, m.row).unwrap();
                let top = row.saturating_sub(view.height / 2);
                self.follow = true;
                self.focus = false;
                let doc = self.edit();
                doc.top = top;
                doc.goto(doc.start(row), false);
            }
            _ if down && y + 2 == start => {
                if let Some((range, i)) = view.tabs.iter().find(|(r, _)| r.contains(&x)) {
                    let close = x + 2 == range.end;
                    let i = *i;
                    self.switch(i);
                    if close {
                        self.run(Close)?;
                    }
                }
            }
            _ if down && x < view.side && (start..start + view.height).contains(&y) => {
                let index = self.tree.top + y - start;
                if index < self.tree.rows.len() {
                    self.tree.selected = index;
                    self.focus = true;
                    self.tree_open()?;
                }
            }
            _ if (down || (self.dragging && m.kind == Mouse::Drag(MouseButton::Left)))
                && (start..start + view.height).contains(&y)
                && x >= view.side =>
            {
                self.focus = false;
                self.dragging = true;
                let mut row = self.doc().top + y - start;
                if preview_rows != 0 && row > self.doc().row() {
                    if row <= self.doc().row() + preview_rows {
                        return Ok(());
                    }
                    row -= preview_rows;
                }
                let pos = self
                    .doc()
                    .at(row, x.saturating_sub(view.text_x) + self.doc().left);
                self.edit()
                    .goto(pos, !down || m.modifiers.contains(M::SHIFT));
            }
            _ => (),
        }
        Ok(())
    }
}
