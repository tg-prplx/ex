use super::*;
use crate::app::files::label;

fn panel(frame: &mut Frame, area: Rect, title: &str, color: Color) {
    let screen = frame.area();
    let shadow = Rect::new(area.x + 1, area.y + 1, area.width, area.height).intersection(screen);
    frame.render_widget(Clear, shadow);
    frame.buffer_mut().set_style(shadow, fg(BAR).bg(BAR));
    frame.render_widget(Clear, area);
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(fg(color))
            .style(fg(FG).bg(TAB))
            .title(format!(
                " {} ",
                fit(title, area.width.saturating_sub(6) as usize)
            )),
        area,
    );
}

pub(super) fn dialog(frame: &mut Frame, app: &mut App, w: usize, h: usize) {
    let d = app.dialog.as_ref().unwrap();
    let nerd = app.appearance.icons;
    let (title, icon, color) = match &d.kind {
        Kind::Palette => ("Command Palette".into(), ">", ACCENT),
        Kind::Files => ("Quick Open".into(), "/", TEAL),
        Kind::Project => ("Search in Files".into(), "/", TEAL),
        Kind::Targets(title) => (title.to_string(), "@", LILAC),
        Kind::Path => ("Open or create · path".into(), "/", ACCENT),
        Kind::SavePath(_) => ("Save as · path".into(), "/", ACCENT),
        Kind::Search => ("Find".into(), "/", ACCENT),
        Kind::Pattern => ("Replace all · find".into(), "/", ACCENT),
        Kind::Replacement => (format!("Replace ‘{}’ with", app.query), "→", GOLD),
        Kind::LineNumber => (
            format!("Go to line · 1–{}", app.doc().text().len_lines()),
            ":",
            ACCENT,
        ),
        Kind::Unsaved(_) => (format!("Save changes to {}?", app.doc().name()), "!", GOLD),
        Kind::Overwrite(path, _) => (
            format!(
                "Overwrite {}?",
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            "!",
            RED,
        ),
        Kind::Create(folder, dir) => (
            format!(
                "New {} in {}",
                if *dir { "folder" } else { "file" },
                label(folder)
            ),
            "+",
            ACCENT,
        ),
        Kind::Rename(path) => (format!("Rename {}", label(path)), "→", GOLD),
        Kind::Trash(path) => (format!("Delete {}?", label(path)), "!", RED),
        Kind::Reload => (format!("Discard edits to {}?", app.doc().name()), "!", RED),
        Kind::Recent => ("Open Recent".into(), "/", TEAL),
        Kind::Symbol => ("Rename symbol".into(), "→", GOLD),
    };
    let icon = if !nerd {
        icon
    } else {
        match d.kind {
            Kind::Files | Kind::Recent | Kind::Project | Kind::Search | Kind::Pattern => "\u{ea6d}",
            Kind::Palette => "\u{ea85}",
            Kind::Targets(_) => "\u{eb86}",
            Kind::SavePath(_) => "\u{eb4b}",
            Kind::Path => "\u{eaf7}",
            Kind::Create(_, dir) => {
                if dir {
                    "\u{ea80}"
                } else {
                    "\u{ea7f}"
                }
            }
            Kind::Rename(_) | Kind::Symbol => "\u{ea73}",
            Kind::LineNumber => "\u{ea94}",
            _ => icon,
        }
    };
    let list = matches!(
        d.kind,
        Kind::Palette | Kind::Files | Kind::Project | Kind::Targets(_) | Kind::Recent
    );
    let footer = list && h >= 10;
    let rows = if list {
        d.len().clamp(1, 12).min(h - 5 - usize::from(footer))
    } else {
        0
    };
    let width = (w - 4).min(if list { 76 } else { 60 });
    let x = (w - width) / 2;
    let finding = matches!(d.kind, Kind::Search | Kind::Pattern);
    let total = rows + 3 + usize::from(footer || finding);
    let y = if h >= total + 4 { 2 } else { 1 };
    panel(
        frame,
        Rect::new(x as u16, y as u16, width as u16, total as u16),
        &title,
        color,
    );
    let buf = frame.buffer_mut();
    let inside = width - 4;
    if d.confirm() {
        let keys = match (&d.kind, inside < 38) {
            (Kind::Unsaved(_), false) => "[S] Save   [D] Discard   [Esc] Cancel",
            (Kind::Unsaved(_), true) => "S Save D Discard",
            (Kind::Trash(_), false) => "[Y] Move to Trash   [Esc] Cancel",
            (Kind::Reload, false) => "[Y] Reload from Disk   [Esc] Cancel",
            (_, false) => "[Y] Overwrite   [Esc] Cancel",
            (_, true) => "Y Yes  Esc No",
        };
        put(buf, x + 2, y + 1, inside, keys, fg(WHITE));
        return;
    }
    fill(buf, x + 1, y + 1, width - 2, INPUT);
    put(buf, x + 2, y + 1, 1, icon, fg(color).add_modifier(BOLD));
    let mut start = d.cursor;
    let mut col = 0;
    for (at, g) in d.input[..d.cursor].grapheme_indices(true).rev() {
        if col + g.width() >= inside - 2 {
            break;
        }
        col += g.width();
        start = at;
    }
    put(buf, x + 4, y + 1, inside - 2, &d.input[start..], fg(WHITE));
    let busy = app.indexing() || app.searcher.as_ref().is_some_and(|s| s.busy());
    if list && d.len() == 0 {
        let hint = if busy {
            "Searching…"
        } else if d.kind == Kind::Project && d.input.is_empty() {
            "Type to search the workspace"
        } else {
            "No results"
        };
        put(buf, x + 2, y + 2, inside, hint, fg(MUTED));
    } else if list {
        let top = (d.selected + 1).saturating_sub(rows);
        app.view.choices = Some((
            Rect::new(
                (x + 1) as u16,
                (y + 2) as u16,
                (width - 2) as u16,
                rows as u16,
            ),
            top,
        ));
        for i in top..top + rows {
            let line = y + 2 + i - top;
            let selected = i == d.selected;
            if selected {
                fill(buf, x + 1, line, width - 2, ACTIVE);
                put(buf, x + 1, line, 1, "▎", fg(color));
            }
            let style = fg(if selected { WHITE } else { FG });
            let (label, key, mark, tint) = if let Some(&j) = d.commands.get(i) {
                let (action, label, key) = COMMANDS[j];
                let (mark, tint) = icons::action(action, nerd);
                (Cow::Borrowed(label), Cow::Borrowed(key), mark, tint)
            } else if let Some(path) = d.files.get(i) {
                let (mark, tint) = icons::file(Some(path), nerd);
                (path.to_string_lossy(), Cow::Borrowed(""), mark, tint)
            } else if let Some(hit) = d.hits.get(i) {
                let path = hit.path.strip_prefix(&app.tree.root).unwrap_or(&hit.path);
                (
                    Cow::Borrowed(hit.preview.as_str()),
                    Cow::Owned(format!("{}:{}", path.display(), hit.row + 1)),
                    icons::file(Some(path), nerd).0,
                    TEAL,
                )
            } else {
                let t = &d.targets[d.filtered[i]];
                let file = t.path.file_name().unwrap_or_default().to_string_lossy();
                let location = if matches!(d.kind, Kind::Targets("Git changes")) {
                    String::new()
                } else if d.kind == Kind::Recent {
                    label(t.path.parent().unwrap_or(&t.path))
                } else {
                    format!("{}:{}", file, t.point.row + 1)
                };
                (
                    Cow::Borrowed(t.label.as_str()),
                    Cow::Owned(location),
                    icons::file(Some(&t.path), nerd).0,
                    LILAC,
                )
            };
            put(buf, x + 2, line, 2, mark, fg(tint));
            let key = fit(&key, inside / 2);
            let available = inside.saturating_sub(key.width() + 4);
            put(buf, x + 5, line, available, &fit(&label, available), style);
            put(
                buf,
                x + width - 2 - key.width(),
                line,
                key.width(),
                &key,
                fg(if selected { WHITE } else { MUTED }),
            );
        }
    }
    if finding {
        let line = y + 2;
        fill(buf, x + 1, line, width - 2, PANEL);
        let mut at = x + 2;
        for (on, name, key) in [
            (app.find.case, "Case", "Alt+C"),
            (app.find.word, "Word", "Alt+W"),
            (app.find.regex, "Regex", "Alt+R"),
        ] {
            let label = format!("[{}] {name}", if on { "x" } else { " " });
            // Narrow terminals only have room for the state.
            let label = if inside >= 52 {
                format!("{label} {key}")
            } else if inside >= 27 {
                label
            } else {
                format!("{}{}", if on { "+" } else { "-" }, name)
            };
            let max = (x + 2 + inside).saturating_sub(at);
            put(
                buf,
                at,
                line,
                max,
                &label,
                fg(if on { color } else { MUTED }),
            );
            at += label.width() + if inside >= 52 { 2 } else { 1 };
        }
        if app.find.regex
            && !d.input.is_empty()
            && let Err(e) = Matcher::new(&d.input, app.find)
        {
            fill(buf, x + 1, line, width - 2, PANEL);
            put(buf, x + 2, line, inside, &" ".repeat(inside), fg(RED));
            put(
                buf,
                x + 2,
                line,
                inside,
                &fit(&e.to_string(), inside),
                fg(RED),
            );
        }
    }
    if footer {
        let line = y + 2 + rows;
        fill(buf, x + 1, line, width - 2, PANEL);
        let count = if busy {
            "searching…".into()
        } else {
            format!(
                "{} {}",
                d.len(),
                if d.len() == 1 { "result" } else { "results" }
            )
        };
        put(buf, x + 2, line, inside, &count, fg(MUTED));
        if inside >= 48 {
            put(
                buf,
                x + width - 35,
                line,
                33,
                "↑↓ Navigate   Enter Open   Esc ×",
                fg(MUTED),
            );
        }
    }
    frame.set_cursor_position(((x + 4 + col) as u16, (y + 1) as u16));
}

pub(super) fn assist(
    frame: &mut Frame,
    popup: &Popup,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    nerd: bool,
) -> Option<(Rect, usize)> {
    let (title, width, rows) = match popup {
        Popup::Complete { items, .. } => {
            let widest = items
                .iter()
                .map(|item| item.label.width() + item.detail.width().min(24) + 10)
                .max()
                .unwrap_or(0);
            (
                "Suggestions",
                (w - 2).min(widest.clamp(38, 64)),
                items.len().min(8),
            )
        }
        Popup::Hover { text, .. } => {
            let width = (w - 2).min(72);
            let lines = text
                .lines()
                .map(|line| line.width().max(1).div_ceil(width - 4))
                .sum::<usize>();
            ("Hover", width, lines.clamp(1, 12))
        }
    };
    let above = y;
    let below = h - y - 2;
    let height = (rows + 2).min(above.max(below));
    if height < 3 {
        return None;
    }
    let left = x.saturating_sub(2).min(w - width - 1);
    let top = if below >= height { y + 1 } else { y - height };
    let area = Rect::new(left as u16, top as u16, width as u16, height as u16);
    panel(frame, area, title, ACCENT);
    match popup {
        Popup::Complete {
            items,
            selected,
            explicit,
        } => {
            let buf = frame.buffer_mut();
            let from = (selected + 1).saturating_sub(height - 2);
            let count = format!(" {}/{} ", selected + 1, items.len());
            if width >= 28 {
                put(
                    buf,
                    left + width - count.len() - 2,
                    top,
                    count.len(),
                    &count,
                    fg(TEAL),
                );
            }
            let hint = if *explicit {
                " Tab/Enter accept · Esc close "
            } else {
                " Tab accept · Esc close "
            };
            if hint.width() + 4 <= width {
                put(buf, left + 2, top + height - 1, width - 4, hint, fg(MUTED));
            }
            for (i, item) in items.iter().skip(from).take(height - 2).enumerate() {
                let line = top + i + 1;
                if i + from == *selected {
                    fill(buf, left + 1, line, width - 2, ACTIVE);
                    put(buf, left + 1, line, 1, "▎", fg(ACCENT));
                }
                let (icon, color) = icons::completion(item.kind, nerd);
                put(buf, left + 2, line, 2, icon, fg(color));
                let label = fit(&item.label, width - 7);
                put(buf, left + 5, line, width - 7, &label, fg(WHITE));
                let remaining = width.saturating_sub(label.width() + 9);
                if remaining > 4 {
                    let detail = fit(&item.detail, remaining);
                    put(
                        buf,
                        left + width - 2 - detail.width(),
                        line,
                        remaining,
                        &detail,
                        fg(MUTED),
                    );
                }
            }
            Some((
                Rect::new(area.x + 1, area.y + 1, area.width - 2, area.height - 2),
                from,
            ))
        }
        Popup::Hover { text, scroll } => {
            let body = Rect::new(
                (left + 2) as u16,
                (top + 1) as u16,
                (width - 4) as u16,
                (height - 2) as u16,
            );
            frame.render_widget(
                Paragraph::new(text.as_str())
                    .style(fg(FG))
                    .wrap(Wrap { trim: false })
                    .scroll((*scroll as u16, 0)),
                body,
            );
            None
        }
    }
}
