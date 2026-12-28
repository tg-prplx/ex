use crate::{
    app::{Action, App, COMMANDS, Kind, Popup},
    changes::Mark,
    document::{Document, Matcher, as_str, width},
    syntax,
};
use ratatui::{
    Frame,
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap},
};
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const fn rgb(n: u32) -> Color {
    Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
}
mod chrome;
mod icons;
mod minimap;
mod overlay;
mod theme;
pub use minimap::Minimap;
pub use theme::Appearance;
const STATUS: Color = rgb(0x172b42);
const BG: Color = rgb(0x191c22);
const PANEL: Color = rgb(0x14171d);
const BAR: Color = rgb(0x101217);
const TAB: Color = rgb(0x20242d);
const INPUT: Color = rgb(0x2b313c);
const BLUE: Color = rgb(0x1678cf);
const ACCENT: Color = rgb(0x63b8ff);
const SELECT: Color = rgb(0x284f78);
const ACTIVE: Color = rgb(0x183e61);
const FG: Color = rgb(0xd8dee9);
const MUTED: Color = rgb(0x9ca9bb);
const FAINT: Color = rgb(0x6a788f);
const WHITE: Color = rgb(0xf4f8ff);
const LINE: Color = rgb(0x212732);
const EDGE: Color = rgb(0x303743);
const TEAL: Color = rgb(0x58d6bf);
const GOLD: Color = rgb(0xe9bd75);
const RED: Color = rgb(0xff807b);
const LILAC: Color = rgb(0xc3a3ff);
fn severity(n: u8) -> Color {
    match n {
        1 => RED,
        2 => GOLD,
        _ => ACCENT,
    }
}
const BOLD: Modifier = Modifier::BOLD;
fn fg(c: Color) -> Style {
    Style::default().fg(c)
}
fn fill(buf: &mut Buffer, x: usize, y: usize, w: usize, color: Color) {
    if y < buf.area.height as usize && x < buf.area.width as usize {
        let w = w.min(buf.area.width as usize - x);
        buf.set_style(
            Rect::new(x as u16, y as u16, w as u16, 1),
            Style::default().bg(color),
        );
    }
}
fn put(buf: &mut Buffer, x: usize, y: usize, max: usize, text: &str, style: Style) {
    if x >= buf.area.width as usize || y >= buf.area.height as usize || max == 0 {
        return;
    }
    buf.set_stringn(x as u16, y as u16, text, max, style);
}
fn fit(s: &str, limit: usize) -> Cow<'_, str> {
    if s.width() <= limit {
        return Cow::Borrowed(s);
    }
    let mut left = limit.saturating_sub(1);
    let mut text = String::new();
    for g in s.graphemes(true) {
        if g.width() > left {
            break;
        }
        left -= g.width();
        text.push_str(g);
    }
    text.push('…');
    Cow::Owned(text)
}
fn scroll(offset: &mut usize, index: usize, size: usize) {
    *offset = (*offset).min(index).max((index + 1).saturating_sub(size));
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let (w, h) = (area.width as usize, area.height as usize);
    frame.buffer_mut().set_style(area, fg(FG).bg(BG));
    app.view.buttons.clear();
    app.view.tabs.clear();
    app.view.choices = None;
    if w < 24 || h < 6 {
        app.view
            .minimap
            .layout(&app.docs[app.active], Rect::default());
        put(frame.buffer_mut(), 0, 0, w, "Resize terminal", fg(MUTED));
        return;
    }
    let side = if !app.zen && app.sidebar && (w >= 68 || app.focus) {
        (w / 4).clamp(21, 35).min(w - 16)
    } else {
        0
    };
    let start = if app.zen {
        0
    } else if h >= 12 && w >= 58 {
        3
    } else {
        2
    };
    let height = h - start - 1;
    let gutter = (app.doc().text().len_lines().ilog10() as usize + 1).max(3) + 4;
    app.view.editor_y = start;
    let text_x = side + gutter;
    let (row, col) = (app.doc().row(), app.doc().col());
    app.view.side = side;
    app.view.text_x = text_x;
    app.view.height = height;
    let doc = &mut app.docs[app.active];
    let map = if app.appearance.minimap
        && !app.zen
        && w - side >= 78
        && doc.text().len_lines() > height
    {
        (w / 9).clamp(10, 20)
    } else {
        0
    };
    let right = w - 1 - map - usize::from(map > 0);
    if app.follow {
        let margin = 3.min(height / 5);
        let mut inner = doc.top + margin;
        scroll(&mut inner, row, height - 2 * margin);
        doc.top = inner.saturating_sub(margin);
        scroll(
            &mut doc.left,
            col,
            (right - text_x).saturating_sub(1).max(1),
        );
    }
    doc.top = doc.top.min(doc.text().len_lines().saturating_sub(height));
    app.view.minimap.layout(
        doc,
        Rect::new(
            (w - map - 1) as u16,
            start as u16,
            map as u16,
            height as u16,
        ),
    );
    app.view.syntax.request(doc, height);
    let buf = frame.buffer_mut();
    if !app.zen {
        chrome::draw(buf, app, w);
    }
    let welcome = app.docs.len() == 1
        && app.doc().path.is_none()
        && app.doc().len() == 0
        && height >= 11
        && w - side >= 40;
    if welcome {
        chrome::welcome(buf, app, w, height);
    }
    chrome::status(buf, app, w, h, row, col);
    let doc = app.doc();
    let cursor_col = col;
    let pair = app.view.syntax.pair(doc.pos());
    let theme = app.appearance.theme;
    let matcher = app
        .dialog
        .as_ref()
        .filter(|d| matches!(d.kind, Kind::Search | Kind::Pattern))
        .and_then(|d| Matcher::new(&d.input, app.find).ok());
    let issues = app.lsp.diagnostics(doc);
    let ghost = &app.inline.text;
    let extra = ghost.bytes().filter(|&b| b == b'\n').count();
    for (dy, line) in (doc.top..doc.text().len_lines())
        .take(if welcome { 0 } else { height })
        .enumerate()
    {
        let y = dy + start + if line > row { extra } else { 0 };
        if y >= start + height {
            break;
        }
        let first = issues.partition_point(|d| d.start.row < line);
        let issue = issues.get(first).filter(|d| d.start.row == line);
        let current = line == row;
        if current {
            fill(buf, side, y, w - side, LINE);
        }
        let number = if current { WHITE } else { FAINT };
        if let Some(d) = issue {
            let icon = if !app.appearance.icons {
                "●"
            } else if d.severity == 1 {
                "\u{ea87}"
            } else if d.severity == 2 {
                "\u{ea6c}"
            } else {
                "\u{ea74}"
            };
            put(buf, side, y, 1, icon, fg(severity(d.severity)));
        } else if current {
            put(buf, side, y, 1, "▎", fg(ACCENT));
        }
        put(
            buf,
            side + 1,
            y,
            gutter - 2,
            &format!("{:>width$}", line + 1, width = gutter - 4),
            fg(number),
        );
        if let Some(mark) = app.changes.mark(doc, line) {
            let (sign, color) = match mark {
                Mark::Added => ("▎", TEAL),
                Mark::Modified => ("▎", ACCENT),
                Mark::Deleted => ("▔", RED),
            };
            put(buf, text_x - 2, y, 1, sign, fg(color));
        }
        let slice = doc.line(line);
        // Bound highlighting and layout on minified sources to the viewport prefix.
        let offset = if doc.left > 1024
            && slice.len_bytes() == slice.len_chars()
            && !slice.chunks().any(|s| s.as_bytes().contains(&b'\t'))
        {
            doc.left.min(slice.len_chars())
        } else {
            0
        };
        let end = slice
            .len_chars()
            .min(offset + (doc.left - offset + right) * 4 + 128);
        let text = as_str(slice.slice(offset..end));
        let tokens = app.view.syntax.tokens(line);
        let base = slice.char_to_byte(offset);
        let mut token = 0;
        // Give the matcher some context when a long line is cut off on the left.
        let context = offset.min(256);
        let mut matches = matcher
            .as_ref()
            .map_or(Vec::new(), |m| {
                m.highlights(&as_str(slice.slice(offset - context..end)))
            })
            .into_iter()
            .map(|r| r.start.saturating_sub(context)..r.end.saturating_sub(context));
        let mut hit = matches.next();
        let mut pos = doc.start(line) + offset;
        let sel = doc.selection();
        let mut col = offset;
        let mut indent = offset == 0;
        let mut token_style = theme.token(tokens.first().map_or(syntax::Role::Text, |t| t.role));
        let mut swatch = None;
        let range = issue.and_then(|d| {
            let a = d.start.offset(doc)?;
            let b = d.end.offset(doc)?;
            Some((a..b.max(a + 1), severity(d.severity)))
        });
        for (byte, g) in text.grapheme_indices(true) {
            let start = col;
            col += width(g, start);
            let selected = sel.contains(&pos);
            let paired = pair.is_some_and(|(a, b)| pos == a || pos == b);
            let underlined = range.as_ref().filter(|(r, _)| r.contains(&pos));
            indent &= g == " " || g == "\t";
            pos += g.chars().count();
            if start < doc.left {
                continue;
            }
            let x = text_x + start - doc.left;
            if text_x + col - doc.left > right {
                break;
            }
            while token < tokens.len() && tokens[token].end <= base + byte {
                token += 1;
                token_style = theme.token(tokens.get(token).map_or(syntax::Role::Text, |t| t.role));
            }
            while hit.as_ref().is_some_and(|r| r.end <= byte) {
                hit = matches.next();
            }
            let highlight = hit.as_ref().is_some_and(|r| r.start <= byte);
            let mut style = token_style;
            if paired {
                style = style.bg(rgb(0x424d66)).add_modifier(BOLD);
            }
            if g == "#"
                && let Some(s) = text.get(byte + 1..byte + 7)
                && s.bytes().all(|c| c.is_ascii_hexdigit())
                && !text
                    .as_bytes()
                    .get(byte + 7)
                    .is_some_and(u8::is_ascii_hexdigit)
            {
                let v = u32::from_str_radix(s, 16).unwrap();
                let light = (v >> 16) * 299 + ((v >> 8) & 255) * 587 + (v & 255) * 114 > 140000;
                swatch = Some((byte + 7, fg(if light { BAR } else { WHITE }).bg(rgb(v))));
            }
            if let Some((end, tint)) = swatch
                && byte < end
            {
                style = tint;
            }
            if let Some((_, color)) = underlined {
                style = style.fg(*color).add_modifier(Modifier::UNDERLINED);
            }
            if selected {
                style = style.bg(SELECT);
            } else if highlight {
                style = style.bg(rgb(0x613e19));
            }
            if app.appearance.whitespace && !selected && matches!(g, " " | "\t") {
                put(buf, x, y, 1, if g == "\t" { "→" } else { "·" }, fg(FAINT));
            } else if indent && start % doc.unit.width == 0 && !selected {
                put(buf, x, y, 1, "│", fg(if current { FAINT } else { EDGE }));
            } else if g == "\t" {
                if selected {
                    fill(buf, x, y, col - start, SELECT);
                }
            } else {
                let glyph = if g.chars().any(char::is_control) || g.width() == 0 {
                    "�"
                } else {
                    g
                };
                buf[(x as u16, y as u16)].set_symbol(glyph).set_style(style);
            }
        }
        if current && !ghost.is_empty() && cursor_col >= doc.left {
            let x = text_x + cursor_col - doc.left;
            let style = fg(MUTED).add_modifier(Modifier::ITALIC);
            let mut end_x = x;
            for (i, part) in ghost.split('\n').enumerate() {
                if y + i >= start + height {
                    break;
                }
                let mut at = if i == 0 { x } else { text_x };
                for col in at..right {
                    buf[(col as u16, (y + i) as u16)]
                        .set_symbol(" ")
                        .set_style(fg(FG).bg(LINE));
                }
                for g in part.graphemes(true) {
                    let n = width(g, at - text_x);
                    if at + n > right {
                        at = right;
                        break;
                    }
                    if g != "\t" {
                        put(buf, at, y + i, n, g, style);
                    }
                    at += n;
                }
                end_x = at;
            }
            if y + extra < start + height && end_x < right {
                let suffix = doc
                    .text()
                    .slice(doc.pos()..doc.start(row) + slice.len_chars());
                let visible = suffix.slice(..suffix.len_chars().min(right - end_x));
                put(
                    buf,
                    end_x,
                    y + extra,
                    right - end_x,
                    &as_str(visible),
                    fg(FG),
                );
            }
        } else if let Some(d) = issue
            && col >= doc.left
        {
            let at = text_x + col - doc.left + 4;
            if at + 10 < right {
                put(
                    buf,
                    at,
                    y,
                    right - at,
                    &fit(&d.message, right - at),
                    fg(severity(d.severity)).add_modifier(Modifier::ITALIC),
                );
            }
        }
        if sel.contains(&pos) && col >= doc.left && pos == doc.start(line) + slice.len_chars() {
            fill(buf, text_x + col - doc.left, y, 1, SELECT);
        }
    }
    if doc.text().len_lines() > height {
        app.view.minimap.draw(buf, doc, row);
        let total = doc.text().len_lines();
        let top = doc.top * height / total;
        let size = (height * height / total).max(1);
        for n in 0..height {
            let color = if (top..top + size).contains(&n) {
                FAINT
            } else {
                INPUT
            };
            put(buf, w - 1, start + n, 1, "▐", fg(color));
        }
        for d in issues {
            let y = start + d.start.row.min(total - 1) * height / total;
            put(buf, w - 1, y, 1, "▐", fg(severity(d.severity)));
        }
    }
    if app.dialog.is_some() {
        overlay::dialog(frame, app, w, h);
    } else if !app.focus
        && !welcome
        && (doc.top..doc.top + height).contains(&row)
        && col >= doc.left
        && text_x + col - doc.left < right
    {
        let (x, y) = (text_x + col - doc.left, row - doc.top + start);
        if let Some(popup) = &app.popup {
            app.view.choices = overlay::assist(frame, popup, x, y, w, h, app.appearance.icons);
        }
        frame.set_cursor_position((x as u16, y as u16));
    }
    theme.apply(frame.buffer_mut());
}
