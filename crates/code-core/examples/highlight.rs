//! Prints what the engine sees in a file: `highlight FILE` for the colours, `highlight FILE outline` for the symbols.

use quarter_code::{Highlighter, Language};

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: highlight FILE [outline]")?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
    let language = Language::detect(&path, text.lines().next().unwrap_or_default());
    let mut h = Highlighter::new(language);
    if args.next().is_some() {
        for s in h.symbols(&text) {
            println!("{}{:?} {} ({}-{})", "  ".repeat(s.depth), s.kind, s.name, s.line + 1, s.end_line + 1);
        }
        return Ok(());
    }
    println!("{}", language.name());
    for (n, (line, spans)) in text.split('\n').zip(h.highlight(&text)).enumerate() {
        println!("{:4} {line}", n + 1);
        let spans: Vec<_> = spans.into_iter().map(|s| format!("{:?}({})", s.kind, &line[s.range])).collect();
        println!("     {}", spans.join(" "));
    }
    Ok(())
}
