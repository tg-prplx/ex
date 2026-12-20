use super::*;
use crate::lsp::{self, Point, Suggestion, Target};
use serde_json::Value;
use std::time::{Duration, Instant};

pub enum Popup {
    Complete {
        items: Vec<Suggestion>,
        selected: usize,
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
            || self.completion_due.is_some()
            || self.searcher.as_ref().is_some_and(Search::busy)
    }
    pub fn tick(&mut self) -> bool {
        let mut redraw = self.git.poll();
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
        let (changed, response) = self.lsp.poll(doc, &self.tree.root);
        redraw |= changed;
        self.lsp.ensure(doc, &self.tree.root);
        if let Some((kind, result)) = response
            && self.dialog.is_none()
            && !self.focus
        {
            self.message.clear();
            if let Err(e) = result.and_then(|data| self.response(kind, data))
                && kind != Request::Auto
            {
                self.message = e.to_string();
                self.error = true;
            }
        }
        if self
            .completion_due
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(220))
        {
            self.completion_due = None;
            if self.dialog.is_none() && !self.focus && self.popup.is_none() {
                let _ = self.lsp.request(&self.docs[self.active], Request::Auto);
            }
        }
        redraw
    }
    pub(super) fn schedule_completion(&mut self, c: char) {
        if c == '.'
            || c == ':'
            || c == '_'
            || c.is_alphanumeric()
                && self.doc().pos() >= 2
                && self
                    .doc()
                    .text()
                    .char(self.doc().pos() - 2)
                    .is_alphanumeric()
        {
            self.completion_due = Some(Instant::now());
        }
    }
    pub(super) fn ask_server(&mut self, kind: Request) -> io::Result<()> {
        let doc = &self.docs[self.active];
        self.lsp.ensure(doc, &self.tree.root);
        self.lsp.request(doc, kind)?;
        self.message = "Language server…".into();
        Ok(())
    }
    pub(super) fn clear_assist(&mut self) {
        self.completion_due = None;
        self.lsp.cancel();
        self.popup = None;
    }
    pub(super) fn popup_key(&mut self, code: K) -> io::Result<bool> {
        self.completion_due = None;
        self.lsp.cancel();
        let Some(mut popup) = self.popup.take() else {
            return Ok(false);
        };
        if code == K::Esc {
            return Ok(true);
        }
        match &mut popup {
            Popup::Complete { items, selected } => match code {
                K::Down | K::Up => {
                    *selected =
                        (*selected + if code == K::Up { items.len() - 1 } else { 1 }) % items.len()
                }
                K::Tab | K::Enter => {
                    self.edit()
                        .apply_edits(items.swap_remove(*selected).edits)?;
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
                    self.popup = Some(Popup::Complete { items, selected: 0 });
                } else if kind == Request::Completion {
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
