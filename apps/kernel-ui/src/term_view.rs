//! Draws a terminal session and sends it keys. The session itself (the program, the screen, the colours
//! it asked for) lives in `quarter-term`.

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId, EventEmitter, FocusHandle,
    Focusable, FontStyle, FontWeight, GlobalElementId, Hsla, InputHandler, InspectorElementId, KeyDownEvent, LayoutId, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollEvent, ShapedLine, StrikethroughStyle, Style, TextRun,
    UTF16Selection, UnderlineStyle, WeakEntity, Window, div, fill, font, point, prelude::*, px, relative, rgb, size,
};
use std::ops::Range;
use quarter_shell::theme::Theme;
use quarter_term::{Cell, Color, CursorShape, Key, KeyPress, LinkTarget, Screen, SelectionKind, TermConfig, TermEvent, Terminal};

use quarter_kit::{code_line, code_size};
use quarter_kit::c;
use quarter_kit::input::{Input, InputEvent};

const PAD: f32 = 10.;
/// How often the screen moves on while a selection is pulled past its edge.
const PULL: std::time::Duration = std::time::Duration::from_millis(40);

pub enum TermViewEvent {
    Title,
    Exited,
    /// A path the person clicked, with a line and column when it had them.
    Open(LinkTarget),
}

pub struct TermView {
    pub focus: FocusHandle,
    pub title: String,
    pub exited: Option<Option<i32>>,
    pub theme: Theme,
    term: Option<Terminal>,
    error: Option<String>,
    bounds: Option<Bounds<Pixels>>,
    cell: f32,
    grid: (u16, u16),
    selecting: bool,
    /// The cell of the last press, until the pointer leaves it: a click that shakes a little marks nothing.
    pressed: Option<(usize, usize)>,
    /// The pointer is past the edge while it selects: how many lines up (or down, below 0) each step goes, and the cell to mark to.
    pull: Option<(i32, (usize, usize))>,
    pulling: bool,
    wheel: f32,
    find: Option<Find>,
    /// What an input method is still putting together, shown at the cursor until it is typed.
    composing: Option<String>,
    /// Takes the letters of AltGr while this terminal has the keyboard.
    _altgr: gpui::Subscription,
}

/// Find in what the program printed. The newest hit comes first, and Enter goes up to older ones.
struct Find {
    query: gpui::Entity<Input>,
    hits: usize,
    at: usize,
}

impl EventEmitter<TermViewEvent> for TermView {}

/// What a test needs to press the screen where a person would.
#[cfg(test)]
impl TermView {
    /// Every link the screen shows now: its row, its columns and where it leads.
    pub fn links_on_screen(&self) -> Vec<(usize, std::ops::Range<usize>, LinkTarget)> {
        let Some(t) = &self.term else { return vec![] };
        (0..self.grid.1 as usize).flat_map(|row| t.links(row).into_iter().map(move |l| (row, l.range, l.target))).collect()
    }

    /// What the screen says now, a line for each row.
    pub fn screen_text(&self) -> String {
        let Some(t) = &self.term else { return String::new() };
        t.snapshot().cells.iter().map(|r| r.iter().map(|c| c.text).collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.as_ref()?.selected_text().filter(|s| !s.is_empty())
    }

    /// The characters that are drawn as marked.
    pub fn highlighted(&self) -> String {
        let Some(t) = &self.term else { return String::new() };
        t.snapshot().cells.iter().flatten().filter(|c| c.selected).map(|c| c.text).collect()
    }

    /// The middle of a cell of the screen, in the window, once the screen has been drawn.
    pub fn cell_center(&self, row: usize, col: usize) -> Option<Point<Pixels>> {
        let b = self.bounds?;
        Some(point(b.left() + px(PAD + (col as f32 + 0.5) * self.cell), b.top() + px(PAD + (row as f32 + 0.5) * code_line())))
    }
}

impl Focusable for TermView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The key as the session names it. `None` is a key on its own that types nothing, such as Shift.
fn key_of(key: &str, typed: Option<&str>, chord: bool) -> Option<Key> {
    Some(match key {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "insert" => Key::Insert,
        "delete" => Key::Delete,
        "space" => Key::Char(' '),
        _ => {
            if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse().ok()) {
                return Some(Key::F(n));
            }
            // With Ctrl or Alt held the character of the key counts, not what the layout would type.
            let text = if chord { key } else { typed.unwrap_or(key) };
            let mut ch = text.chars();
            match (ch.next(), ch.next()) {
                (Some(one), None) => Key::Char(one),
                _ => return None,
            }
        }
    })
}

/// What AltGr typed, when it made a letter. Windows reports AltGr as Ctrl and Alt held together, and gives what it made as the
/// key's character: `@` on a German keyboard is the key `q` with Ctrl and Alt and the character `@`. A real Ctrl+Alt and a
/// letter makes no character there, so it stays a command. This is the rule of Windows only: a Mac gives a space as the
/// character of Ctrl+Option+Space, and Linux gives the letter of the layout with Ctrl+Alt (`с` for Ctrl+Alt+S on a Russian
/// layout). So the terminal asks it only on Windows, see `altgr_is_ctrl_alt`.
pub(crate) fn altgr_text(k: &gpui::Keystroke) -> Option<&str> {
    let m = k.modifiers;
    if !(m.control && m.alt) || m.platform || m.function {
        return None;
    }
    k.key_char.as_deref().filter(|t| !t.is_empty() && *t != k.key && !t.chars().any(char::is_control))
}

thread_local! {
    /// Whether Ctrl and Alt with a character is AltGr: on Windows, and in a test that turns it on.
    static ALTGR_IS_CTRL_ALT: std::cell::Cell<bool> = const { std::cell::Cell::new(cfg!(windows)) };
}

fn altgr_is_ctrl_alt() -> bool {
    ALTGR_IS_CTRL_ALT.with(std::cell::Cell::get)
}

/// The tests of other systems use this to check the rule of Windows on keys built as Windows gives them.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn altgr_as_on_windows(on: bool) {
    ALTGR_IS_CTRL_ALT.with(|a| a.set(on));
}

/// The sign that a layout types only with AltGr or Option, such as `@` and `[` on a German keyboard. Windows says AltGr
/// as Ctrl and Alt. On a Mac only an ASCII sign and the euro count: on a US keyboard Option and a letter give signs
/// such as `∫`, and there Option with a letter is Alt, which a shell uses to move by words.
fn layout_sign(key: &str, typed: Option<&str>, m: Modifiers, windows: bool, mac: bool) -> Option<char> {
    let mut chars = typed?.chars();
    let (Some(sign), None) = (chars.next(), chars.next()) else { return None };
    // What is the key itself, only larger, is no sign of the layout.
    if sign.is_control() || sign.is_whitespace() || sign.to_lowercase().eq(key.chars().flat_map(char::to_lowercase)) {
        return None;
    }
    let altgr = windows && m.control && m.alt;
    let option = mac && m.alt && !m.control && (sign.is_ascii_punctuation() || sign == '€');
    (altgr || option).then_some(sign)
}

/// The press that is sent to the program for one key of the window. `windows` and `mac` say which computer this is.
fn press_of(key: &str, typed: Option<&str>, m: Modifiers, windows: bool, mac: bool) -> Option<KeyPress> {
    if let Some(sign) = layout_sign(key, typed, m, windows, mac) {
        // Ctrl and Alt were used up to type it.
        return Some(KeyPress { shift: m.shift, command: m.platform, ..KeyPress::new(Key::Char(sign)) });
    }
    let key = key_of(key, typed, m.control || m.alt)?;
    Some(KeyPress { key, shift: m.shift, ctrl: m.control, alt: m.alt, command: m.platform })
}

thread_local! {
    /// Whether plain text comes to the terminal as text, not read off the key: on a Mac, and in a test that turns it on.
    /// gpui names a key on a Mac from its key code. Dictation, text expanders and automation send text of their own with the
    /// code of `a`, so "echo" arrived as "aaaa".
    static TEXT_BY_INPUT: std::cell::Cell<bool> = const { std::cell::Cell::new(cfg!(target_os = "macos")) };
}

fn text_by_input() -> bool {
    TEXT_BY_INPUT.with(std::cell::Cell::get)
}

#[cfg(all(test, unix))]
pub(crate) fn text_as_on_a_mac() {
    TEXT_BY_INPUT.with(|t| t.set(true));
}

/// What the system types into the terminal.
struct Typed(gpui::Entity<TermView>);

impl InputHandler for Typed {
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut App) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.0.read(cx).composing.as_ref().map(|s| 0..s.encode_utf16().count())
    }

    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut App) -> Option<String> {
        None
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut App) {
        self.0.update(cx, |v, cx| v.typed(text, cx));
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut App) {
        self.0.update(cx, |v, cx| {
            v.composing = Some(text.to_string()).filter(|t| !t.is_empty());
            cx.notify();
        });
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        self.0.update(cx, |v, cx| {
            v.composing = None;
            cx.notify();
        });
    }

    /// Where the cursor is, so that the list of an input method opens beside it.
    fn bounds_for_range(&mut self, _: Range<usize>, _: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        let v = self.0.read(cx);
        let (b, k) = (v.bounds?, v.term.as_ref()?.snapshot().cursor?);
        let at = point(b.left() + px(PAD + k.col as f32 * v.cell), b.top() + px(PAD + k.row as f32 * code_line()));
        Some(Bounds::new(at, size(px(v.cell), px(code_line()))))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }

    /// A key that is held repeats, as in every terminal, and opens no list of accents.
    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }
}

impl TermView {
    /// Text that the system typed. More than plain letters, such as dictated lines, goes in as a paste does, so that a line
    /// end runs nothing in a shell that knows pastes.
    pub(crate) fn typed(&mut self, text: &str, cx: &mut Context<Self>) {
        self.composing = None;
        if text.chars().any(char::is_control) {
            self.paste(text);
        } else {
            self.type_text(text, cx);
        }
        cx.notify();
    }

    pub fn new(title: &str, config: TermConfig, theme: Theme, cx: &mut Context<Self>) -> Self {
        // The session's thread only sends a short message; everything is drawn and changed on this one.
        let (send, recv) = async_channel::unbounded::<TermEvent>();
        let spawned = Terminal::spawn(config, move |e| {
            let _ = send.try_send(e);
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx| {
            while let Ok(e) = recv.recv().await {
                if this.update(cx, |v, cx| v.event(e, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let (term, error) = match spawned {
            Ok(t) => (Some(t), None),
            Err(e) => (None, Some(e)),
        };
        let focus = cx.focus_handle();
        // GPUI tries the keys of commands before a key reaches the terminal, so a letter of AltGr is caught before them, or
        // AltGr+S on a Polish keyboard (ś) would save all. A text field has no need of this: there GPUI itself lets the letter
        // win when Windows says a character was made. A terminal that is not on screen (Problems in its place) gets no
        // plain keys, so AltGr does not reach it either.
        let (me, here) = (cx.weak_entity(), focus.clone());
        let altgr = cx.intercept_keystrokes(move |e, window, cx| {
            if !altgr_is_ctrl_alt() || !here.is_focused(window) || !here.is_rendered(window) {
                return;
            }
            let Some(text) = altgr_text(&e.keystroke) else { return };
            if me.update(cx, |v, cx| v.type_text(text, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        TermView {
            _altgr: altgr,
            focus,
            title: title.into(),
            exited: None,
            theme,
            term,
            error,
            bounds: None,
            cell: 7.8,
            grid: (80, 24),
            selecting: false,
            pressed: None,
            pull: None,
            pulling: false,
            wheel: 0.,
            find: None,
            composing: None,
        }
    }

    fn event(&mut self, e: TermEvent, cx: &mut Context<Self>) {
        match e {
            TermEvent::Changed | TermEvent::Bell => {}
            TermEvent::Title(t) => {
                if !t.trim().is_empty() {
                    self.title = t;
                }
                cx.emit(TermViewEvent::Title);
            }
            TermEvent::Exited(code) => {
                self.exited = Some(code);
                cx.emit(TermViewEvent::Exited);
            }
            TermEvent::Clipboard(t) => cx.write_to_clipboard(ClipboardItem::new_string(t)),
        }
        cx.notify();
    }

    /// Puts text in the program's input as if it was pasted. Nothing is sent by it.
    pub fn paste(&self, text: &str) {
        if let Some(t) = &self.term {
            t.paste(text);
        }
    }

    /// Copies what is selected, and then nothing is. False when nothing is selected.
    pub fn copy_selected(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(t) = &mut self.term else { return false };
        let Some(s) = t.selected_text().filter(|s| !s.is_empty()) else { return false };
        cx.write_to_clipboard(ClipboardItem::new_string(s));
        t.selection_clear();
        cx.notify();
        true
    }

    /// Text as it was typed, with no Ctrl or Alt: what AltGr made. False when no program runs to take it.
    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let Some(t) = &self.term else { return false };
        for c in text.chars() {
            t.key(&KeyPress::new(Key::Char(c)));
        }
        t.scroll_to_bottom();
        cx.notify();
        true
    }

    /// Pastes what was copied last.
    pub fn paste_clipboard(&self, cx: &mut Context<Self>) {
        if let Some(s) = cx.read_from_clipboard().and_then(|i| i.text()) {
            self.paste(&s);
            cx.notify();
        }
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.term.as_ref().and_then(|t| t.selected_text()).filter(|s| !s.trim().is_empty() && !s.contains('\n'));
        if self.find.is_none() {
            let query = cx.new(|cx| Input::new("Find in this terminal", self.theme.clone(), cx));
            cx.subscribe_in(&query, window, |v, _, e, window, cx| match e {
                InputEvent::Changed => v.look(None, cx),
                InputEvent::Enter { shift: false } | InputEvent::Up => v.look(Some(false), cx),
                InputEvent::Enter { shift: true } | InputEvent::Down => v.look(Some(true), cx),
                InputEvent::Escape => v.close_find(window, cx),
            })
            .detach();
            self.find = Some(Find { query, hits: 0, at: 0 });
        }
        let Some(q) = self.find.as_ref().map(|f| f.query.clone()) else { return };
        if let Some(t) = picked {
            q.update(cx, |i, cx| i.set(&t, cx));
        }
        window.focus(&q.read(cx).focus.clone(), cx);
        self.look(None, cx);
    }

    /// The hit stays selected, so the copy key has it.
    fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Searches again, as new output moves the lines, and shows the newest hit, or the next one down or up.
    fn look(&mut self, down: Option<bool>, cx: &mut Context<Self>) {
        let (Some(f), Some(t)) = (&mut self.find, &self.term) else { return };
        let hits = t.search(f.query.read(cx).text());
        let n = hits.len();
        f.at = match down {
            _ if n == 0 => 0,
            None => n - 1,
            Some(true) => (f.at + 1) % n,
            Some(false) => (f.at.min(n) + n - 1) % n,
        };
        f.hits = n;
        match hits.get(f.at) {
            Some(m) => t.select_match(m),
            None => t.selection_clear(),
        }
        cx.notify();
    }

    fn find_bar(&self, cx: &Context<Self>) -> Option<gpui::Div> {
        let (t, f) = (&self.theme, self.find.as_ref()?);
        let count = match f.hits {
            0 if f.query.read(cx).text().is_empty() => String::new(),
            0 => "No results".into(),
            n if n >= quarter_term::MAX_MATCHES => format!("{} of {n} or more", f.at + 1),
            n => format!("{} of {n}", f.at + 1),
        };
        let go = |id: &'static str, name: &'static str, tip: &'static str, down: bool| quarter_kit::icon_button(t, id, name, tip, false, cx.listener(move |v, _, _, cx| v.look(Some(down), cx)));
        Some(
            div().absolute().top(px(6.)).right(px(16.)).p_1p5().flex().items_center().gap_1().rounded_xl().shadow_lg().bg(c(t.surface_overlay)).occlude()
                .child(div().flex().items_center().w(px(220.)).h(px(28.)).px_2().rounded_md().bg(c(t.field)).child(f.query.clone()))
                .child(div().w(px(92.)).text_size(px(12.)).text_color(c(t.ink_3)).child(count))
                .child(go("term-find-up", "chevron-up", "Older  Enter", false))
                .child(go("term-find-down", "chevron-down", "Newer  Shift+Enter", true))
                .child(quarter_kit::icon_button(t, "term-find-close", "x", "Close  Esc", false, cx.listener(|v, _, window, cx| v.close_find(window, cx)))),
        )
    }

    pub fn is_running(&self) -> bool {
        self.term.is_some() && self.exited.is_none()
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        // What is typed in the box of Find is not for the program.
        if self.term.is_none() || !self.focus.is_focused(window) {
            return;
        }
        let mac = cfg!(target_os = "macos");
        let copy = if mac { m.platform && k.key == "c" } else { m.control && ((m.shift && k.key == "c") || (!m.shift && !m.alt && k.key == "insert")) };
        let paste = if mac { m.platform && k.key == "v" } else { (m.control && !m.alt && k.key == "v") || (m.shift && !m.control && !m.alt && k.key == "insert") };
        // Ctrl+C copies when text is selected, and interrupts the program when none is.
        let plain_c = !mac && m.control && !m.shift && !m.alt && k.key == "c";
        if copy || (plain_c && self.copy_selected(cx)) {
            if copy {
                self.copy_selected(cx);
            }
        } else if paste {
            self.paste_clipboard(cx);
        } else if m.platform {
            return;
        } else {
            // Shift with Page Up and Page Down looks back, as in every terminal, and with Ctrl too, as in the one of Windows.
            // There Ctrl+Shift with Home and End goes to the top and the end.
            if m.shift && m.control && !m.alt && matches!(k.key.as_str(), "home" | "end") {
                if let Some(t) = &self.term {
                    t.scroll_history(if k.key == "home" { i32::MAX } else { -i32::MAX });
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if m.shift && !m.alt && matches!(k.key.as_str(), "pageup" | "pagedown") {
                let page = i32::from(self.grid.1.saturating_sub(1).max(1));
                if let Some(t) = &self.term {
                    t.scroll_history(if k.key == "pageup" { page } else { -page });
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            let Some(press) = press_of(&k.key, k.key_char.as_deref(), m, cfg!(windows), mac) else { return };
            // Left alone, the system types it, see `Typed`. It knows the text, and the key may not.
            if text_by_input() && matches!(press.key, Key::Char(_)) && !(m.control || m.alt || m.function) {
                return;
            }
            let Some(t) = &mut self.term else { return };
            if !t.key(&press) {
                return;
            }
            t.scroll_to_bottom();
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn at(&self, p: Point<Pixels>) -> (usize, usize) {
        let Some(b) = self.bounds else { return (0, 0) };
        let row = ((f32::from(p.y - b.top()) - PAD) / code_line()).max(0.) as usize;
        let col = ((f32::from(p.x - b.left()) - PAD) / self.cell).max(0.) as usize;
        (row.min(self.grid.1.saturating_sub(1) as usize), col.min(self.grid.0.saturating_sub(1) as usize))
    }

    fn down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let (row, col) = self.at(e.position);
        let Some(t) = &mut self.term else { return };
        if e.modifiers.control || e.modifiers.platform {
            if let Some(l) = t.links(row).into_iter().find(|l| l.range.contains(&col)) {
                cx.emit(TermViewEvent::Open(l.target));
                return;
            }
        }
        // Shift+click takes the selection on to here, from where the last press was.
        if e.modifiers.shift && e.click_count == 1 {
            t.selection_update(row, col);
            (self.selecting, self.pressed) = (true, None);
            cx.notify();
            return;
        }
        t.selection_clear();
        let kind = match e.click_count {
            2 => SelectionKind::Word,
            3 => SelectionKind::Line,
            _ if e.modifiers.alt => SelectionKind::Block,
            _ => SelectionKind::Simple,
        };
        t.selection_start(row, col, kind);
        (self.selecting, self.pressed) = (true, Some((row, col)));
        cx.notify();
    }

    /// The pointer moved, anywhere in the window: a selection goes on when it is pulled out of the terminal.
    fn drag(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        // The button came up where nobody saw it, such as over another window.
        if e.pressed_button != Some(MouseButton::Left) {
            return self.let_go();
        }
        let at = self.at(e.position);
        let (Some(t), Some(b)) = (&self.term, self.bounds) else { return };
        if self.pressed.is_none_or(|p| p != at) {
            self.pressed = None;
            t.selection_update(at.0, at.1);
        }
        // Past the edge the screen moves, faster the farther away the hand is.
        let (above, below) = (f32::from(b.top() - e.position.y), f32::from(e.position.y - b.bottom()));
        let step = |far: f32| (1. + far / (2. * code_line())).min(10.) as i32;
        self.pull = if above > 0. { Some((step(above), at)) } else if below > 0. { Some((-step(below), at)) } else { None };
        if self.pull.is_some() && !self.pulling {
            self.pulling = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(PULL).await;
                    if !this.update(cx, |v, cx| v.pulled(cx)).unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// One step of a selection that is held past the edge. False when it is over.
    fn pulled(&mut self, cx: &mut Context<Self>) -> bool {
        let (Some((lines, (row, col))), Some(t)) = (self.pull, &self.term) else {
            self.pulling = false;
            return false;
        };
        self.pressed = None;
        t.scroll_history(lines);
        t.selection_update(row, col);
        cx.notify();
        true
    }

    fn let_go(&mut self) {
        (self.selecting, self.pressed, self.pull) = (false, None, None);
    }

    /// A right click copies what is marked, and pastes when nothing is, as in the terminals of Windows. On a Mac it only copies.
    fn right(&mut self, _: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if !self.copy_selected(cx) && !cfg!(target_os = "macos") {
            self.paste_clipboard(cx);
        }
        cx.stop_propagation();
    }

    fn scroll(&mut self, e: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.wheel += f32::from(e.delta.pixel_delta(px(code_line() * 1.5)).y) / code_line();
        let lines = self.wheel.trunc();
        self.wheel -= lines;
        if lines != 0.
            && let Some(t) = &mut self.term
        {
            t.scroll(lines as i32);
            cx.notify();
        }
        cx.stop_propagation();
    }
}

fn color(t: &Theme, x: Color, default: &str) -> Hsla {
    match x {
        Color::Default => c(default),
        Color::Indexed(i @ 0..=15) => quarter_kit::palette::terminal(t, i as usize),
        Color::Indexed(i @ 16..=231) => {
            let n = u32::from(i) - 16;
            let v = |k: u32| if k == 0 { 0 } else { 55 + 40 * k };
            rgb((v(n / 36) << 16) | (v(n / 6 % 6) << 8) | v(n % 6)).into()
        }
        Color::Indexed(i) => {
            let g = 8 + 10 * (u32::from(i) - 232);
            rgb((g << 16) | (g << 8) | g).into()
        }
        Color::Rgb(r, g, b) => rgb((u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)).into(),
    }
}

struct Grid(gpui::Entity<TermView>);

struct Row {
    text: Vec<(usize, ShapedLine)>,
    fills: Vec<(usize, usize, Hsla)>,
}

struct Frame {
    screen: Screen,
    rows: Vec<Row>,
}

fn same_look(a: &Cell, b: &Cell) -> bool {
    (a.fg, a.bg, a.bold, a.italic, a.underline, a.strike, a.dim, a.inverse) == (b.fg, b.bg, b.bold, b.italic, b.underline, b.strike, b.dim, b.inverse)
}

impl Element for Grid {
    type RequestLayoutState = ();
    type PrepaintState = Option<Frame>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Option<Frame> {
        self.0.update(cx, |v, _| {
            let t = v.theme.clone();
            let ts = window.text_system().clone();
            let base = font(t.font_mono);
            let probe = TextRun { len: 1, font: base.clone(), color: c(t.ink), background_color: None, underline: None, strikethrough: None };
            v.cell = f32::from(ts.shape_line("0".into(), px(code_size()), &[probe], None).width);
            v.bounds = Some(b);
            let cols = (((f32::from(b.size.width) - 2. * PAD) / v.cell) as u16).max(10);
            let rows = (((f32::from(b.size.height) - 2. * PAD) / code_line()) as u16).max(3);
            let term = v.term.as_mut()?;
            if v.grid != (cols, rows) {
                v.grid = (cols, rows);
                term.resize(cols, rows, v.cell as u16, code_line() as u16);
            }
            let screen = term.snapshot();
            let rows = screen
                .cells
                .iter()
                .map(|cells| {
                    let mut row = Row { text: vec![], fills: vec![] };
                    let mut at = 0;
                    while at < cells.len() {
                        let first = &cells[at];
                        let mut end = at;
                        let mut text = String::new();
                        while end < cells.len() && same_look(first, &cells[end]) && !(end > at && (cells[end].wide || cells[end - 1].wide_spacer)) {
                            if !cells[end].wide_spacer {
                                text.push(if cells[end].hidden { ' ' } else { cells[end].text });
                                text.push_str(&cells[end].combining);
                            }
                            end += 1;
                        }
                        let (mut fg, mut bg) = (color(&t, first.fg, t.ink), color(&t, first.bg, t.surface));
                        let plain = first.bg == Color::Default && !first.inverse;
                        if first.inverse {
                            std::mem::swap(&mut fg, &mut bg);
                        }
                        if first.dim {
                            fg = fg.opacity(0.65);
                        }
                        if !plain {
                            row.fills.push((at, end, bg));
                        }
                        if !text.trim_end().is_empty() || first.underline {
                            let mut f = base.clone();
                            if first.bold {
                                f.weight = FontWeight::MEDIUM;
                            }
                            if first.italic {
                                f.style = FontStyle::Italic;
                            }
                            let run = TextRun {
                                len: text.len(),
                                font: f,
                                color: fg,
                                background_color: None,
                                underline: first.underline.then(|| UnderlineStyle { thickness: px(1.), color: Some(fg), wavy: false }),
                                strikethrough: first.strike.then(|| StrikethroughStyle { thickness: px(1.), color: Some(fg) }),
                            };
                            // Each cell has the same width, so boxes and columns line up whatever font drew them.
                            let width = (!first.wide).then(|| px(v.cell));
                            row.text.push((at, ts.shape_line(text.into(), px(code_size()), &[run], width)));
                        }
                        at = end;
                    }
                    row
                })
                .collect();
            Some(Frame { screen, rows })
        })
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), f: &mut Option<Frame>, window: &mut Window, cx: &mut App) {
        let Some(f) = f.take() else { return };
        // Of the whole window, and not of this element: a hand that selects goes past the edge.
        let me = self.0.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
            if phase.capture() {
                me.update(cx, |v, cx| v.drag(e, cx));
            }
        });
        let v = self.0.read(cx);
        let (t, cell, focused, live) = (v.theme.clone(), v.cell, v.focus.is_focused(window), v.exited.is_none());
        let (focus, composing) = (v.focus.clone(), v.composing.clone());
        if text_by_input() {
            window.handle_input(&focus, Typed(self.0.clone()), cx);
        }
        let place = |row: usize, col: usize| point(b.left() + px(PAD + col as f32 * cell), b.top() + px(PAD + row as f32 * code_line()));
        window.with_content_mask(Some(ContentMask { bounds: b, ..Default::default() }), |window| {
            for (r, row) in f.rows.iter().enumerate() {
                for (a, z, color) in &row.fills {
                    window.paint_quad(fill(Bounds::new(place(r, *a), size(px((z - a) as f32 * cell + 0.5), px(code_line()))), *color));
                }
            }
            for (r, cells) in f.screen.cells.iter().enumerate() {
                let mut at = 0;
                while at < cells.len() {
                    let end = at + cells[at..].iter().take_while(|x| x.selected).count();
                    if end > at {
                        window.paint_quad(fill(Bounds::new(place(r, at), size(px((end - at) as f32 * cell), px(code_line()))), c(t.action).opacity(0.25)));
                    }
                    at = end + 1;
                }
            }
            if let Some(k) = f.screen.cursor.as_ref().filter(|_| live) {
                let at = place(k.row, k.col);
                let blue = c(t.action);
                let (origin, sz, color) = match k.shape {
                    CursorShape::Block if focused => (at, size(px(cell), px(code_line())), blue.opacity(0.45)),
                    CursorShape::Underline => (point(at.x, at.y + px(code_line() - 2.)), size(px(cell), px(2.)), blue),
                    CursorShape::Beam if focused => (at, size(px(2.), px(code_line())), blue),
                    _ => (at, size(px(cell), px(code_line())), blue.opacity(0.16)),
                };
                window.paint_quad(fill(Bounds::new(origin, sz), color));
            }
            for (r, row) in f.rows.iter().enumerate() {
                for (col, l) in &row.text {
                    l.paint(place(r, *col), px(code_line()), gpui::TextAlign::Left, None, window, cx).ok();
                }
            }
            if let (Some(text), Some(k)) = (composing, &f.screen.cursor) {
                let under = Some(UnderlineStyle { thickness: px(1.), color: Some(c(t.ink)), wavy: false });
                let run = TextRun { len: text.len(), font: font(t.font_mono), color: c(t.ink), background_color: Some(c(t.surface)), underline: under, strikethrough: None };
                let line = window.text_system().shape_line(text.into(), px(code_size()), &[run], None);
                line.paint_background(place(k.row, k.col), px(code_line()), gpui::TextAlign::Left, None, window, cx).ok();
                line.paint(place(k.row, k.col), px(code_line()), gpui::TextAlign::Left, None, window, cx).ok();
            }
        });
    }
}

impl Render for TermView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme.clone();
        let end = match (&self.error, self.exited) {
            (Some(e), _) => Some(format!("This did not start: {e}")),
            (_, Some(Some(0))) => Some("Finished.".to_string()),
            (_, Some(Some(n))) => Some(format!("Ended with code {n}.")),
            (_, Some(None)) => Some("Ended.".to_string()),
            _ => None,
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .size_full()
            .min_h_0()
            .bg(c(t.surface))
            .key_context("terminal")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .relative()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::right))
                    .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, _| v.let_go()))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|v, _, _, _| v.let_go()))
                    .on_scroll(cx.listener(Self::scroll))
                    .child(Grid(cx.entity())),
            )
            .when_some(end, |d, e| d.child(div().flex_none().px_3().py_1p5().text_size(px(12.)).text_color(c(t.ink_3)).child(e)))
            .children(self.find_bar(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_reach_the_program_as_they_were_meant() {
        assert_eq!(key_of("a", Some("A"), false), Some(Key::Char('A')));
        assert_eq!(key_of("c", None, true), Some(Key::Char('c')));
        assert_eq!(key_of("e", Some("\u{e9}"), false), Some(Key::Char('\u{e9}')));
        assert_eq!(key_of("f5", None, false), Some(Key::F(5)));
        assert_eq!(key_of("f", Some("f"), false), Some(Key::Char('f')));
        assert_eq!(key_of("space", Some(" "), false), Some(Key::Char(' ')));
        assert_eq!(key_of("shift", None, false), None);
    }

    /// What gpui says for keys of real layouts. Windows gives AltGr as Ctrl and Alt, the key without them in `key` and
    /// the sign that the layout types in `key_char`. A Mac gives Option the same way. The sign is what must arrive.
    #[test]
    fn a_sign_typed_with_altgr_or_option_arrives() {
        let held = |control: bool, alt: bool| Modifiers { control, alt, ..Modifiers::default() };
        let plain = |c: char| Some(KeyPress::new(Key::Char(c)));
        let (win, mac) = ((true, false), (false, true));
        for (key, typed, m, (w, a), want) in [
            // German keyboard on Windows.
            ("q", "@", held(true, true), win, '@'),
            ("8", "[", held(true, true), win, '['),
            ("9", "]", held(true, true), win, ']'),
            ("7", "{", held(true, true), win, '{'),
            ("0", "}", held(true, true), win, '}'),
            ("<", "|", held(true, true), win, '|'),
            ("ß", "\\", held(true, true), win, '\\'),
            ("e", "€", held(true, true), win, '€'),
            // Polish keyboard on Windows.
            ("a", "ą", held(true, true), win, 'ą'),
            // German keyboard on a Mac.
            ("5", "[", held(false, true), mac, '['),
            ("6", "]", held(false, true), mac, ']'),
            ("l", "@", held(false, true), mac, '@'),
            ("7", "|", held(false, true), mac, '|'),
            ("n", "~", held(false, true), mac, '~'),
            ("e", "€", held(false, true), mac, '€'),
        ] {
            assert_eq!(press_of(key, Some(typed), m, w, a), plain(want), "{key} {typed}");
        }
        // Where the layout typed no sign of its own, Ctrl and Alt stay as they were held.
        let alt = |c: char| Some(KeyPress::new(Key::Char(c)).alt());
        assert_eq!(press_of("c", None, held(true, true), true, false), Some(KeyPress::new(Key::Char('c')).ctrl().alt()));
        // A US Mac: Option and b gives an integral sign there, and in a shell it goes back one word.
        assert_eq!(press_of("b", Some("∫"), held(false, true), false, true), alt('b'));
        assert_eq!(press_of("f", Some("ƒ"), held(false, true), false, true), alt('f'));
        assert_eq!(press_of(".", Some("≥"), held(false, true), false, true), alt('.'));
        // Alt alone on Windows and Linux is a key of its own, and Ctrl alone too.
        assert_eq!(press_of("x", Some("x"), held(false, true), true, false), alt('x'));
        assert_eq!(press_of("x", Some("x"), held(false, true), false, false), alt('x'));
        assert_eq!(press_of("c", None, held(true, false), true, false), Some(KeyPress::new(Key::Char('c')).ctrl()));
        assert_eq!(press_of("space", Some(" "), held(true, true), true, false), Some(KeyPress::new(Key::Char(' ')).ctrl().alt()));
        assert_eq!(press_of("left", None, held(false, true), false, true), Some(KeyPress::new(Key::Left).alt()));
    }
}
