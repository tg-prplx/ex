use super::uri;
use crate::platform;
use ropey::Rope;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

pub struct Client {
    child: Child,
    tx: Sender<(Value, Option<Rope>)>,
    pub rx: Receiver<Value>,
}

fn receive(input: &mut impl BufRead) -> io::Result<Value> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("Content-Length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let n = length
        .filter(|&n| n <= 64 * 1024 * 1024)
        .ok_or_else(|| io::Error::other("Invalid LSP length"))?;
    let mut data = vec![0; n];
    input.read_exact(&mut data)?;
    serde_json::from_slice(&data).map_err(io::Error::other)
}

fn command(name: &str) -> io::Result<Command> {
    let local = std::env::home_dir().map(|p| p.join(".local/share/ex/servers/node_modules/.bin"));
    platform::command(name, local.as_deref())
}

impl Client {
    pub fn spawn(name: &str, args: &[&str], root: &Path) -> io::Result<Self> {
        let mut child = command(name)?
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut output = child.stdin.take().unwrap();
        let mut input = BufReader::new(child.stdout.take().unwrap());
        let (tx, queue) = mpsc::channel::<(Value, Option<Rope>)>();
        let (events, rx) = mpsc::sync_channel(64);
        thread::spawn(move || {
            while let Ok(message) = receive(&mut input) {
                if events.send(message).is_err() {
                    break;
                }
            }
        });
        // Serialize rope snapshots off the input thread. The queue also preserves
        // ordering between didChange, requests issued against it, and didSave.
        thread::spawn(move || {
            for (mut message, snapshot) in queue {
                if let Some(text) = snapshot {
                    let params = &mut message["params"];
                    if params.get("contentChanges").is_some() {
                        params["contentChanges"][0]["text"] = Value::String(text.to_string());
                    } else {
                        params["textDocument"]["text"] = Value::String(text.to_string());
                    }
                }
                let Ok(bytes) = serde_json::to_vec(&message) else {
                    break;
                };
                if write!(output, "Content-Length: {}\r\n\r\n", bytes.len())
                    .and_then(|_| output.write_all(&bytes))
                    .is_err()
                {
                    break;
                }
            }
        });
        let client = Self { child, tx, rx };
        let root_uri = uri(root);
        let folder = root.file_name().unwrap_or_default().to_string_lossy();
        client.send(json!({"id":0,"method":"initialize","params":{
            "processId":std::process::id(), "clientInfo":{"name":"ex","version":env!("CARGO_PKG_VERSION")},
            "rootUri":root_uri,"rootPath":root.to_string_lossy(),
            "workspaceFolders":[{"uri":root_uri,"name":folder}],
            "capabilities":{
                "general":{"positionEncodings":["utf-16"]},
                "workspace":{"workspaceFolders":true},
                "textDocument":{
                    "synchronization":{"didSave":true},
                    "hover":{"contentFormat":["plaintext","markdown"]},
                    "completion":{"completionItem":{"snippetSupport":true,"insertReplaceSupport":true,"preselectSupport":true,"documentationFormat":["plaintext"]}},
                    "documentSymbol":{"hierarchicalDocumentSymbolSupport":true},
                    "publishDiagnostics":{"versionSupport":true}
                }
            }
        }}),None);
        Ok(client)
    }
    pub fn send(&self, mut value: Value, text: Option<Rope>) {
        value["jsonrpc"] = json!("2.0");
        let _ = self.tx.send((value, text));
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        // Killing a .cmd shim leaves its node process running, so ask that to
        // exit. Its input also closes, because this drops the queue.
        if cfg!(windows) {
            self.send(json!({"id":u64::MAX,"method":"shutdown"}), None);
            self.send(json!({"method":"exit"}), None);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framed_utf8_messages_do_not_consume_the_next_response() {
        let body = r#"{"result":"中文"}"#;
        let pair = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}Content-Length: 2\r\n\r\n[]",
            body.len()
        );
        let mut input = pair.as_bytes();
        assert_eq!(receive(&mut input).unwrap()["result"], "中文");
        assert_eq!(receive(&mut input).unwrap(), json!([]));
    }
}
