use super::grammar::{self, Id};
use super::{Highlighter, Language, assembly, more, simple, spice};
use tree_sitter::{QueryCursor, StreamingIterator};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Function,
    Method,
    Class,
    Struct,
    Enum,
    Interface,
    Trait,
    /// A Rust `impl` block.
    Impl,
    /// A module, namespace or package, a Verilog module, a VHDL entity, a SPICE subcircuit.
    Module,
    Type,
    Constant,
    Variable,
    Macro,
    /// A heading, a table of a config file, a CSS rule, a label or a make target.
    Section,
}

/// One entry of the outline. Lines count from 0 and `end_line` is the last line of the symbol itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub line: usize,
    pub end_line: usize,
    /// How many symbols this one is inside of.
    pub depth: usize,
}

/// The outline of a text, in the order of the file. Empty for a language without one.
pub fn symbols(language: Language, text: &str) -> Vec<Symbol> {
    Highlighter::new(language).symbols(text)
}

impl Highlighter {
    /// The outline of a text. It also counts as [`Highlighter::update`] with that text.
    pub fn symbols(&mut self, text: &str) -> Vec<Symbol> {
        self.update(text);
        let found = match self.language() {
            Language::Spice => spice::symbols(&self.text, &self.lines),
            Language::Assembly => assembly::symbols(&self.text, &self.lines),
            l => match more::of(l).and_then(|i| i.words.as_ref()) {
                Some(w) => simple::symbols(w, &self.text, &self.lines),
                None => self.query_symbols(),
            },
        };
        nest(found)
    }

    fn query_symbols(&self) -> Vec<Symbol> {
        let Some(grammar) = grammar::get(Id::Of(self.language())) else { return Vec::new() };
        let (Some(tree), Some(query)) = (&self.tree, &grammar.symbols) else { return Vec::new() };
        let names = query.capture_names();
        let mut cursor = QueryCursor::new();
        let mut matches = cursor.matches(query, tree.root_node(), self.text.as_bytes());
        // With the place of the node and the number of the rule. When two rules fit one node, the first one counts.
        let mut found: Vec<(usize, usize, usize, Symbol)> = Vec::new();
        while let Some(m) = matches.next() {
            let (mut name, mut of, mut item) = ("", "", None);
            for c in m.captures() {
                match names[c.index as usize] {
                    "name" => name = &self.text[c.node.byte_range()],
                    "trait" => of = &self.text[c.node.byte_range()],
                    other => item = kind(other).map(|k| (k, c.node)).or(item),
                }
            }
            let Some((kind, node)) = item else { continue };
            let name = clean(name);
            if name.is_empty() {
                continue;
            }
            let name = if of.is_empty() { name } else { format!("{} for {name}", clean(of)) };
            let (start, mut end) = (node.start_position().row, node.end_position().row);
            // A node that takes the line end with it stops at column 0 of the line after.
            end -= (end > start && node.end_position().column == 0) as usize;
            let symbol = Symbol { name, kind, line: start, end_line: end, depth: 0 };
            found.push((node.start_byte(), node.end_byte(), m.pattern_index, symbol));
        }
        found.sort_by_key(|f| (f.0, std::cmp::Reverse(f.1), f.2));
        found.dedup_by_key(|f| (f.0, f.1));
        found.into_iter().map(|f| f.3).collect()
    }
}

/// A name on one line, and not longer than an outline can show.
fn clean(name: &str) -> String {
    let mut name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((at, _)) = name.char_indices().nth(200) {
        name.truncate(at);
    }
    name
}

/// Fills in the depth, and makes a function inside a class a method.
fn nest(mut symbols: Vec<Symbol>) -> Vec<Symbol> {
    let mut open: Vec<(usize, SymbolKind)> = Vec::new();
    for s in &mut symbols {
        while open.last().is_some_and(|o| o.0 < s.line || o.0 == s.line && s.end_line > o.0) {
            open.pop();
        }
        use SymbolKind::*;
        if s.kind == Function
            && let Some((_, Class | Struct | Enum | Interface | Trait | Impl)) = open.last()
        {
            s.kind = Method;
        }
        s.depth = open.len();
        open.push((s.end_line, s.kind));
    }
    symbols
}

fn kind(capture: &str) -> Option<SymbolKind> {
    use SymbolKind::*;
    // The grammars' own rules say "definition.class".
    Some(match capture.strip_prefix("definition.").unwrap_or(capture) {
        "function" => Function,
        "method" => Method,
        "class" => Class,
        "struct" => Struct,
        "enum" => Enum,
        "interface" => Interface,
        "trait" => Trait,
        "impl" => Impl,
        "module" => Module,
        "type" => Type,
        "constant" => Constant,
        "variable" => Variable,
        "macro" => Macro,
        "section" => Section,
        _ => return None,
    })
}
