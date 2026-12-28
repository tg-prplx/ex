use crate::document::{Document, Matcher, Options, resolve};
use std::{fs, io};

#[test]
fn single_letter_answers_follow_the_physical_key() {
    use crate::app::App;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new(dir.path().into(), vec![], false).unwrap();
    let mut press = |c, modifiers| app.key(KeyEvent::new(KeyCode::Char(c), modifiers)).unwrap();
    press('ы', KeyModifiers::NONE);
    press('ц', KeyModifiers::CONTROL);
    press('в', KeyModifiers::NONE);
    assert!(app.dialog.is_none());
    assert_eq!(app.doc().text(), "");
}

fn literal(query: &str) -> Matcher {
    Matcher::new(query, Options::default()).unwrap()
}

#[test]
fn graphemes_tabs_and_crlf_are_single_steps() {
    let mut doc = Document::default();
    doc.insert("ю\t界e\u{301}\r\nя");
    doc.goto(0, false);
    for (pos, col) in [(1, 1), (2, 4), (3, 6), (5, 7), (7, 0), (8, 1)] {
        doc.horizontal(true, false, false);
        assert_eq!((doc.pos(), doc.col()), (pos, col));
        assert_eq!(doc.at(doc.row(), col), pos);
    }
    doc.delete(false, false);
    doc.delete(false, false);
    doc.delete(false, false);
    assert_eq!(doc.text(), "ю\t界");
    doc.history(false);
    assert_eq!(doc.text(), "ю\t界e\u{301}\r\nя");
}

#[test]
fn backspace_only_removes_the_just_inserted_pair() {
    let mut doc = Document::default();
    doc.type_char('(', true);
    doc.delete(false, false);
    assert_eq!(doc.text(), "");
    doc.history(false);
    assert_eq!(doc.text(), "()");
    doc.delete(false, false);
    assert_eq!(doc.text(), ")");
}

#[test]
fn undo_restores_selection_after_typing_over_match() {
    let mut doc = Document::default();
    doc.insert("let answer = 42;");
    assert!(doc.find(&literal("answer"), false).is_some());
    for c in "value".chars() {
        doc.type_char(c, true);
    }
    doc.history(false);
    assert_eq!(doc.text(), "let answer = 42;");
    assert_eq!(doc.selection(), 4..10);
    doc.history(true);
    assert_eq!(doc.text(), "let value = 42;");
}

#[test]
fn saved_revision_survives_undo_and_branching() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("draft");
    let mut doc = Document::open(path.clone()).unwrap();
    for c in "текст".chars() {
        doc.type_char(c, false);
    }
    doc.save(path.clone(), false).unwrap();
    doc.type_char('!', false);
    doc.history(false);
    assert!(!doc.dirty());
    doc.history(false);
    assert!(doc.dirty());
    assert_eq!(doc.text(), "");
    doc.type_char('x', false);
    doc.history(true);
    assert!(doc.dirty());
    assert_eq!(doc.text(), "x");
    assert_eq!(fs::read_to_string(path).unwrap(), "текст");
}

#[test]
fn external_changes_are_not_silently_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file");
    fs::write(&path, "one\r\ntwo").unwrap();
    // Creating symlinks on Windows needs a privilege.
    #[cfg(unix)]
    let link = {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        link
    };
    #[cfg(not(unix))]
    let link = path.clone();
    let target = resolve(&link).unwrap();
    let mut doc = Document::open(target.clone()).unwrap();
    doc.goto(doc.len(), false);
    doc.newline();
    doc.paste("three\nfour");
    fs::write(&path, "external change").unwrap();
    assert_eq!(
        doc.save(target.clone(), false).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(doc.dirty());
    assert_eq!(fs::read_to_string(&link).unwrap(), "external change");
    doc.save(target, true).unwrap();
    assert_eq!(link.is_symlink(), cfg!(unix));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "one\r\ntwo\r\nthree\r\nfour"
    );
}

#[test]
fn search_wraps_and_bulk_replace_is_one_undo() {
    let mut doc = Document::default();
    let prefix = "a".repeat(1800);
    let text = format!("{prefix}абабабв абабв");
    doc.insert(&text);
    assert!(doc.find(&literal("абабв"), false).is_some());
    assert_eq!(doc.selection(), 1802..1807);
    assert!(doc.find(&literal("абабв"), true).is_some());
    assert_eq!(doc.selection(), 1808..1813);
    assert_eq!(doc.replace_all(&literal("абабв"), "ю"), 2);
    assert_eq!(doc.text().slice(1800..), "абю ю");
    doc.history(false);
    assert_eq!(doc.text(), text.as_str());
}

#[test]
fn line_edits_preserve_unterminated_last_line() {
    let mut doc = Document::default();
    doc.insert("one\r\n  два");
    doc.move_lines(false);
    assert_eq!(doc.text(), "  два\r\none");
    assert_eq!(doc.pos(), 5);
    doc.comment("//");
    assert_eq!(doc.text(), "  // два\r\none");
    doc.comment("//");
    doc.move_lines(true);
    assert_eq!(doc.text(), "one\r\n  два");
    assert_eq!(doc.pos(), doc.len());
}

#[test]
fn indentation_of_complete_selected_lines_excludes_next_line() {
    let mut doc = Document::default();
    doc.insert("a\nb\nc");
    doc.select(0..4);
    doc.indent(false);
    assert_eq!(doc.text(), "    a\n    b\nc");
    doc.indent(true);
    assert_eq!(doc.text(), "a\nb\nc");
    assert_eq!(doc.selection(), 0..4);
}
