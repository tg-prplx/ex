use super::*;
use crate::app::View;

fn button(view: &mut View, x: usize, y: usize, len: usize, action: Action) {
    view.buttons
        .push((Rect::new(x as u16, y as u16, len as u16, 1), action));
}

pub(super) fn draw(buf: &mut Buffer, app: &mut App, w: usize) {
    let nerd = app.appearance.icons;
    let y = app.view.editor_y - 2;
    if y == 1 {
        fill(buf, 0, 0, w, BAR);
        put(
            buf,
            0,
            0,
            6,
            if nerd { " \u{eac4} ex " } else { "  ex  " },
            fg(WHITE).bg(BLUE).add_modifier(BOLD),
        );
        button(&mut app.view, 0, 0, 6, Action::Toggle);
        if w >= 84 {
            put(
                buf,
                8,
                0,
                19,
                if nerd {
                    "\u{eaf0} Files   \u{ea6d} Search"
                } else {
                    "Files     Search"
                },
                fg(MUTED),
            );
            button(&mut app.view, 8, 0, 7, Action::Focus);
            button(&mut app.view, 18, 0, 8, Action::Project);
        }
        let n = (w / 3).clamp(23, 54);
        let x = (w - n) / 2;
        let root = app
            .tree
            .root
            .file_name()
            .unwrap_or(app.tree.root.as_os_str())
            .to_string_lossy();
        fill(buf, x, 0, n, INPUT);
        if nerd {
            put(buf, x - 1, 0, 1, "\u{e0b6}", fg(INPUT));
            put(buf, x + n, 0, 1, "\u{e0b4}", fg(INPUT));
        }
        put(
            buf,
            x + 1,
            0,
            2,
            if nerd { "\u{ea62}" } else { "/" },
            fg(ACCENT),
        );
        put(buf, x + 4, 0, n - 13, &fit(&root, n - 13), fg(FG));
        put(buf, x + n - 8, 0, 7, "Ctrl+P", fg(MUTED));
        button(&mut app.view, x, 0, n, Action::Quick);
        if w >= 96 {
            let (icon, color) = icons::action(Action::Theme, nerd);
            put(buf, w - 22, 0, 2, icon, fg(color));
            put(buf, w - 20, 0, 3, "F10", fg(MUTED));
            button(&mut app.view, w - 22, 0, 5, Action::Theme);
        }
        put(buf, w - 14, 0, 13, "F1  Commands", fg(FG));
        button(&mut app.view, w - 14, 0, 14, Action::Palette);
    }
    if app.view.side > 0 {
        explorer(buf, app, y);
    }
    let side = app.view.side;
    fill(buf, side, y, w - side, PANEL);
    let tab_width = |doc: &Document| doc.name().width().min(24) + 9;
    let mut first = app.active;
    let mut used = tab_width(app.doc());
    while first > 0 && used + tab_width(&app.docs[first - 1]) <= w - side - 3 {
        first -= 1;
        used += tab_width(&app.docs[first]);
    }
    let mut x = side;
    for (i, doc) in app.docs.iter().enumerate().skip(first) {
        if w - x < 13 {
            break;
        }
        let active = i == app.active;
        let n = tab_width(doc).min(w - x - 3);
        fill(buf, x, y, n, if active { BG } else { TAB });
        if active {
            put(buf, x, y, 1, "▎", fg(ACCENT));
        }
        let (mark, color) = icons::file(doc.path.as_deref(), nerd);
        put(buf, x + 2, y, 2, mark, fg(color));
        put(
            buf,
            x + 5,
            y,
            n - 9,
            &fit(doc.name(), n - 9),
            fg(if active { WHITE } else { MUTED }),
        );
        put(
            buf,
            x + n - 2,
            y,
            1,
            if doc.dirty() {
                "●"
            } else if nerd {
                "\u{ea76}"
            } else {
                "×"
            },
            fg(if doc.dirty() { TEAL } else { FAINT }),
        );
        app.view.tabs.push((x..x + n, i));
        x += n;
    }
    put(
        buf,
        x + 1,
        y,
        1,
        if nerd { "\u{ea60}" } else { "+" },
        fg(MUTED),
    );
    button(&mut app.view, x, y, 3, Action::New);
    let doc = app.doc();
    let breadcrumb = if let Some(file) = &doc.path {
        file.strip_prefix(&app.tree.root)
            .unwrap_or(file)
            .to_string_lossy()
            .replace(
                std::path::MAIN_SEPARATOR,
                if nerd { "  \u{eab6}  " } else { "  ›  " },
            )
    } else {
        "Untitled".into()
    };
    let available = w - side - 4;
    put(
        buf,
        side + 2,
        y + 1,
        available,
        &fit(&breadcrumb, available),
        fg(MUTED),
    );
    if doc.path.is_some() && available > breadcrumb.width() + 20 {
        put(
            buf,
            w - 14,
            y + 1,
            12,
            if nerd {
                "\u{eb86} F6 Symbols"
            } else {
                "F6  Symbols"
            },
            fg(FAINT),
        );
        button(
            &mut app.view,
            w - 14,
            y + 1,
            12,
            Action::LspRequest(crate::lsp::Request::Symbols),
        );
    }
}

fn explorer(buf: &mut Buffer, app: &mut App, y: usize) {
    let side = app.view.side;
    let h = app.view.height;
    let tree = &mut app.tree;
    let nerd = app.appearance.icons;
    buf.set_style(
        Rect::new(0, y as u16, side as u16, (h + 2) as u16),
        fg(FG).bg(PANEL),
    );
    put(
        buf,
        2,
        y,
        side - 4,
        if nerd && side >= 20 {
            "\u{eaf0}  EXPLORER"
        } else {
            "EXPLORER"
        },
        fg(if app.focus { ACCENT } else { MUTED }).add_modifier(BOLD),
    );
    if side >= 17 {
        put(
            buf,
            side - 4,
            y,
            2,
            if nerd { "\u{eb37}" } else { "F5" },
            fg(MUTED),
        );
        button(&mut app.view, side - 5, y, 3, Action::Refresh);
    }
    let name = tree
        .root
        .file_name()
        .unwrap_or(tree.root.as_os_str())
        .to_string_lossy();
    fill(buf, 0, y + 1, side, LINE);
    put(
        buf,
        1,
        y + 1,
        1,
        if nerd { "\u{eab4}" } else { "⌄" },
        fg(ACCENT),
    );
    put(
        buf,
        3,
        y + 1,
        side - 4,
        &fit(&name.to_uppercase(), side - 4),
        fg(FG).add_modifier(BOLD),
    );
    scroll(&mut tree.top, tree.selected, h);
    tree.top = tree.top.min(tree.rows.len().saturating_sub(h));
    for (dy, entry) in tree.rows.iter().skip(tree.top).take(h).enumerate() {
        let line = y + 2 + dy;
        let selected = tree.selected == tree.top + dy
            && (app.focus || app.docs[app.active].path.as_ref() == Some(&entry.path));
        if selected {
            fill(buf, 0, line, side, if app.focus { ACTIVE } else { INPUT });
            put(buf, 0, line, 1, "▎", fg(ACCENT));
        }
        let x = 2 + entry.depth * 2;
        if x + 4 >= side {
            continue;
        }
        for col in (2..x).step_by(2) {
            put(buf, col, line, 1, "│", fg(EDGE));
        }
        let (icon, color) = if entry.dir {
            (
                match (nerd, entry.expanded) {
                    (true, true) => "\u{eaf7}",
                    (true, false) => "\u{ea83}",
                    (false, true) => "⌄",
                    (false, false) => "›",
                },
                if entry.expanded { ACCENT } else { GOLD },
            )
        } else {
            icons::file(Some(&entry.path), nerd)
        };
        put(buf, x, line, 2, icon, fg(color));
        let status = app.git.status(&entry.path);
        let tint = match status {
            Some('?' | 'A') => TEAL,
            Some('M') => GOLD,
            Some('U' | 'D') => RED,
            Some(_) => LILAC,
            None => FG,
        };
        if let Some(code) = status {
            put(buf, side - 2, line, 1, &code.to_string(), fg(tint));
        }
        let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
        let max = side.saturating_sub(x + if status.is_some() { 6 } else { 4 });
        put(
            buf,
            x + 3,
            line,
            max,
            &fit(&name, max),
            fg(if selected { WHITE } else { tint }),
        );
    }
    if tree.rows.is_empty() {
        put(buf, 2, y + 3, side - 3, "Empty folder", fg(MUTED));
    }
}

pub(super) fn welcome(buf: &mut Buffer, app: &mut App, w: usize, height: usize) {
    let side = app.view.side;
    let size = (w - side - 4).min(44);
    let x = side + (w - side - size) / 2;
    let large = height >= 17;
    let mut y = app.view.editor_y + (height - if large { 16 } else { 10 }) / 2;
    if large {
        let art = [
            " ▄████▄   ██  ██ ",
            " ██▄▄██    ████  ",
            " ██▀▀▀▀    ████  ",
            " ▀████▀   ██  ██ ",
        ];
        for (i, s) in art.iter().enumerate() {
            put(
                buf,
                x + (size - 17) / 2,
                y + i,
                17,
                s,
                fg([rgb(0x9fe5ff), rgb(0x75c9ff), rgb(0x509cff), rgb(0x867fff)][i]),
            );
        }
        y += 5;
    }
    put(buf, x, y, 14, "QUICK START", fg(MUTED).add_modifier(BOLD));
    put(
        buf,
        x + size - 8,
        y,
        8,
        &format!("v{}", env!("CARGO_PKG_VERSION")),
        fg(FAINT),
    );
    for (i, (label, key, action)) in [
        ("New text file", "Ctrl+N", Action::New),
        ("Open file or folder", "Ctrl+O", Action::Open),
        ("Go to file", "Ctrl+P", Action::Quick),
        ("Search in files", "Ctrl+J", Action::Project),
        ("Git changes", "F9", Action::Changes),
        ("Command palette", "F1", Action::Palette),
    ]
    .into_iter()
    .enumerate()
    {
        let line = y + 2 + i;
        let (icon, color) = icons::action(action, app.appearance.icons);
        put(buf, x, line, 2, icon, fg(color));
        put(buf, x + 4, line, size - 14, label, fg(FG));
        let n = key.len() + 2;
        put(
            buf,
            x + size - n,
            line,
            n,
            &format!(" {key} "),
            fg(MUTED).bg(INPUT),
        );
        button(&mut app.view, x, line, size, action);
    }
    let hint = "Start typing to edit";
    if large && height >= 20 {
        let theme = app.appearance.theme.name();
        let label = format!(
            "{}  {theme}   F10",
            icons::action(Action::Theme, app.appearance.icons).0
        );
        let at = x + (size - label.width()) / 2;
        put(buf, at, y + 11, label.width(), &label, fg(LILAC));
        button(&mut app.view, at, y + 11, label.width(), Action::Theme);
    }
    put(
        buf,
        x + (size - hint.len()) / 2,
        y + 9,
        hint.len(),
        hint,
        fg(FAINT).add_modifier(Modifier::ITALIC),
    );
}

pub(super) fn status(buf: &mut Buffer, app: &mut App, w: usize, h: usize, row: usize, col: usize) {
    let y = h - 1;
    let nerd = app.appearance.icons;
    fill(buf, 0, y, w, STATUS);
    let mode = match (app.zen, app.focus, nerd) {
        (true, _, true) => " \u{ea70} ZEN ",
        (_, true, true) => " \u{eaf0} TREE ",
        (_, _, true) => " \u{ea85} ex ",
        (true, _, _) => " ZEN ",
        (_, true, _) => " TREE ",
        _ => " ex ",
    };
    put(
        buf,
        0,
        y,
        mode.width(),
        mode,
        fg(WHITE).bg(BLUE).add_modifier(BOLD),
    );
    button(
        &mut app.view,
        0,
        y,
        mode.width(),
        if app.zen {
            Action::Zen
        } else {
            Action::Palette
        },
    );
    if nerd {
        put(buf, mode.width(), y, 1, "\u{e0b0}", fg(BLUE));
    }
    let mut x = mode.width() + 1 + usize::from(nerd);
    if !app.message.is_empty() {
        put(
            buf,
            x,
            y,
            w - x,
            &fit(&app.message, w - x),
            fg(if app.error { RED } else { WHITE }),
        );
        return;
    }
    let doc = &app.docs[app.active];
    let lang = syntax::language(doc.path.as_deref());
    let mut right = format!("Ln {}, Col {} ", row + 1, col + 1);
    if w >= 68 {
        right.push_str(if doc.crlf { "  CRLF  " } else { "  LF  " });
    }
    if w >= 84 {
        right.push_str(&doc.unit.label());
        right.push_str("  ");
    }
    if w >= 108 {
        right.push_str("UTF-8   ");
    }
    if w >= 52 {
        if nerd {
            right.push_str(icons::file(doc.path.as_deref(), true).0);
            right.push(' ');
        }
        right.push_str(lang);
        right.push(' ');
    }
    let limit = w.saturating_sub(right.width());
    put(buf, limit, y, right.width(), &right, fg(FG));
    button(&mut app.view, limit, y, right.width(), Action::Go);
    if let Some(branch) = app.git.branch()
        && limit > x + 18
    {
        let name = fit(branch, 16.min(limit - x - 12));
        let s = if nerd {
            format!("\u{e725} {name}")
        } else {
            format!("git:{name}")
        };
        put(buf, x, y, s.width(), &s, fg(WHITE));
        button(&mut app.view, x, y, s.width(), Action::Changes);
        x += s.width() + 2;
    }
    let issues = app.lsp.diagnostics(doc);
    if x + 10 < limit {
        let errors = issues.iter().filter(|d| d.severity == 1).count();
        let warnings = issues.iter().filter(|d| d.severity == 2).count();
        let s = if nerd {
            format!("\u{ea87} {errors}  \u{ea6c} {warnings}")
        } else {
            format!("× {errors}  △ {warnings}")
        };
        put(
            buf,
            x,
            y,
            limit - x,
            &s,
            fg(if errors > 0 {
                RED
            } else if warnings > 0 {
                GOLD
            } else {
                MUTED
            }),
        );
        button(&mut app.view, x, y, s.width(), Action::Problems);
        x += s.width() + 2;
    }
    let status = app.lsp.status(doc);
    if x + status.width() < limit && !status.is_empty() {
        put(
            buf,
            x,
            y,
            status.width(),
            &status,
            fg(if status.starts_with('●') {
                TEAL
            } else {
                GOLD
            }),
        );
        x += status.width() + 2;
    }
    let help = if !app.inline.text.is_empty() {
        "Wisp  Tab accept  Esc dismiss"
    } else if app.inline.generating() {
        "Wisp…"
    } else if app.focus {
        "N New  R Rename  Del Delete  ^E Editor"
    } else {
        "^S Save   ^Q Quit"
    };
    if x + help.width() < limit {
        put(buf, x, y, help.width(), help, fg(MUTED));
    }
}
