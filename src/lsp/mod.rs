mod completion;
mod data;
mod transport;
use crate::{document::Document, syntax};
pub use completion::Suggestion;
pub use data::{Diagnostic, Point, Target, edits, hover, workspace_edit};
use data::{path, uri};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};
use transport::Client;

type ServerSpec = (&'static str, &'static str, &'static [&'static str]);
fn server(doc: &Document) -> Option<ServerSpec> {
    let file = doc.path.as_deref()?;
    let ext = file
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    Some(match syntax::language(Some(file)) {
        "Rust" => ("rust-analyzer", "rust", &[]),
        "C" => ("clangd", "c", &[]),
        "C++" => ("clangd", "cpp", &[]),
        "Swift" => ("sourcekit-lsp", "swift", &[]),
        "Go" => ("gopls", "go", &[]),
        "Python" => ("pyright-langserver", "python", &["--stdio"]),
        "JavaScript" => (
            "typescript-language-server",
            if ext == "jsx" {
                "javascriptreact"
            } else {
                "javascript"
            },
            &["--stdio"],
        ),
        "TypeScript" => (
            "typescript-language-server",
            if ext == "tsx" {
                "typescriptreact"
            } else {
                "typescript"
            },
            &["--stdio"],
        ),
        "Shell" => ("bash-language-server", "shellscript", &["start"]),
        "HTML" => ("vscode-html-language-server", "html", &["--stdio"]),
        "CSS" => (
            "vscode-css-language-server",
            if ext == "scss" { "scss" } else { "css" },
            &["--stdio"],
        ),
        "JSON" => (
            "vscode-json-language-server",
            if ext == "jsonc" { "jsonc" } else { "json" },
            &["--stdio"],
        ),
        "Lua" => ("lua-language-server", "lua", &[]),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Request {
    Completion,
    Auto,
    Hover,
    Definition,
    References,
    Symbols,
    Format,
    Rename,
}
impl Request {
    fn method(self) -> &'static str {
        match self {
            Self::Completion | Self::Auto => "completion",
            Self::Hover => "hover",
            Self::Definition => "definition",
            Self::References => "references",
            Self::Symbols => "documentSymbol",
            Self::Format => "formatting",
            Self::Rename => "rename",
        }
    }
}
struct Pending {
    server: &'static str,
    id: u64,
    kind: Request,
    file: PathBuf,
    revision: u64,
    pos: usize,
    sent: Instant,
}
struct Open {
    revision: u64,
    version: u64,
    end: Point,
}
struct Server {
    client: Option<Client>,
    ready: bool,
    incremental: bool,
    error: Option<String>,
    opened: HashMap<PathBuf, Open>,
}
impl Server {
    fn new(name: &str, args: &[&str], root: &Path) -> Self {
        let result = Client::spawn(name, args, root);
        let error = result.as_ref().err().map(|e| format!("{name}: {e}"));
        Self {
            client: result.ok(),
            ready: false,
            error,
            incremental: false,
            opened: HashMap::new(),
        }
    }
    fn sync(&mut self, doc: &Document, lang: &str) {
        let (Some(client), Some(file)) = (&self.client, &doc.path) else {
            return;
        };
        if !self.ready {
            return;
        }
        let previous = self.opened.get(file);
        if previous.is_some_and(|s| s.revision == doc.revision()) {
            return;
        }
        let version = previous.map_or(1, |p| p.version + 1);
        let mut info = json!({"uri":uri(file),"version":version});
        let message = if let Some(prev) = previous {
            let mut change = json!({});
            if self.incremental {
                change["range"] = json!({"start":{"line":0,"character":0},"end":prev.end.json()});
            }
            json!({"method":"textDocument/didChange","params":{"textDocument":info,"contentChanges":[change]}})
        } else {
            info["languageId"] = json!(lang);
            json!({"method":"textDocument/didOpen","params":{"textDocument":info}})
        };
        client.send(message, Some(doc.text().clone()));
        self.opened.insert(
            file.clone(),
            Open {
                revision: doc.revision(),
                version,
                end: Point::from(doc, doc.len()),
            },
        );
    }
}

#[derive(Default)]
pub struct Lsp {
    servers: HashMap<&'static str, Server>,
    diagnostics: HashMap<PathBuf, Vec<Diagnostic>>,
    pending: Option<Pending>,
    serial: u64,
    changed: Option<Instant>,
}
impl Lsp {
    pub fn status(&self, doc: &Document) -> String {
        let Some((name, ..)) = server(doc) else {
            return String::new();
        };
        let short = name
            .trim_end_matches("-language-server")
            .trim_end_matches("-langserver")
            .trim_start_matches("vscode-");
        let state = match self.servers.get(name) {
            Some(s) if s.error.is_some() => "×",
            Some(s) if s.ready => "●",
            _ => "◌",
        };
        format!("{state} {short}")
    }
    pub fn diagnostics(&self, doc: &Document) -> &[Diagnostic] {
        doc.path
            .as_ref()
            .and_then(|p| self.diagnostics.get(p))
            .map_or(&[], Vec::as_slice)
    }
    pub fn cancel(&mut self) {
        if let Some(p) = self.pending.take()
            && let Some(client) = &self.servers[p.server].client
        {
            client.send(
                json!({"method":"$/cancelRequest","params":{"id":p.id}}),
                None,
            );
        }
    }
    pub fn active(&self) -> bool {
        self.servers.values().any(|s| s.client.is_some())
    }
    pub fn ensure(&mut self, doc: &Document, root: &Path) {
        let Some((name, lang, args)) = server(doc) else {
            return;
        };
        let srv = self
            .servers
            .entry(name)
            .or_insert_with(|| Server::new(name, args, root));
        if !srv.ready {
            return;
        }
        let file = doc.path.as_ref().unwrap();
        if let Some(old) = srv.opened.get(file) {
            if old.revision == doc.revision() {
                self.changed = None;
                return;
            }
            self.diagnostics.remove(file);
            if self.changed.get_or_insert_with(Instant::now).elapsed() < Duration::from_millis(100)
            {
                return;
            }
        }
        srv.sync(doc, lang);
        self.changed = None;
    }
    pub fn flush(&mut self, doc: &Document, save: bool) {
        if let Some((name, lang, _)) = server(doc)
            && let Some(srv) = self.servers.get_mut(name)
            && srv.ready
        {
            srv.sync(doc, lang);
            if save && let Some(c) = &srv.client {
                c.send(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri(doc.path.as_ref().unwrap())}}}),None);
            }
        }
        self.changed = None;
    }
    pub fn close(&mut self, file: &Path) {
        self.diagnostics.remove(file);
        self.cancel();
        for srv in self.servers.values_mut() {
            if srv.opened.remove(file).is_some()
                && let Some(client) = &srv.client
            {
                client.send(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri(file)}}}),None);
            }
        }
    }
    pub fn request(&mut self, doc: &Document, kind: Request) -> io::Result<()> {
        self.ask(doc, kind, None)
    }
    pub fn rename(&mut self, doc: &Document, name: &str) -> io::Result<()> {
        self.ask(doc, Request::Rename, Some(name))
    }
    fn ask(&mut self, doc: &Document, kind: Request, new_name: Option<&str>) -> io::Result<()> {
        let (name, lang, _) =
            server(doc).ok_or_else(|| io::Error::other("No language server for this file"))?;
        let srv = self
            .servers
            .get_mut(name)
            .ok_or_else(|| io::Error::other("Starting language server"))?;
        if let Some(e) = &srv.error {
            return Err(io::Error::other(e.clone()));
        }
        if !srv.ready {
            return Err(io::Error::other(format!("{name} is initializing")));
        }
        srv.sync(doc, lang);
        let file = doc.path.as_ref().unwrap();
        let mut params = json!({"textDocument":{"uri":uri(file)}});
        if !matches!(kind, Request::Symbols | Request::Format) {
            params["position"] = Point::from(doc, doc.pos()).json();
        }
        if let Some(new_name) = new_name {
            params["newName"] = json!(new_name);
        }
        if kind == Request::References {
            params["context"] = json!({"includeDeclaration":true});
        }
        if kind == Request::Format {
            params["options"] = json!({"tabSize":doc.unit.width,"insertSpaces":!doc.unit.tabs});
        }
        self.serial += 1;
        srv.client.as_ref().unwrap().send(json!({"id":self.serial,"method":format!("textDocument/{}",kind.method()),"params":params}),None);
        self.pending = Some(Pending {
            server: name,
            id: self.serial,
            kind,
            file: file.clone(),
            revision: doc.revision(),
            pos: doc.pos(),
            sent: Instant::now(),
        });
        Ok(())
    }
    pub fn poll(
        &mut self,
        doc: &Document,
        root: &Path,
    ) -> (bool, Option<(Request, io::Result<Value>)>) {
        let mut dirty = false;
        let mut response = None;
        for (name, srv) in &mut self.servers {
            for _ in 0..64 {
                let Some(client) = &srv.client else {
                    break;
                };
                let mut msg = match client.rx.try_recv() {
                    Ok(msg) => msg,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        srv.error.get_or_insert_with(|| format!("{name} stopped"));
                        srv.ready = false;
                        srv.client = None;
                        dirty = true;
                        break;
                    }
                };
                if let Some(method) = msg["method"].as_str() {
                    let params = &msg["params"];
                    if let Some(id) = msg.get("id") {
                        let result = match method {
                            "workspace/configuration" => {
                                json!(vec![
                                    Value::Null;
                                    params["items"].as_array().map_or(0, Vec::len)
                                ])
                            }
                            "workspace/workspaceFolders" => {
                                json!([{"uri":uri(root),"name":root.file_name().unwrap_or_default().to_string_lossy()}])
                            }
                            "workspace/applyEdit" => json!({"applied":false}),
                            _ => Value::Null,
                        };
                        client.send(json!({"id":id,"result":result}), None);
                    } else if method == "textDocument/publishDiagnostics"
                        && let Some(file) = path(&params["uri"])
                        && let Some(open) = srv.opened.get(&file)
                    {
                        if params["version"]
                            .as_u64()
                            .is_some_and(|v| v != open.version)
                            || (doc.path.as_ref() == Some(&file) && open.revision != doc.revision())
                        {
                            continue;
                        }
                        let mut issues: Vec<_> = params["diagnostics"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Diagnostic::parse)
                            .collect();
                        issues.sort_by_key(|d| (d.start.row, d.severity, d.start.utf16));
                        self.diagnostics.insert(file, issues);
                        dirty = true;
                    }
                } else if msg["id"] == 0 {
                    if let Some(err) = msg["error"]["message"].as_str() {
                        srv.error = Some(err.into());
                    } else {
                        let sync = &msg["result"]["capabilities"]["textDocumentSync"];
                        srv.incremental = sync == 2 || sync["change"] == 2;
                        client.send(json!({"method":"initialized","params":{}}), None);
                        srv.ready = true;
                    }
                    dirty = true;
                } else if self.pending.as_ref().is_some_and(|p| msg["id"] == p.id) {
                    let p = self.pending.take().unwrap();
                    if doc.path.as_ref() == Some(&p.file)
                        && doc.pos() == p.pos
                        && doc.revision() == p.revision
                    {
                        let result = if let Some(err) = msg["error"]["message"].as_str() {
                            Err(io::Error::other(err.to_owned()))
                        } else {
                            Ok(msg["result"].take())
                        };
                        response = Some((p.kind, result));
                        dirty = true;
                    }
                }
            }
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.sent.elapsed() > Duration::from_secs(12))
        {
            response = Some((
                self.pending.take().unwrap().kind,
                Err(io::Error::other("Language server timed out")),
            ));
            dirty = true;
        }
        (dirty, response)
    }
}
