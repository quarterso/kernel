# quarter-term

A terminal session with no drawing. It starts a program in a pseudoterminal, keeps its screen, and
turns keys, mouse and paste into the bytes the program expects. The window asks for a picture of the
screen and draws it. The screen and the pseudoterminal (ConPTY on Windows) are alacritty's own
library, `alacritty_terminal` (Apache-2.0).

```rust,no_run
use quarter_term::{Key, KeyPress, TermConfig, TermEvent, Terminal};

let config = TermConfig { cwd: Some("/home/me/project".into()), cols: 120, rows: 40, ..TermConfig::default() };
let term = Terminal::spawn(config, |event| match event {
    TermEvent::Changed => { /* ask the window to draw again */ }
    TermEvent::Exited(code) => println!("ended with {code:?}"),
    _ => {}
})?;

term.write(b"cargo test\r");
term.key(&KeyPress::new(Key::Char('c')).ctrl());
let screen = term.snapshot();
for row in 0..screen.rows {
    println!("{}", screen.row_text(row));
    for link in term.links(row) {
        println!("columns {:?} open {:?}", link.range, link.target);
    }
}
# Ok::<(), String>(())
```

## What to know

- **Events** come on a thread of their own, one at a time, in batches at most 120 times a second.
  Calling the terminal from inside the event function is fine, and so is dropping it there. `Changed`
  also comes after `resize`, `scroll`, `clear` and selection calls, so drawing on `Changed` is enough.
  `Exited` comes after the last output is on the screen. A bell, title or clipboard text that comes
  twice before it is delivered is delivered once, with the latest text.
- **Rows and columns** are cells of the view, from 0. `Match` is the exception: its lines count from
  the top of the live screen and are negative in the history. Add `display_offset` for the row in view.
- **Keys** follow xterm. `key` returns false when the key means nothing to a terminal, or when the
  command key is held. `Key::Char` is the character as typed. When AltGr or Option made that
  character, do not also set `ctrl` and `alt`.
- **Mouse**: call `mouse` first. False means the program did not ask, so select or scroll instead.
- **`scroll`** is up for positive numbers. In a full-screen program it sends arrow keys.
- **Selection** includes the cell under the first and the last position. Start on press, and update
  once the pointer has left the first cell.
- **Links** are text from the program. Open one only on a click. File paths are not checked on disk.
- **Safety**: pasted control characters are removed. A program can set the clipboard (you get an
  event and decide) and can never read it. Titles are cut at 512 characters.
- **Ending**: dropping a `Terminal` ends the program, by force after a quarter of a second, and
  waits at most one second. Programs the person put in the background with `nohup` live on.
- The child gets `TERM=xterm-256color`, `COLORTERM=truecolor` and `TERM_PROGRAM=Kernel`. Entries in
  `TermConfig::env` win over these.

## What it does not do yet

- `working_folder` is None on Windows, which has no supported way to ask. It is the folder of the
  shell, not of a program running in it.
- No pictures (sixel, kitty), no kitty keyboard protocol, no numeric keypad keys in application mode.
- The colour of an underline, and curly or dotted underlines, come out as a plain underline.
- `clear` on Windows empties the history and sends Ctrl+L. PowerShell clears its screen on that; cmd
  does not.
- Scripts (`.cmd`, `.bat`) on Windows are refused when an argument has a character that cmd.exe would
  act on. `cmd /c` passes a quote inside an argument as `\"`, which cmd does not undo.
- A file link must have no spaces in its path, except in Python tracebacks.
- A program that writes accents without end onto one character uses more and more memory, because the
  screen library keeps them all. A snapshot shows the first 16.

## Tests

`cargo test -p quarter-term` runs real programs: shells, `stty`, a four-million-line producer, a
child that ignores the hang-up. `tests/windows.rs` does the same against the Windows console.
