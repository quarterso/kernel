use quarter_code::{Buffer, Indent, Pos, Selection};

fn end(text: &str) -> Pos {
    Pos::new(text.matches('\n').count(), text.len() - text.rfind('\n').map_or(0, |n| n + 1))
}

/// A buffer from text with its cursors drawn in: `|` is a cursor and `«text»` a selection. The cursor of a selection
/// is at the `»`, so `»text«` is one that was made backwards.
pub fn ed(marked: &str) -> Buffer {
    let (mut text, mut selections, mut open) = (String::new(), Vec::new(), None);
    for c in marked.chars() {
        let here = end(&text);
        match (c, open) {
            ('|', _) => selections.push(Selection::cursor(here)),
            ('«' | '»', None) => open = Some(here),
            ('»', Some(anchor)) => (selections.push(Selection::new(anchor, here)), open = None).1,
            ('«', Some(head)) => (selections.push(Selection::new(here, head)), open = None).1,
            (c, _) => text.push(c),
        }
    }
    let mut b = Buffer::new(&text);
    if !b.indent.tabs {
        // Four columns, whatever the few lines of a test look like.
        b.indent = Indent::default();
    }
    b.set_selections(&selections);
    b
}

/// The way back: the text of a buffer with its cursors drawn in.
pub fn show(b: &Buffer) -> String {
    let mut marks = Vec::new();
    for s in b.selections() {
        if s.is_empty() {
            marks.push((s.head, '|'));
        } else {
            marks.extend([(s.anchor, '«'), (s.head, '»')]);
        }
    }
    let mut lines: Vec<String> = (0..b.line_count()).map(|l| b.line(l).into_owned()).collect();
    marks.sort();
    for (p, c) in marks.into_iter().rev() {
        lines[p.line].insert(p.col, c);
    }
    lines.join("\n")
}

/// Runs an edit on marked text and gives marked text back. It also checks that undo and redo lead to the same places.
pub fn after(marked: &str, edit: impl FnOnce(&mut Buffer)) -> String {
    let mut b = ed(marked);
    let (text, cursors) = (b.text(), show(&b));
    edit(&mut b);
    let result = show(&b);
    if b.text() != text {
        while b.undo() {}
        assert_eq!(show(&b), cursors, "undo");
        assert!(!b.is_dirty());
        while b.redo() {}
        assert_eq!(show(&b), result, "redo");
        assert!(b.is_dirty());
    }
    result
}
