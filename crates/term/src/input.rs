//! Keys, mouse and paste, turned into the bytes xterm sends. Nothing here touches the terminal.

use alacritty_terminal::term::TermMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// The character as typed: shift and the layout are already in it.
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    /// F1 to F20.
    F(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Command on a Mac, the Windows key elsewhere. The app's own shortcuts use it, so a key with
    /// it is never sent to the program.
    pub command: bool,
}

impl KeyPress {
    pub fn new(key: Key) -> KeyPress {
        KeyPress { key, shift: false, ctrl: false, alt: false, command: false }
    }
    pub fn shift(self) -> KeyPress {
        KeyPress { shift: true, ..self }
    }
    pub fn ctrl(self) -> KeyPress {
        KeyPress { ctrl: true, ..self }
    }
    pub fn alt(self) -> KeyPress {
        KeyPress { alt: true, ..self }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    /// No button is held: plain movement.
    None,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Move,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub action: MouseAction,
    pub button: MouseButton,
    /// The cell on the screen, from 0.
    pub row: u16,
    pub col: u16,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// None when there is nothing to send for this key.
pub(crate) fn encode_key(press: &KeyPress, mode: TermMode) -> Option<Vec<u8>> {
    if press.command {
        return None;
    }
    let modifiers = 1 + u8::from(press.shift) + 2 * u8::from(press.alt) + 4 * u8::from(press.ctrl);
    let text = match press.key {
        Key::Char(c) => return encode_char(c, press),
        Key::Enter => return Some(with_alt(press, if mode.contains(TermMode::LINE_FEED_NEW_LINE) { "\r\n" } else { "\r" })),
        Key::Tab => return Some(with_alt(press, if press.shift { "\x1b[Z" } else { "\t" })),
        Key::Backspace => return Some(with_alt(press, if press.ctrl { "\x08" } else { "\x7f" })),
        Key::Escape => return Some(with_alt(press, "\x1b")),
        Key::Up => cursor_key('A', modifiers, mode),
        Key::Down => cursor_key('B', modifiers, mode),
        Key::Right => cursor_key('C', modifiers, mode),
        Key::Left => cursor_key('D', modifiers, mode),
        Key::Home => cursor_key('H', modifiers, mode),
        Key::End => cursor_key('F', modifiers, mode),
        Key::Insert => tilde_key(2, modifiers),
        Key::Delete => tilde_key(3, modifiers),
        Key::PageUp => tilde_key(5, modifiers),
        Key::PageDown => tilde_key(6, modifiers),
        Key::F(n @ 1..=4) => {
            let end = char::from(b'O' + n);
            if modifiers == 1 { format!("\x1bO{end}") } else { format!("\x1b[1;{modifiers}{end}") }
        }
        // The numbers skip 16, 22, 27 and 30, as on the DEC keyboards they come from.
        Key::F(n @ 5..=20) => {
            const CODES: [u8; 16] = [15, 17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34];
            tilde_key(CODES[usize::from(n) - 5], modifiers)
        }
        Key::F(_) => return None,
    };
    Some(text.into_bytes())
}

fn with_alt(press: &KeyPress, text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + 1);
    if press.alt {
        out.push(0x1b);
    }
    out.extend_from_slice(text.as_bytes());
    out
}

fn cursor_key(end: char, modifiers: u8, mode: TermMode) -> String {
    match modifiers {
        1 if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{end}"),
        1 => format!("\x1b[{end}"),
        _ => format!("\x1b[1;{modifiers}{end}"),
    }
}

fn tilde_key(code: u8, modifiers: u8) -> String {
    if modifiers == 1 { format!("\x1b[{code}~") } else { format!("\x1b[{code};{modifiers}~") }
}

fn encode_char(c: char, press: &KeyPress) -> Option<Vec<u8>> {
    // Windows reports AltGr as ctrl and alt together, and that is how `@`, `{` and `\` are typed on many layouts.
    // Letters, digits and space are left as keys with ctrl and alt held.
    if cfg!(windows) && press.ctrl && press.alt && !c.is_ascii_alphanumeric() && c != ' ' {
        return Some(c.to_string().into_bytes());
    }
    let c = if press.ctrl { control(c).unwrap_or(c) } else { c };
    Some(with_alt(press, c.encode_utf8(&mut [0; 4])))
}

/// The control character a key makes with ctrl, by the table X11 uses.
fn control(c: char) -> Option<char> {
    let byte = u8::try_from(c).ok()?;
    let code = match byte {
        b'@'..=b'~' | b' ' => byte & 0x1f,
        b'2' => 0,
        b'3'..=b'7' => byte - b'3' + 0x1b,
        b'/' => 0x1f,
        b'8' | b'?' => 0x7f,
        _ => return None,
    };
    Some(char::from(code))
}

/// None when the program did not ask for this kind of report.
pub(crate) fn encode_mouse(event: &MouseEvent, mode: TermMode) -> Option<Vec<u8>> {
    use MouseButton as B;
    let wanted = match (event.action, event.button) {
        (MouseAction::Move, B::None) => mode.contains(TermMode::MOUSE_MOTION),
        (MouseAction::Move, _) => mode.intersects(TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG),
        // A wheel has no release, and a press has a button.
        (MouseAction::Release, B::WheelUp | B::WheelDown | B::WheelLeft | B::WheelRight) | (_, B::None) => false,
        _ => mode.intersects(TermMode::MOUSE_MODE),
    };
    if !wanted {
        return None;
    }
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    let button = match event.button {
        // The old form cannot say which button came up.
        _ if event.action == MouseAction::Release && !sgr => 3,
        B::Left => 0,
        B::Middle => 1,
        B::Right => 2,
        B::None => 3,
        B::WheelUp => 64,
        B::WheelDown => 65,
        B::WheelLeft => 66,
        B::WheelRight => 67,
    };
    let code = button
        + if event.action == MouseAction::Move { 32 } else { 0 }
        + if event.shift { 4 } else { 0 }
        + if event.alt { 8 } else { 0 }
        + if event.ctrl { 16 } else { 0 };
    let (x, y) = (u32::from(event.col) + 1, u32::from(event.row) + 1);
    if sgr {
        let end = if event.action == MouseAction::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    let mut out = b"\x1b[M".to_vec();
    out.push(32 + code);
    for n in [x + 32, y + 32] {
        if mode.contains(TermMode::UTF8_MOUSE) {
            // Two bytes of UTF-8 at most, so the far corner of a huge screen cannot be said.
            let c = char::from_u32(n).filter(|_| n < 0x800)?;
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            out.push(u8::try_from(n).ok()?);
        }
    }
    Some(out)
}

/// Line ends become the Enter key. Control characters go: a copied page could hide an escape in
/// its text that ends the bracket early and then types commands.
pub(crate) fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    let mut out = String::with_capacity(text.len() + 12);
    let bracketed = mode.contains(TermMode::BRACKETED_PASTE);
    if bracketed {
        out.push_str("\x1b[200~");
    }
    let mut after_return = false;
    for c in text.chars() {
        match c {
            '\n' if after_return => {}
            '\n' | '\r' => out.push('\r'),
            '\t' => out.push('\t'),
            c if c.is_control() => {}
            c => out.push(c),
        }
        after_return = c == '\r';
    }
    if bracketed {
        out.push_str("\x1b[201~");
    }
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: TermMode = TermMode::NONE;

    fn key(press: KeyPress, mode: TermMode) -> String {
        String::from_utf8(encode_key(&press, mode).unwrap()).unwrap()
    }
    fn ch(c: char) -> KeyPress {
        KeyPress::new(Key::Char(c))
    }

    /// Expected values from the tables in the xterm control sequences document (PC-style keys).
    #[test]
    fn keys_as_xterm_sends_them() {
        let k = KeyPress::new;
        for (press, bytes) in [
            (ch('a'), "a"),
            (ch('é'), "é"),
            (ch('x').alt(), "\x1bx"),
            (ch('c').ctrl(), "\x03"),
            (ch('C').ctrl().shift(), "\x03"),
            (ch('c').ctrl().alt(), "\x1b\x03"),
            (ch(' ').ctrl(), "\0"),
            (ch('[').ctrl(), "\x1b"),
            (ch('_').ctrl(), "\x1f"),
            (ch('/').ctrl(), "\x1f"),
            (ch('8').ctrl(), "\x7f"),
            (ch('1').ctrl(), "1"),
            (ch('é').ctrl(), "é"),
            (k(Key::Enter), "\r"),
            (k(Key::Enter).alt(), "\x1b\r"),
            (k(Key::Tab), "\t"),
            (k(Key::Tab).shift(), "\x1b[Z"),
            (k(Key::Backspace), "\x7f"),
            (k(Key::Backspace).ctrl(), "\x08"),
            (k(Key::Backspace).alt(), "\x1b\x7f"),
            (k(Key::Escape), "\x1b"),
            (k(Key::Up), "\x1b[A"),
            (k(Key::Right).ctrl(), "\x1b[1;5C"),
            (k(Key::Left).alt(), "\x1b[1;3D"),
            (k(Key::Down).shift().alt().ctrl(), "\x1b[1;8B"),
            (k(Key::Home), "\x1b[H"),
            (k(Key::End).shift(), "\x1b[1;2F"),
            (k(Key::Insert), "\x1b[2~"),
            (k(Key::Delete), "\x1b[3~"),
            (k(Key::PageUp), "\x1b[5~"),
            (k(Key::PageDown).ctrl(), "\x1b[6;5~"),
            (k(Key::F(1)), "\x1bOP"),
            (k(Key::F(4)).shift(), "\x1b[1;2S"),
            (k(Key::F(5)), "\x1b[15~"),
            (k(Key::F(6)), "\x1b[17~"),
            (k(Key::F(10)), "\x1b[21~"),
            (k(Key::F(11)), "\x1b[23~"),
            (k(Key::F(12)).ctrl(), "\x1b[24;5~"),
            (k(Key::F(20)), "\x1b[34~"),
        ] {
            assert_eq!(key(press, PLAIN), bytes, "{press:?}");
        }
    }

    #[test]
    fn modes_change_keys() {
        let up = KeyPress::new(Key::Up);
        assert_eq!(key(up, TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(key(up.ctrl(), TermMode::APP_CURSOR), "\x1b[1;5A");
        assert_eq!(key(KeyPress::new(Key::Enter), TermMode::LINE_FEED_NEW_LINE), "\r\n");
    }

    #[test]
    fn keys_that_are_not_for_the_program() {
        assert_eq!(encode_key(&KeyPress { command: true, ..ch('c') }, PLAIN), None);
        assert_eq!(encode_key(&KeyPress::new(Key::F(0)), PLAIN), None);
        assert_eq!(encode_key(&KeyPress::new(Key::F(21)), PLAIN), None);
        assert_eq!(encode_key(&KeyPress::new(Key::F(255)), PLAIN), None);
    }

    fn at(action: MouseAction, button: MouseButton, col: u16, row: u16) -> MouseEvent {
        MouseEvent { action, button, row, col, shift: false, ctrl: false, alt: false }
    }

    #[test]
    fn mouse_reports() {
        use {MouseAction as A, MouseButton as B};
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        let send = |e, m| encode_mouse(&e, m).map(|b| String::from_utf8(b).unwrap());
        let some = |s: &str| Some(s.to_string());
        assert_eq!(send(at(A::Press, B::Left, 0, 0), PLAIN), None);
        assert_eq!(send(at(A::Press, B::Left, 0, 0), sgr), some("\x1b[<0;1;1M"));
        assert_eq!(send(at(A::Release, B::Right, 9, 4), sgr), some("\x1b[<2;10;5m"));
        assert_eq!(send(at(A::Press, B::WheelDown, 300, 4), sgr), some("\x1b[<65;301;5M"));
        assert_eq!(send(at(A::Release, B::WheelDown, 0, 0), sgr), None);
        let mut held = at(A::Press, B::Middle, 0, 0);
        (held.shift, held.alt, held.ctrl) = (true, true, true);
        assert_eq!(send(held, sgr), some("\x1b[<29;1;1M"));

        // Moves need their own modes: 1002 for a held button, 1003 for any.
        assert_eq!(send(at(A::Move, B::Left, 1, 1), sgr), None);
        let drag = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        assert_eq!(send(at(A::Move, B::Left, 1, 1), drag), some("\x1b[<32;2;2M"));
        assert_eq!(send(at(A::Move, B::None, 1, 1), drag), None);
        let any = TermMode::MOUSE_MOTION | TermMode::SGR_MOUSE;
        assert_eq!(send(at(A::Move, B::None, 1, 1), any), some("\x1b[<35;2;2M"));

        // The old form adds 32 to each number and stops at one byte, so column 223 is the last.
        let old = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(encode_mouse(&at(A::Press, B::Left, 0, 1), old).unwrap(), b"\x1b[M !\"");
        assert_eq!(encode_mouse(&at(A::Release, B::Left, 222, 0), old).unwrap(), b"\x1b[M#\xff!");
        assert_eq!(encode_mouse(&at(A::Press, B::Left, 223, 0), old), None);
        let wide = old | TermMode::UTF8_MOUSE;
        assert_eq!(encode_mouse(&at(A::Press, B::Left, 223, 0), wide).unwrap(), "\x1b[M \u{100}!".as_bytes());
        assert_eq!(encode_mouse(&at(A::Press, B::Left, 2014, 0), wide).unwrap(), "\x1b[M \u{7ff}!".as_bytes());
        assert_eq!(encode_mouse(&at(A::Press, B::Left, 2015, 0), wide), None);
    }

    #[test]
    fn a_paste_cannot_type_commands() {
        assert_eq!(encode_paste("a\r\nb\nc\rd\te", PLAIN), b"a\rb\rc\rd\te");
        let bracketed = TermMode::BRACKETED_PASTE;
        assert_eq!(encode_paste("x\x1b[201~\nrm\x03\u{9b}é", bracketed), "\x1b[200~x[201~\rrmé\x1b[201~".as_bytes());
        assert_eq!(encode_paste("", bracketed), b"\x1b[200~\x1b[201~");
    }
}
