mod app;
mod document;
mod explorer;
mod git;
mod inline;
mod lsp;
mod search;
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
    path::PathBuf,
    time::Duration,
};

struct Session;
impl Drop for Session {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            PopKeyboardEnhancementFlags,
            DisableBracketedPaste,
            DisableMouseCapture,
            SetCursorStyle::DefaultUserShape,
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

fn run() -> io::Result<()> {
    let mut paths = Vec::new();
    let mut root = None;
    let mut flags = true;
    for arg in env::args_os().skip(1) {
        if flags && arg == "--" {
            flags = false;
            continue;
        }
        if flags && (arg == "--help" || arg == "-h") {
            println!(
                "ex [directory] [files…]\n\nF1 commands   Ctrl+P files   Ctrl+J search project   Ctrl+S save   Ctrl+Q quit\nF4 hover   F6 symbols   F8 problems   F12 definition   Ctrl+Space complete"
            );
            return Ok(());
        }
        if flags && arg == "--version" {
            println!("ex {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        let path = PathBuf::from(arg);
        if path.is_dir() {
            if root.is_some() {
                return Err(io::Error::other(
                    "Only one workspace directory is supported",
                ));
            }
            root = Some(path.canonicalize()?);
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
                .and_then(|p| p.parent()?.canonicalize().ok())
        })
        .unwrap_or(cwd);
    let mut app = App::new(root, paths, directory)?;
    terminal::enable_raw_mode()?;
    let _session = Session;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES),
        SetCursorStyle::SteadyBar
    )?;
    let mut term = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut redraw = true;
    while !app.done {
        if app.tick() || redraw {
            term.draw(|frame| ui::draw(frame, &mut app))?;
        }
        redraw = false;
        while app.waiting()
            && !event::poll(Duration::from_millis(if app.view.syntax.busy() {
                8
            } else {
                32
            }))?
        {
            if app.tick() {
                term.draw(|frame| ui::draw(frame, &mut app))?;
            }
        }
        // Drain bursts without an artificial frame delay on individual keystrokes.
        for _ in 0..128 {
            let result = match event::read()? {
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
                    if !event::poll(Duration::ZERO)? {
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
            if app.done || !event::poll(Duration::ZERO)? {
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
