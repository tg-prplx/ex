use super::*;
use crate::lsp::{self, Point, Suggestion, Target};
use serde_json::Value;
use std::time::{Duration, Instant};

pub enum Popup {
    Complete {
        items: Vec<Suggestion>,
        selected: usize,
        explicit: bool,
    },
    Hover {
        text: String,
        scroll: usize,
    },
}

impl App {
    pub fn waiting(&self) -> bool {
        self.indexing()
            || self.view.syntax.busy()
            || self.lsp.active()
            || self.git.busy()
            || self.changes.busy()
            || self.completion_due.is_some()
            || self.inline.waiting()
            || self.searcher.as_ref().is_some_and(Search::busy)
    }
    pub fn tick(&mut self) -> bool {
        let mut redraw = self.git.poll();
        redraw |= self.tick_files();
        redraw |= self.view.syntax.poll();
        if self.indexing() {
            self.poll_files();
            redraw = true;
        }
        if let Some(search) = &mut self.searcher
            && let Some(dialog) = &mut self.dialog
        {
            redraw |= search.poll(&mut dialog.hits);
        }
        let doc = &self.docs[self.active];
        redraw |= self.changes.poll(doc, self.git.serial());
        let (changed, response) = self.lsp.poll(doc, &self.tree.root);
        redraw |= changed;
        self.lsp.ensure(doc, &self.tree.root);
        if let Some((kind, result)) = response
            && self.dialog.is_none()
            && !self.focus
        {
            if kind != Request::Auto {
                self.message.clear();
            }
            if let Err(e) = result.and_then(|data| self.response(kind, data))
                && kind != Request::Auto
                && !(kind == Request::Completion && self.popup.is_some())
            {
                self.message = e.to_string();
                self.error = true;
            }
        }
        if self
            .completion_due
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(85))
        {
            self.completion_due = None;
            if self.dialog.is_none() && !self.focus {
                self.complete(false);
                redraw |= self.popup.is_some();
            }
        }
        if self.popup.is_some() || self.dialog.is_some() || self.focus {
            self.inline.cancel();
        } else if self.inline.waiting() {
            match self.inline.tick(&self.docs[self.active]) {
                Ok(changed) => redraw |= changed,
                Err(err) => {
                    self.appearance.ai = false;
                    self.inline = crate::inline::Inline::default();
                    self.message = format!("AI disabled: {err}");
                    self.error = true;
                    redraw = true;
                }
            }
        }
        redraw
    }
    pub(super) fn schedule_completion(&mut self) {
        let doc = &self.docs[self.active];
        if doc.in_snippet() {
            return;
        }
        if self.appearance.ai && self.popup.is_none() {
            self.inline.schedule(false);
        }
        let mut chars = doc.text().chars_at(doc.pos());
        let Some(last) = chars.prev() else { return };
        let prev = chars.prev();
        let member = last == '.' || (last == ':' && prev == Some(':'));
        let word = (last == '_' || last.is_alphanumeric())
            && prev.is_some_and(|c| c == '_' || c.is_alphanumeric() || matches!(c, '.' | ':'));
        if member || word || self.popup.is_some() {
            self.completion_due = Some(Instant::now());
        }
    }
    fn complete(&mut self, manual: bool) {
        let doc = &self.docs[self.active];
        let kind = if manual {
            Request::Completion
        } else {
            Request::Auto
        };
        let pending = self.lsp.request(doc, kind).is_ok();
        if self.popup.is_none() {
            let items = Suggestion::local(doc, manual);
            if !items.is_empty() {
                self.popup = Some(Popup::Complete {
                    items,
                    selected: 0,
                    explicit: manual,
                });
            } else if manual {
                self.message = if pending {
                    "Language server…"
                } else {
                    "No completions"
                }
                .into();
            }
        }
    }
    pub(super) fn ask_server(&mut self, kind: Request) -> io::Result<()> {
        let doc = &self.docs[self.active];
        self.lsp.ensure(doc, &self.tree.root);
        if kind == Request::Completion {
            self.complete(true);
            return Ok(());
        }
        if kind == Request::Rename {
            let name = self.doc().word();
            if name.is_empty() {
                return Err(io::Error::other("Put the cursor on a name to rename it"));
            }
            self.ask(Kind::Symbol, name);
            return Ok(());
        }
        self.lsp.request(doc, kind)?;
        self.message = "Language server…".into();
        Ok(())
    }
    pub(super) fn clear_assist(&mut self) {
        self.inline.cancel();
        self.completion_due = None;
        self.lsp.cancel();
        self.popup = None;
    }
    pub(super) fn popup_key(&mut self, key: KeyEvent) -> io::Result<bool> {
        self.completion_due = None;
        self.lsp.cancel();
        let code = key.code;
        if self.popup.is_none()
            && !self.inline.text.is_empty()
            && code == K::Tab
            && key.modifiers.is_empty()
        {
            let text = std::mem::take(&mut self.inline.text);
            self.edit().paste(&text);
            return Ok(true);
        }
        let dismiss = code == K::Esc && (!self.inline.text.is_empty() || self.inline.waiting());
        self.inline.cancel();
        let Some(mut popup) = self.popup.take() else {
            if dismiss {
                return Ok(true);
            }
            return Ok(false);
        };
        if code == K::Esc {
            return Ok(true);
        }
        match &mut popup {
            Popup::Complete {
                items,
                selected,
                explicit,
            } => match code {
                K::Down | K::Up | K::PageDown | K::PageUp if key.modifiers.is_empty() => {
                    *explicit = true;
                    *selected = match code {
                        K::Up => (*selected + items.len() - 1) % items.len(),
                        K::Down => (*selected + 1) % items.len(),
                        K::PageUp => selected.saturating_sub(8),
                        _ => (*selected + 8).min(items.len() - 1),
                    };
                }
                K::Tab | K::Enter if key.modifiers.is_empty() && (code == K::Tab || *explicit) => {
                    items.swap_remove(*selected).accept(self.edit())?;
                    return Ok(true);
                }
                K::Char(c)
                    if (c == '_' || c.is_alphanumeric())
                        && !key.modifiers.intersects(M::CONTROL | M::ALT | M::SUPER)
                        && self.doc().selection().is_empty() =>
                {
                    let doc = self.edit();
                    doc.type_char(c, false);
                    Suggestion::refine(items, doc);
                    *selected = 0;
                    if !items.is_empty() {
                        self.popup = Some(popup);
                    }
                    self.schedule_completion();
                    return Ok(true);
                }
                _ => return Ok(false),
            },
            Popup::Hover { text, scroll } => match code {
                K::PageDown | K::Down => {
                    *scroll = (*scroll + 1).min(text.lines().count().saturating_sub(1))
                }
                K::PageUp | K::Up => *scroll = scroll.saturating_sub(1),
                _ => return Ok(false),
            },
        }
        self.popup = Some(popup);
        Ok(true)
    }
    pub(super) fn remember(&mut self) {
        if let Some(path) = &self.doc().path {
            let item = (path.clone(), Point::from(self.doc(), self.doc().pos()));
            if self.back.last() != Some(&item) {
                self.back.push(item);
            }
        }
    }
    pub(super) fn jump(&mut self, path: &Path, point: Point) -> io::Result<()> {
        self.open(path)?;
        let pos = point.offset(self.doc()).unwrap_or_else(|| {
            self.doc()
                .start(point.row.min(self.doc().text().len_lines() - 1))
        });
        self.edit().goto(pos, false);
        self.follow = true;
        Ok(())
    }
    fn targets(&mut self, title: &'static str, targets: Vec<Target>) {
        if targets.is_empty() {
            self.message = format!("No {}", title.to_lowercase());
            return;
        }
        self.prompt(Kind::Targets(title));
        let dialog = self.dialog.as_mut().unwrap();
        dialog.targets = targets;
        dialog.update(None);
    }
    pub(super) fn problems(&mut self) {
        let targets = self
            .docs
            .iter()
            .filter_map(|doc| doc.path.as_ref().map(|p| (doc, p)))
            .flat_map(|(doc, file)| {
                self.lsp.diagnostics(doc).iter().map(move |d| Target {
                    path: file.clone(),
                    point: d.start,
                    label: d.message.clone(),
                })
            })
            .collect();
        self.targets("Problems", targets);
    }
    pub(super) fn changes(&mut self) {
        let targets = self
            .git
            .changes()
            .iter()
            .map(|file| Target {
                path: file.clone(),
                point: Point::default(),
                label: format!(
                    "{}  {}",
                    self.git.status(file).unwrap_or(' '),
                    file.strip_prefix(&self.tree.root).unwrap_or(file).display()
                ),
            })
            .collect();
        self.targets("Git changes", targets);
    }
    fn response(&mut self, kind: Request, value: Value) -> io::Result<()> {
        match kind {
            Request::Auto | Request::Completion => {
                let items = Suggestion::list(self.doc(), &value);
                if !items.is_empty() {
                    let explicit = kind == Request::Completion
                        || matches!(self.popup, Some(Popup::Complete { explicit: true, .. }));
                    self.popup = Some(Popup::Complete {
                        items,
                        selected: 0,
                        explicit,
                    });
                } else if kind == Request::Completion && self.popup.is_none() {
                    self.message = "No completions".into();
                }
            }
            Request::Hover => {
                let text = lsp::hover(&value["contents"]);
                if text.is_empty() {
                    self.message = "No documentation at cursor".into();
                } else {
                    self.popup = Some(Popup::Hover { text, scroll: 0 });
                }
            }
            Request::Definition | Request::References => {
                let locations = value
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_else(|| std::slice::from_ref(&value));
                let targets: Vec<_> = locations.iter().filter_map(Target::location).collect();
                if kind == Request::Definition && targets.len() == 1 {
                    self.remember();
                    self.jump(&targets[0].path, targets[0].point)?;
                } else {
                    self.targets(
                        if kind == Request::Definition {
                            "Definitions"
                        } else {
                            "References"
                        },
                        targets,
                    );
                }
            }
            Request::Symbols => {
                let mut targets = Vec::new();
                Target::symbols(&value, self.doc().path.as_deref().unwrap(), &mut targets);
                self.targets("Document symbols", targets);
            }
            Request::Rename => self.renamed(&value)?,
            Request::Format => {
                let edits = lsp::edits(self.doc(), &value)?;
                if edits.is_empty() {
                    self.message = "No formatting changes".into();
                } else {
                    self.edit().apply_edits(edits)?;
                    self.message = "Formatted document".into();
                }
            }
        }
        Ok(())
    }
}
