//! Differences between operating systems: paths, child processes, clipboard.
use std::{
    env, io,
    path::{Path, PathBuf},
    process::Command,
};

/// `fs::canonicalize` without the `\\?\` prefix that Windows adds. Every path
/// the editor compares must come from here.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    dunce::canonicalize(path).map(normalize)
}

/// One spelling for Windows paths, which also arrive from LSP servers.
pub fn normalize(path: PathBuf) -> PathBuf {
    if cfg!(windows)
        && let Some(plain) = path.to_str().and_then(windows_form)
    {
        return plain.into();
    }
    path
}

fn windows_form(path: &str) -> Option<String> {
    // dunce only simplifies drive paths; mapped network drives resolve to UNC.
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        let literal = rest.split('\\').any(|name| name.ends_with(['.', ' ']));
        return (!literal && path.encode_utf16().count() < 260).then(|| format!(r"\\{rest}"));
    }
    match path.as_bytes() {
        [drive @ b'a'..=b'z', b':', ..] => Some(format!(
            "{}{}",
            drive.to_ascii_uppercase() as char,
            &path[1..]
        )),
        _ => None,
    }
}

/// The editor's own settings directory.
pub fn config_dir() -> Option<PathBuf> {
    let var = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    var("XDG_CONFIG_HOME")
        .or_else(|| var("APPDATA").filter(|_| cfg!(windows)))
        .or_else(|| env::home_dir().map(|p| p.join(".config")))
        .map(|p| p.join("ex"))
}

/// A background program from `local` or PATH. On Windows npm installs `.cmd`
/// shims, which `Command` does not find by name.
#[cfg(not(windows))]
pub fn command(name: &str, local: Option<&Path>) -> io::Result<Command> {
    let program = local.map(|dir| dir.join(name)).filter(|p| p.is_file());
    Ok(Command::new(program.unwrap_or_else(|| name.into())))
}
#[cfg(windows)]
pub fn command(name: &str, local: Option<&Path>) -> io::Result<Command> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let path = env::var_os("PATH").unwrap_or_default();
    let dirs = local
        .map(Path::to_owned)
        .into_iter()
        .chain(env::split_paths(&path));
    let extensions = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    let program = find(dirs, name, &extensions).ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, format!("{name} not found in PATH"))
    })?;
    let mut command = Command::new(program);
    // Sharing our console would let cmd.exe reset its mode and break drawing.
    command.creation_flags(CREATE_NO_WINDOW);
    // Shims start `node` by name; cmd.exe must not take it from the workspace.
    command.env("NoDefaultCurrentDirectoryInExePath", "1");
    Ok(command)
}

/// Relative PATH entries would point into the workspace, so they are skipped.
#[cfg(any(windows, test))]
fn find(dirs: impl Iterator<Item = PathBuf>, name: &str, extensions: &str) -> Option<PathBuf> {
    let extensions: Vec<_> = extensions
        .split(';')
        .map(|ext| ext.trim().to_ascii_lowercase())
        .filter(|ext| matches!(ext.as_str(), ".com" | ".exe" | ".bat" | ".cmd"))
        .collect();
    dirs.filter(|dir| dir.is_absolute()).find_map(|dir| {
        extensions
            .iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|file| file.is_file())
    })
}

#[cfg(target_os = "macos")]
#[derive(Default)]
pub struct Clipboard {}
#[cfg(target_os = "macos")]
impl Clipboard {
    pub fn set(&mut self, text: &str) -> io::Result<()> {
        use std::{io::Write, process::Stdio};
        let mut child = Command::new("pbcopy").stdin(Stdio::piped()).spawn()?;
        let result = child.stdin.take().unwrap().write_all(text.as_bytes());
        let status = child.wait()?;
        result?;
        if !status.success() {
            return Err(io::Error::other("Copy failed"));
        }
        Ok(())
    }
    pub fn get(&mut self) -> io::Result<String> {
        let out = Command::new("pbpaste").output()?;
        if !out.status.success() {
            return Err(io::Error::other("Paste failed"));
        }
        String::from_utf8(out.stdout).map_err(io::Error::other)
    }
}

/// X11 and Wayland ask the owner for the contents, so keep this value alive for
/// the whole session.
#[cfg(not(target_os = "macos"))]
#[derive(Default)]
pub struct Clipboard {
    system: Option<arboard::Clipboard>,
    /// Used when there is no system clipboard, as over SSH.
    local: Option<String>,
}
#[cfg(not(target_os = "macos"))]
impl Clipboard {
    fn system(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.system.is_none() {
            self.system = arboard::Clipboard::new().ok();
        }
        self.system.as_mut()
    }
    pub fn set(&mut self, text: &str) -> io::Result<()> {
        if let Some(system) = self.system() {
            let result = if cfg!(windows) {
                system.set_text(crlf(text))
            } else {
                system.set_text(text)
            };
            return result.map_err(io::Error::other);
        }
        self.local = Some(text.to_owned());
        // The terminal may still be able to reach the user's clipboard.
        if text.len() <= 74_000 {
            use io::Write;
            let mut out = io::stdout();
            out.write_all(osc52(text).as_bytes())?;
            out.flush()?;
        }
        Ok(())
    }
    pub fn get(&mut self) -> io::Result<String> {
        if let Some(system) = self.system() {
            return system.get_text().map_err(|e| match e {
                arboard::Error::ContentNotAvailable => io::Error::other("No text in the clipboard"),
                e => io::Error::other(e),
            });
        }
        self.local
            .clone()
            .ok_or_else(|| io::Error::other("System clipboard is unavailable"))
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

#[cfg(any(not(target_os = "macos"), test))]
fn osc52(text: &str) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::from("\x1b]52;c;");
    for chunk in text.as_bytes().chunks(3) {
        let byte = |i| chunk.get(i).copied().unwrap_or(0) as usize;
        let n = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                DIGITS[n >> (18 - 6 * i) & 63] as char
            } else {
                '='
            });
        }
    }
    out.push('\x07');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn windows_paths_have_one_spelling() {
        assert_eq!(windows_form(r"c:\Users\я").as_deref(), Some(r"C:\Users\я"));
        assert_eq!(windows_form(r"C:\Users"), None);
        assert_eq!(
            windows_form(r"\\?\UNC\server\share\a.rs").as_deref(),
            Some(r"\\server\share\a.rs")
        );
        // These names only work in the verbatim form.
        assert_eq!(windows_form(r"\\?\UNC\server\share\dir.\a"), None);
        assert_eq!(windows_form(r"\\?\C:\dir.\a"), None);
        assert_eq!(windows_form("/home/x"), None);
    }

    #[test]
    fn canonical_paths_are_plain_and_usable() {
        let dir = tempfile::tempdir().unwrap();
        let path = canonicalize(dir.path()).unwrap();
        assert!(path.is_dir());
        assert!(!path.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(canonicalize(&path).unwrap(), path);
    }

    #[test]
    fn programs_need_an_executable_extension_and_an_absolute_directory() {
        let dir = tempfile::tempdir().unwrap();
        let (first, second) = (dir.path().join("a"), dir.path().join("b"));
        for path in [&first, &second] {
            fs::create_dir(path).unwrap();
        }
        // npm writes a shell script next to the .cmd and .ps1 shims.
        for name in ["server", "server.ps1", "server.cmd"] {
            fs::write(first.join(name), "").unwrap();
        }
        fs::write(second.join("server.exe"), "").unwrap();
        let ext = ".COM;.EXE;.BAT;.CMD;.PS1";
        let find = |dirs: Vec<PathBuf>, ext| find(dirs.into_iter(), "server", ext);
        assert_eq!(
            find(vec![first.clone(), second.clone()], ext),
            Some(first.join("server.cmd"))
        );
        assert_eq!(
            find(vec![second.clone(), first.clone()], ext),
            Some(second.join("server.exe"))
        );
        assert_eq!(find(vec![first.clone()], ".PS1"), None);
        // The same directory, reached through a relative PATH entry.
        let up = env::current_dir().unwrap().components().count() - 1;
        let relative: PathBuf = std::iter::repeat_n("..", up).collect();
        let inside = relative.join(
            first
                .strip_prefix(first.ancestors().last().unwrap())
                .unwrap(),
        );
        assert!(cfg!(windows) || inside.join("server.cmd").is_file());
        assert_eq!(find(vec![inside, "".into(), ".".into()], ext), None);
    }

    #[test]
    fn clipboard_text_is_encoded_for_the_terminal_and_windows() {
        assert_eq!(osc52("foobar"), "\x1b]52;c;Zm9vYmFy\x07");
        assert_eq!(osc52("fooba"), "\x1b]52;c;Zm9vYmE=\x07");
        assert_eq!(osc52("ю!!!"), "\x1b]52;c;0Y4hISE=\x07");
        assert_eq!(osc52("a"), "\x1b]52;c;YQ==\x07");
        assert_eq!(crlf("a\nb\r\nc"), "a\r\nb\r\nc");
    }
}
