use super::*;
use crate::syntax::Role;
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};

#[derive(Default, Copy, Clone, PartialEq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    DarkPlus,
    TokyoNight,
    Mocha,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: Theme,
    pub icons: bool,
    pub minimap: bool,
    pub whitespace: bool,
    pub ai: bool,
}
impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::DarkPlus,
            icons: true,
            minimap: true,
            whitespace: false,
            ai: crate::inline::installed(),
        }
    }
}
impl Appearance {
    fn path() -> io::Result<PathBuf> {
        let config = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::home_dir().map(|p| p.join(".config")))
            .ok_or_else(|| io::Error::other("Missing config directory"))?;
        Ok(config.join("ex/appearance.json"))
    }
    pub fn load() -> io::Result<Self> {
        match fs::read(Self::path()?) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }
    pub fn save(&self) -> io::Result<()> {
        let path = Self::path()?;
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&mut file, self)?;
        writeln!(file)?;
        file.persist(path)?;
        Ok(())
    }
}

impl Theme {
    pub fn next(self) -> Self {
        match self {
            Self::DarkPlus => Self::TokyoNight,
            Self::TokyoNight => Self::Mocha,
            Self::Mocha => Self::DarkPlus,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::DarkPlus => "Dark+",
            Self::TokyoNight => "Tokyo Night",
            Self::Mocha => "Catppuccin Mocha",
        }
    }
    pub(super) fn token(self, role: Role) -> Style {
        use Role::*;
        let colors = match role {
            Text => return fg(FG),
            Comment => [0x78a46b, 0x737fa5, 0x858ba5],
            Keyword => [0x569cd6, 0xbb9af7, 0xcba6f7],
            Flow => [0xc586c0, 0xbb9af7, 0xf5c2e7],
            Type => [0x4ec9b0, 0x2ac3de, 0xf9e2af],
            Function => [0xdcdcaa, 0x7aa2f7, 0x89b4fa],
            String => [0xce9178, 0x9ece6a, 0xa6e3a1],
            Number => [0xb5cea8, 0xff9e64, 0xfab387],
            Variable => [0x9cdcfe, 0xc0caf5, 0xcdd6f4],
            Constant => [0x4fc1ff, 0xff9e64, 0xfab387],
            Operator => [0xd4d4d4, 0x89ddff, 0x89dceb],
            Tag => [0x569cd6, 0xf7768e, 0xf38ba8],
            Attribute => [0x9cdcfe, 0x73daca, 0x89b4fa],
            Escape => [0xd7ba7d, 0x7dcfff, 0xf5c2e7],
            Heading => [0x69baff, 0x7aa2f7, 0x89b4fa],
            Italic | Bold => [0xf1e8cc, 0xc0caf5, 0xf5e0dc],
            Link => [0x65bafa, 0x7dcfff, 0x89dceb],
            Added => [0x84cd88, 0x9ece6a, 0xa6e3a1],
            Removed => [0xff807b, 0xf7768e, 0xf38ba8],
            Bracket(0) => [0xffd700, 0xe0af68, 0xf9e2af],
            Bracket(1) => [0xda70d6, 0xbb9af7, 0xf5c2e7],
            Bracket(_) => [0x39bfff, 0x7dcfff, 0x94e2d5],
        };
        let style = fg(rgb(colors[self as usize]));
        match role {
            Comment | Italic => style.add_modifier(Modifier::ITALIC),
            Heading | Bold => style.add_modifier(BOLD),
            Link => style.add_modifier(Modifier::UNDERLINED),
            _ => style,
        }
    }
    // Remap only the shared UI palette; syntax colors are already theme-specific.
    pub(super) fn apply(self, buf: &mut Buffer) {
        if self == Self::DarkPlus {
            return;
        }
        let tint = |c| {
            let pair = match c {
                BG => [0x1a1b26, 0x1e1e2e],
                PANEL => [0x16161e, 0x181825],
                BAR => [0x101018, 0x11111b],
                TAB => [0x222436, 0x27273b],
                INPUT => [0x2e334e, 0x36364b],
                LINE => [0x24283b, 0x29293e],
                EDGE => [0x343b58, 0x414157],
                BLUE => [0x465b9e, 0x7756a7],
                ACCENT => [0x7aa2f7, 0xcba6f7],
                SELECT => [0x364a82, 0x514674],
                ACTIVE => [0x293f6a, 0x463867],
                FG => [0xc0caf5, 0xcdd6f4],
                FAINT => [0x646e96, 0x7f849c],
                MUTED => [0x929ec9, 0xa6adc8],
                TEAL => [0x73daca, 0x94e2d5],
                RED => [0xf7768e, 0xf38ba8],
                GOLD => [0xe0af68, 0xf9e2af],
                LILAC => [0xbb9af7, 0xf5c2e7],
                STATUS => [0x242b46, 0x302941],
                _ => return c,
            };
            rgb(pair[self as usize - 1])
        };
        for cell in &mut buf.content {
            cell.fg = tint(cell.fg);
            cell.bg = tint(cell.bg);
        }
    }
}
