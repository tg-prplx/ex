use super::*;
use std::path::Path;

// Nerd Fonts v3 Devicons and Codicons. Keep the second cell clear for double-width fonts.
pub(super) fn file(path: Option<&Path>, icons: bool) -> (&'static str, Color) {
    let lang = syntax::language(path);
    let name = path
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let ext = path
        .and_then(Path::extension)
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let (glyph, color) = match (name, ext, lang) {
        ("Cargo.toml" | "package.json", ..) => ("\u{eb29}", GOLD),
        (".gitignore" | ".gitconfig" | ".gitattributes", ..) => ("\u{e702}", rgb(0xf4765a)),
        (".env", ..) => ("\u{eb11}", GOLD),
        (_, "lock", _) => ("\u{ea75}", MUTED),
        (_, "tsx" | "jsx", _) => ("\u{e7ba}", rgb(0x61dafb)),
        (_, "png" | "jpg" | "jpeg" | "svg" | "gif" | "webp", _) => ("\u{eaea}", LILAC),
        (_, "zip" | "tar" | "gz" | "xz", _) => ("\u{eaef}", GOLD),
        (_, "pdf", _) => ("\u{eaeb}", RED),
        (_, _, "Rust") => ("\u{e7a8}", rgb(0xf49b77)),
        (_, _, "Python") => ("\u{e73c}", GOLD),
        (_, _, "JavaScript") => ("\u{e781}", rgb(0xf4db62)),
        (_, _, "TypeScript") => ("\u{e8ca}", ACCENT),
        (_, _, "Markdown") => ("\u{eb1d}", ACCENT),
        (_, _, "JSON") => ("\u{eb0f}", GOLD),
        (_, _, "TOML" | "INI" | "Makefile") => ("\u{eb51}", MUTED),
        (_, _, "YAML") => ("\u{e8eb}", TEAL),
        (_, _, "Shell") => ("\u{ea85}", TEAL),
        (_, _, "HTML") => ("\u{e736}", rgb(0xff986f)),
        (_, _, "CSS") => ("\u{e749}", LILAC),
        (_, _, "C++") => ("\u{e7a3}", ACCENT),
        (_, _, "C") => ("\u{e771}", ACCENT),
        (_, _, "C#") => ("\u{e7b2}", LILAC),
        (_, _, "Swift") => ("\u{e755}", rgb(0xff906e)),
        (_, _, "Go") => ("\u{e724}", TEAL),
        (_, _, "Lua") => ("\u{e826}", ACCENT),
        (_, _, "Dockerfile") => ("\u{e7b0}", ACCENT),
        (_, _, "Java") => ("\u{e738}", RED),
        (_, _, "Kotlin") => ("\u{e81b}", LILAC),
        (_, _, "SQL") => ("\u{eace}", TEAL),
        (_, _, "Vue") => ("\u{e8dc}", TEAL),
        (_, _, "Ruby") => ("\u{e739}", RED),
        (_, _, "PHP") => ("\u{e73d}", LILAC),
        (_, _, "Zig") => ("\u{e8ef}", GOLD),
        (_, _, "Dart") => ("\u{e798}", ACCENT),
        (_, _, "GraphQL") => ("\u{e7f4}", LILAC),
        (_, _, "Haskell") => ("\u{e777}", LILAC),
        (_, _, "Plain Text") => ("\u{ea7b}", MUTED),
        _ => ("\u{eae9}", ACCENT),
    };
    if icons {
        return (glyph, color);
    }
    let mark = match lang {
        "Rust" => "rs",
        "Python" => "py",
        "TypeScript" => "TS",
        "JavaScript" => "JS",
        "Go" => "go",
        "C++" => "C+",
        "C" => "C",
        "JSON" => "{}",
        "Shell" => "$_",
        "HTML" => "<>",
        _ => "≡",
    };
    (mark, color)
}

pub(super) fn action(action: Action, icons: bool) -> (&'static str, Color) {
    use Action::*;
    let (glyph, plain, tint) = match action {
        New | NewFile => ("\u{ea7f}", "+", ACCENT),
        NewFolder => ("\u{ea80}", "+", GOLD),
        RenameEntry => ("\u{ea73}", "→", GOLD),
        DeleteEntry => ("\u{ea81}", "×", RED),
        Reload => ("\u{eb37}", "↻", TEAL),
        Recent | Reopen => ("\u{ea82}", "↺", TEAL),
        Open => ("\u{eaf7}", "↗", GOLD),
        Quick => ("\u{ea94}", "/", TEAL),
        Project | Find | Again | Previous | FindCase | FindWord | FindRegex => {
            ("\u{ea6d}", "/", ACCENT)
        }
        Palette => ("\u{ea85}", ">", TEAL),
        Changes => ("\u{ea68}", "±", LILAC),
        Problems => ("\u{ea87}", "!", RED),
        Theme => ("\u{eb2a}", "*", LILAC),
        Icons => ("\u{eb59}", "◇", GOLD),
        Whitespace => ("\u{eb7d}", "·", MUTED),
        MinimapToggle => ("\u{ec05}", "≡", TEAL),
        Zen => ("\u{ea70}", "◇", ACCENT),
        LspRequest(crate::lsp::Request::References) => ("\u{eb36}", "λ", LILAC),
        LspRequest(crate::lsp::Request::Symbols) => ("\u{eb86}", "@", LILAC),
        LspRequest(crate::lsp::Request::Completion) => ("\u{ea61}", "λ", GOLD),
        LspRequest(_) | Restart => ("\u{eac4}", "λ", LILAC),
        Save | SaveAs => ("\u{eb4b}", "+", ACCENT),
        Focus | Toggle => ("\u{eaf0}", "≡", MUTED),
        _ => ("\u{eab6}", "›", MUTED),
    };
    (if icons { glyph } else { plain }, tint)
}

pub(super) fn completion(kind: u8, icons: bool) -> (&'static str, Color) {
    let (icon, plain, color) = match kind {
        2..=4 => ("\u{ea8c}", "fn", LILAC),
        5 | 10 => ("\u{eb65}", ". ", TEAL),
        6 => ("\u{ea88}", "v ", ACCENT),
        7 | 8 | 22 => ("\u{eb5b}", "T ", GOLD),
        9 => ("\u{ea8b}", "::", LILAC),
        13 | 20 => ("\u{ea95}", "E ", GOLD),
        14 => ("\u{eb62}", "kw", ACCENT),
        15 => ("\u{eb66}", "{}", TEAL),
        21 => ("\u{eb5d}", "C ", GOLD),
        _ => ("\u{ea92}", "· ", MUTED),
    };
    (if icons { icon } else { plain }, color)
}
