use crate::document::Document;
use std::{
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};

fn install_dir() -> Option<PathBuf> {
    std::env::home_dir().map(|dir| dir.join(".local/share/ex/wisp"))
}

/// Wisp runs on MLX, which needs Apple silicon.
pub const SUPPORTED: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));

pub fn installed() -> bool {
    SUPPORTED
        && install_dir().is_some_and(|dir| {
            dir.join("model/model.safetensors").is_file() && dir.join("venv/bin/python").is_file()
        })
}

type Job = (u64, String, String);
struct Worker {
    child: Child,
    tx: Sender<Option<Job>>,
    rx: Receiver<(u64, String)>,
}

impl Worker {
    fn start() -> io::Result<Self> {
        if !SUPPORTED {
            return Err(io::Error::other("Wisp needs a Mac with Apple silicon"));
        }
        let dir = install_dir().ok_or_else(|| io::Error::other("Missing home directory"))?;
        let mut child = Command::new(dir.join("venv/bin/python"))
            .current_dir(dir)
            .args(["-I", "-u", "-c", include_str!("wisp.py")])
            .env("HF_HUB_OFFLINE", "1")
            .env("TOKENIZERS_PARALLELISM", "false")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx, jobs) = mpsc::channel::<Option<Job>>();
        let (answers, rx) = mpsc::channel();
        // Never block the editor on a full pipe, including during cold model load.
        thread::spawn(move || {
            for job in jobs {
                let mut line = serde_json::to_vec(&job).unwrap();
                line.push(b'\n');
                if input.write_all(&line).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(answer) = serde_json::from_str(&line)
                    && answers.send(answer).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self { child, tx, rx })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
pub struct Inline {
    worker: Option<Worker>,
    due: Option<Instant>,
    serial: u64,
    pending: bool,
    manual: bool,
    pub text: String,
}

impl Inline {
    pub fn waiting(&self) -> bool {
        self.due.is_some() || self.pending
    }
    pub fn generating(&self) -> bool {
        self.pending
    }
    pub fn cancel(&mut self) {
        self.due = None;
        self.text.clear();
        if self.pending
            && let Some(worker) = &self.worker
        {
            let _ = worker.tx.send(None);
        }
        self.pending = false;
    }
    pub fn schedule(&mut self, manual: bool) {
        self.manual = manual;
        self.due = Some(
            Instant::now()
                + if manual {
                    Duration::ZERO
                } else {
                    Duration::from_millis(120)
                },
        );
    }
    pub fn tick(&mut self, doc: &Document) -> io::Result<bool> {
        if self.due.is_some_and(|t| t <= Instant::now()) {
            self.due = None;
            if doc.in_snippet() || !doc.selection().is_empty() || (!self.manual && doc.pos() == 0) {
                return Ok(false);
            }
            let pos = doc.pos();
            let suffix = doc
                .text()
                .slice(pos..(pos + 768).min(doc.len()))
                .to_string();
            if !self.manual
                && suffix
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                return Ok(false);
            }
            let prefix = doc.text().slice(pos.saturating_sub(2048)..pos).to_string();
            if prefix.trim().is_empty() && suffix.trim().is_empty() {
                return Ok(false);
            }
            if self.worker.is_none() {
                self.worker = Some(Worker::start()?);
            }
            self.serial += 1;
            let job = (self.serial, prefix, suffix);
            self.worker
                .as_ref()
                .unwrap()
                .tx
                .send(Some(job))
                .map_err(|_| io::Error::other("Wisp stopped"))?;
            self.pending = true;
            return Ok(true);
        }
        if !self.pending {
            return Ok(false);
        }
        let worker = self.worker.as_ref().unwrap();
        loop {
            match worker.rx.try_recv() {
                Ok((id, _)) if id != self.serial => continue,
                Ok((_, answer)) => {
                    self.pending = false;
                    self.text = clean(doc, &answer);
                    return Ok(true);
                }
                Err(TryRecvError::Empty) => return Ok(false),
                Err(TryRecvError::Disconnected) => {
                    return Err(io::Error::other("Wisp stopped; check the MLX installation"));
                }
            }
        }
    }
}

fn clean(doc: &Document, answer: &str) -> String {
    let answer = answer.replace("\r\n", "\n");
    let mut text = answer.split("\n\n").next().unwrap().trim_end();
    if text.contains("<|")
        || text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return String::new();
    }
    // Wisp can repeat a leading tab after the editor's existing space indent
    // on every line of the predicted block. Keep deeper nesting intact.
    let normalized;
    let indent = doc.pos() - doc.start(doc.row());
    if text.starts_with('\t')
        && text.contains('\n')
        && (1..=128).contains(&indent)
        && doc
            .text()
            .slice(doc.pos() - indent..doc.pos())
            .chars()
            .all(|c| c == ' ')
    {
        let prefix = format!("\n{}", " ".repeat(indent));
        normalized = text.replace(&format!("{prefix}\t"), &prefix);
        text = &normalized;
    }
    if indent > 0 && doc.text().char(doc.pos() - 1).is_whitespace() {
        text = text.trim_start_matches([' ', '\t']);
    }
    // Do not insert closing delimiters or following lines that already exist.
    let suffix = doc
        .text()
        .slice(doc.pos()..(doc.pos() + text.chars().count()).min(doc.len()))
        .to_string()
        .replace("\r\n", "\n");
    for (i, _) in text.char_indices() {
        if suffix.starts_with(&text[i..]) {
            text = text[..i].trim_end();
            break;
        }
    }
    text.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_completion_preserves_closers_and_windows_newlines() {
        let mut doc = Document::default();
        doc.crlf = true;
        doc.insert("if (ready) {\r\n    \r\n}");
        doc.goto(doc.len() - 3, false);
        let text = clean(&doc, "\tstart();\n    \tstop();\n}\n");
        assert_eq!(text, "start();\n    stop();");
        doc.paste(&text);
        assert_eq!(
            doc.text(),
            "if (ready) {\r\n    start();\r\n    stop();\r\n}"
        );
        doc.history(false);
        assert_eq!(doc.text(), "if (ready) {\r\n    \r\n}");
    }

    #[test]
    fn only_insert_missing_text_before_the_cursor_suffix() {
        let mut doc = Document::default();
        doc.insert("print()");
        doc.goto(6, false);
        assert_eq!(clean(&doc, "name)"), "name");
        assert_eq!(clean(&doc, ")"), "");
        assert_eq!(clean(&doc, "name\n\nprint(2)"), "name");
        assert_eq!(clean(&doc, "\x1b[31m"), "");
    }
}
