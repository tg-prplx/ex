//! Terminal input: keyboard layouts, and pastes that arrive as key presses.
use crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use std::{collections::VecDeque, io, time::Duration};

const COMMAND: KeyModifiers = KeyModifiers::CONTROL
    .union(KeyModifiers::ALT)
    .union(KeyModifiers::SUPER);

/// The US key in the same position as a letter of the Russian layout.
pub fn latin(c: char) -> char {
    const RUSSIAN: &str = "йцукенгшщзхъфывапролджэячсмитьбюёі";
    const US: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,.`s";
    let lower = c.to_lowercase().next().unwrap_or(c);
    match RUSSIAN.chars().zip(US.chars()).find(|(r, _)| *r == lower) {
        Some((_, us)) if c == lower => us,
        Some((_, us)) => us.to_ascii_uppercase(),
        None => c,
    }
}

/// Shortcuts use Latin letters whatever the layout. On Windows AltGr is
/// reported as Ctrl+Alt, and the character it produced is ordinary text.
pub fn normalize(mut k: KeyEvent, windows: bool) -> KeyEvent {
    let KeyCode::Char(c) = k.code else { return k };
    if !k.modifiers.intersects(COMMAND) {
        return k;
    }
    let mut key = latin(c);
    let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
    if windows
        && k.modifiers.contains(alt_gr)
        && key == c
        && !(c.is_ascii_alphanumeric() || c.is_whitespace() || c.is_control())
    {
        k.modifiers -= alt_gr;
        return k;
    }
    // Caps Lock must not change a shortcut.
    if !k.modifiers.contains(KeyModifiers::SHIFT) {
        key = key.to_ascii_lowercase();
    }
    k.code = KeyCode::Char(key);
    k
}

fn typed(event: &Event) -> Option<char> {
    let Event::Key(k) = event else { return None };
    let k = normalize(*k, true);
    match k.code {
        _ if k.kind == KeyEventKind::Release || k.modifiers.intersects(COMMAND) => None,
        KeyCode::Char(c) => (!c.is_control()).then_some(c),
        KeyCode::Enter if k.modifiers.is_empty() => Some('\n'),
        KeyCode::Tab if k.modifiers.is_empty() => Some('\t'),
        _ => None,
    }
}

/// Whether keys that were all waiting at once must have been pasted. Held keys
/// and a few letters typed during a slow frame are not a paste.
fn pasted(text: &str) -> bool {
    let mut chars = text.chars();
    let first = chars.next();
    let varied = chars.any(|c| Some(c) != first);
    text.trim().contains('\n') || (varied && !text.trim().is_empty() && text.chars().count() >= 16)
}

/// Turns queued events into one paste if they are one. `events` holds typed
/// keys, optionally followed by the other event that ended the burst.
fn coalesce(events: Vec<Event>) -> VecDeque<Event> {
    let text: String = events.iter().map_while(typed).collect();
    if !pasted(&text) {
        return events.into();
    }
    let rest = events.into_iter().skip(text.chars().count());
    std::iter::once(Event::Paste(text)).chain(rest).collect()
}

/// crossterm never reports `Event::Paste` on Windows: the terminal types it.
#[derive(Default)]
pub struct Reader {
    pending: VecDeque<Event>,
}
impl Reader {
    pub fn poll(&self, timeout: Duration) -> io::Result<bool> {
        Ok(!self.pending.is_empty() || event::poll(timeout)?)
    }
    pub fn read(&mut self) -> io::Result<Event> {
        if let Some(event) = self.pending.pop_front() {
            return Ok(event);
        }
        let first = event::read()?;
        if !cfg!(windows) || typed(&first).is_none() {
            return Ok(first);
        }
        let mut events = vec![first];
        while queued(events.len())? {
            let event = event::read()?;
            // The main loop ignores these, and they come between pasted keys.
            let noise = match &event {
                Event::Key(k) => k.kind == KeyEventKind::Release,
                Event::Mouse(m) => m.kind == MouseEventKind::Moved,
                Event::FocusGained | Event::FocusLost => true,
                _ => false,
            };
            if noise {
                continue;
            }
            let end = typed(&event).is_none();
            events.push(event);
            if end {
                break;
            }
        }
        self.pending = coalesce(events);
        Ok(self.pending.pop_front().unwrap())
    }
}

fn queued(burst: usize) -> io::Result<bool> {
    // A zero timeout gives up after one silent record, such as Shift alone.
    for _ in 0..4 {
        if event::poll(Duration::ZERO)? {
            return Ok(true);
        }
    }
    // Nobody types three keys at once; wait for the rest of a long paste.
    Ok(burst >= 3 && event::poll(Duration::from_millis(5))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyModifiers as M;

    fn key(c: char, modifiers: M) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), modifiers)
    }
    fn keys(text: &str) -> Vec<Event> {
        text.chars()
            .map(|c| {
                Event::Key(match c {
                    '\n' => KeyEvent::new(KeyCode::Enter, M::NONE),
                    '\t' => KeyEvent::new(KeyCode::Tab, M::NONE),
                    c if c.is_uppercase() => key(c, M::SHIFT),
                    c => key(c, M::NONE),
                })
            })
            .collect()
    }

    #[test]
    fn shortcuts_follow_the_physical_key() {
        let shift = M::CONTROL | M::SHIFT;
        for (from, modifiers, to) in [
            ('с', M::CONTROL, 'c'),
            ('С', M::CONTROL, 'c'),
            ('Я', shift, 'Z'),
            ('я', shift, 'z'),
            ('и', M::ALT, 'b'),
            ('ы', M::SUPER, 's'),
            ('K', M::CONTROL, 'k'),
            ('/', M::CONTROL, '/'),
        ] {
            for windows in [false, true] {
                assert_eq!(
                    normalize(key(from, modifiers), windows),
                    key(to, modifiers),
                    "{from}"
                );
            }
        }
        for text in [key('с', M::NONE), key('С', M::SHIFT)] {
            assert_eq!(normalize(text, true), text);
        }
        let all: String = "йцукенгшщзфывапролдячсмить".chars().map(latin).collect();
        assert_eq!(all, "qwertyuiopasdfghjklzxcvbnm");
    }

    #[test]
    fn alt_gr_types_text_on_windows_only() {
        let alt_gr = M::CONTROL | M::ALT;
        for c in ['@', '{', '\\', '€', 'ą'] {
            assert_eq!(normalize(key(c, alt_gr), true), key(c, M::NONE));
            assert_eq!(normalize(key(c, alt_gr), false), key(c, alt_gr));
        }
        assert_eq!(
            normalize(key('Ą', alt_gr | M::SHIFT), true),
            key('Ą', M::SHIFT)
        );
        assert_eq!(normalize(key('s', alt_gr), true), key('s', alt_gr));
        assert_eq!(normalize(key('ы', alt_gr), true), key('s', alt_gr));
    }

    #[test]
    fn only_bursts_that_cannot_be_typing_become_a_paste() {
        for text in ["if (x) {\n\tУра();\n}\n", "a\nb", "foo(bar, \"baz\")[0]"] {
            assert_eq!(coalesce(keys(text)), [Event::Paste(text.into())], "{text}");
        }
        let held = ["x".repeat(40), "\n".repeat(40), "\t".repeat(40)];
        for text in ["a", "word", "end\n", "\nx", "{\n\n"]
            .into_iter()
            .chain(held.iter().map(String::as_str))
        {
            assert_eq!(coalesce(keys(text)), keys(text), "{text}");
        }
    }

    #[test]
    fn the_event_that_ends_a_burst_is_kept() {
        let end = Event::Key(key('s', M::CONTROL));
        for (text, expected) in [
            ("ab", keys("ab")),
            ("a\nb", vec![Event::Paste("a\nb".into())]),
        ] {
            let mut events = keys(text);
            events.push(end.clone());
            let mut expected = expected;
            expected.push(end.clone());
            assert_eq!(coalesce(events), expected);
        }
        let mut events = vec![Event::Key(key('{', M::CONTROL | M::ALT))];
        events.extend(keys("\n}"));
        assert_eq!(coalesce(events), [Event::Paste("{\n}".into())]);
    }
}
