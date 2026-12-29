# quarter-code

The text editor's engine for the Quarter apps: the text of an open file, many cursors, edits with undo, find and
replace, colours and the outline. It draws nothing and reads no files. The window hands it text and keys.

## The buffer

```rust
use quarter_code::{Buffer, FindQuery, Language, Motion, Pos, Selection};

let mut b = Buffer::new("fn main() {\r\n}\r\n");
b.set_language(Language::Rust);          // bracket pairs, indent words, tabs for Go and Makefile
assert_eq!(b.line(0), "fn main() {");    // a line never has its line end
b.set_cursor(Pos::new(0, 11));
b.newline();                             // indents after the bracket
b.insert("f");                           // one character: closes brackets and quotes
b.insert("(");
assert_eq!(b.text(), "fn main() {\r\n    f()\r\n}\r\n");
assert!(b.is_dirty());
b.undo();                                // typed characters go back by words
```

- `Pos { line, col }`: `col` is in bytes, on a char boundary. A place that does not exist is moved to the nearest one
  that does, so a stale place cannot panic. Lines are counted as editors do: `"a\n"` has two.
- Line ends: the buffer holds LF. `text()` gives back CRLF and the byte order mark when the file had them, and
  `text_lf()` the text for highlighting and language servers. A file with both kinds is saved with the more common one,
  and `had_mixed_line_ends()` says so.
- Cursors: `selections()` is sorted and no two of them touch. `set_cursor`, `set_selection`, `set_selections`,
  `extend_to`, `add_cursor`, `add_selection`, `clear_extra`, `select_all`, `select_line`, `select_word_at`,
  `add_next_occurrence`, `move_cursors(Motion, extend)`. `newest()` is the one to scroll to, and `primary()` the one
  that `clear_extra` keeps.
- Edits, all at every cursor: `insert`, `newline`, `backspace`, `delete`, `delete_word_left`, `delete_word_right`,
  `delete_to_line_end`, `indent`, `outdent`, `toggle_comment(&language.comment_style())`, `move_lines(up)`,
  `duplicate_lines`, `delete_lines`, `cut`, `copy`, `paste`. `apply_edits` takes the edits of a language server as one
  undo step and gives `false` when they overlap.
- A line copied in one file pastes as a line in another when the window moves the `clip()` over with `set_clip()`.
- Find: `find(&FindQuery)` gives every match or an error text for a bad pattern. `replace_all` is one undo step,
  `replace_match` is for a Replace button. With `regex` on, `$1`, `${1}` and `${name}` work
  and `$$` is a dollar. A group the pattern does not have stays as typed.
- Offsets: `pos_to_utf16` and `utf16_to_pos` for input methods, `pos_to_utf16_col` and `utf16_col_to_pos` for language
  servers. A line end counts as one unit.
- Saving: `trim_trailing_space()`, `ensure_final_newline()`, then `text()` and `mark_saved()`. `reload(text)` takes a
  file that changed on disk.

## Colours and outline

```rust
use quarter_code::{Highlighter, Language};

let text = "fn main() {}\n";
let language = Language::detect("src/main.rs", text.lines().next().unwrap_or(""));
let mut h = Highlighter::new(language);
let lines = h.highlight(text);           // one Vec<Span { range, kind }> for each line
assert_eq!(lines.len(), 2);

// For a big file: take the text after each edit, and colour only the lines on screen.
h.update(text);
let on_screen = h.spans(0..1);

let outline = h.symbols(text);           // Symbol { name, kind, line, end_line, depth }
assert_eq!(outline[0].name, "main");
```

Text without a span is plain. The languages: Rust, Python, JavaScript (with JSX), TypeScript, TSX, JSON, TOML, YAML,
HTML, CSS, C, C++, Go, Java, shell, Markdown, Verilog, SystemVerilog, VHDL, assembly, SQL, Makefile and SPICE. Scripts
and styles in HTML, code blocks in Markdown and the bodies of C macros get their own colours. JSON, YAML and HTML have
no outline.

Tree-sitter parses all of them but two. SPICE and assembly are read by a small tokenizer here, because every line is a
statement of its own. Verilog uses the SystemVerilog grammar. To add a language, put its grammar in `Cargo.toml`, a query
in `src/syntax/queries` and a row in `src/syntax/grammar.rs`. Keywords and operators need no rules.

`cargo run --example highlight FILE [outline]` prints what the engine sees in a file.

## Speed

`cargo run --release --example speed`, on a Rust file of 10 MB and 667,000 lines, on the test computer:
open 14 ms, type a character 0.05 ms, find 151 ms, replace 286,000 matches 225 ms, parse the file 1.3 s, parse it again
after an edit 0.4 s, colour the 60 lines on screen 0.2 ms. At 10,000 lines a parse after an edit takes 3 ms. So call
`update` for a file of several MB on another thread. `Highlighter` can be moved to one.

## Licences

Ropey, tree-sitter and all grammar crates are MIT. Regex and unicode-segmentation are MIT or Apache-2.0.
`cargo deny check licenses` passes.
The queries are written for this crate.

## What it does not do yet

- `matching_bracket` also counts brackets in strings and comments.
- Two selections that touch become one, so `add_next_occurrence` on `abab` joins the two parts.
- Enter does not take an indent back after `return` or `end`, and a typed `}` does not move its line back.
- Assembly comments are made with `#`. NASM wants `;`, and its files are read right but `toggle_comment` writes `#`.
- A change of line ends with `set_crlf` cannot be undone.
- A line over 20,000 bytes has no colours. Neither has a text that takes longer than `time_limit` (5 s) to parse.
- The grammars add about 50 MB to a program. SystemVerilog, SQL and VHDL are the large ones.
- No folding, no soft wrap, no column selection, no files. Text must be UTF-8 before it comes here.
- Up and down count every grapheme as one column wide, also the wide ones of Chinese and emoji.
