mod app;
mod changes;
mod document;
mod explorer;
mod git;
mod inline;
mod input;
mod lsp;
mod platform;
mod search;
mod session;
mod syntax;
#[cfg(test)]
mod tests;
mod ui;

use app::App;
use crossterm::{
    cursor::{SetCursorStyle, Show},
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{self, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    env,
    io::{self, IsTerminal},
    panic,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

static ACTIVE: AtomicBool = AtomicBool::new(false);

struct Session;
impl Session {
    fn start() -> io::Result<Self> {
        terminal::enable_raw_mode()?;
        // From here on a failure must undo whatever was already changed.
        ACTIVE.store(true, Ordering::Release);
        let session = Self;
        execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
        // crossterm rejects the first on Windows and never reports the second there.
        if cfg!(not(windows)) {
            execute!(
                io::stdout(),
                EnableBracketedPaste,
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )?;
        }
        execute!(io::stdout(), SetCursorStyle::SteadyBar)?;
        Ok(session)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        restore();
    }
}

// Every step runs even if another fails.
fn restore() {
    if !ACTIVE.swap(false, Ordering::AcqRel) {
        return;
    }
    if cfg!(not(windows)) {
        let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
        let _ = execute!(io::stdout(), DisableBracketedPaste);
    }
    let _ = execute!(io::stdout(), DisableMouseCapture);
    let _ = execute!(io::stdout(), SetCursorStyle::DefaultUserShape);
    let _ = execute!(io::stdout(), Show);
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
}

// Leave the alternate screen first, or the message disappears with it. A panic
// in a worker thread does not end the editor.
fn show_panics() {
    let main = thread::current().id();
    let hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if thread::current().id() == main {
            restore();
        }
        hook(info);
    }));
}

fn run() -> io::Result<()> {
    let mut paths = Vec::new();
    let mut root = None;
    let mut flags = true;
    let mut tabs = true;
    for arg in env::args_os().skip(1) {
        if flags && arg == "--" {
            flags = false;
            continue;
        }
        if flags && (arg == "--help" || arg == "-h") {
            println!(
                "ex [--no-session] [directory] [files…]\n\n--no-session   do not restore or save open tabs\n\nF1 commands   Ctrl+P files   Ctrl+J search project   Ctrl+S save   Ctrl+Q quit\nF4 hover   F6 symbols   F8 problems   F12 definition   Ctrl+Space complete"
            );
            return Ok(());
        }
        if flags && arg == "--version" {
            println!("ex {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        if flags && arg == "--no-session" {
            tabs = false;
            continue;
        }
        let path = PathBuf::from(arg);
        if path.is_dir() {
            if root.is_some() {
                return Err(io::Error::other(
                    "Only one workspace directory is supported",
                ));
            }
            root = Some(platform::canonicalize(&path)?);
        } else {
            paths.push(path);
        }
    }
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("Interactive terminal required"));
    }
    let directory = root.is_some();
    let cwd = env::current_dir()?;
    let root = root
        .or_else(|| {
            paths
                .first()
                .and_then(|p| std::path::absolute(p).ok())
                .filter(|p| !p.starts_with(&cwd))
                .and_then(|p| platform::canonicalize(p.parent()?).ok())
        })
        .unwrap_or_else(|| platform::canonicalize(&cwd).unwrap_or(cwd));
    let explicit = !paths.is_empty();
    let mut app = App::new(root, paths, directory)?;
    app.attach(session::state_dir(), explicit, tabs);
    show_panics();
    let _session = Session::start()?;
    let mut input = input::Reader::default();
    let mut term = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut redraw = true;
    while !app.done {
        if app.tick() || redraw {
            term.draw(|frame| ui::draw(frame, &mut app))?;
        }
        redraw = false;
        while !input.poll(app.idle())? {
            if app.tick() {
                term.draw(|frame| ui::draw(frame, &mut app))?;
            }
        }
        // Drain bursts without an artificial frame delay on individual keystrokes.
        for _ in 0..128 {
            let result = match input.read()? {
                Event::Key(k) if k.kind != KeyEventKind::Release => app.key(k),
                Event::Mouse(m) if m.kind != event::MouseEventKind::Moved => app.mouse(m),
                Event::Paste(s) => {
                    app.paste(&s);
                    Ok(())
                }
                Event::Resize(..) => {
                    app.follow = true;
                    redraw = true;
                    break;
                }
                _ => {
                    if !input.poll(Duration::ZERO)? {
                        break;
                    }
                    continue;
                }
            };
            redraw = true;
            if let Err(e) = result {
                app.message = e.to_string();
                app.error = true;
            }
            if app.done || !input.poll(Duration::ZERO)? {
                break;
            }
        }
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("ex: {e}");
        std::process::exit(1);
    }
}
