//! C sources read for the commands that look across files (`shared`, `state-machine`, `rtos`): the same reader as
//! `complexity`, with the file, its functions and the names declared in it. A file that cannot be read is said, never skipped.

use crate::complexity::{self, K, Lexed, Parsed, Tok};
use crate::walk;

pub(crate) struct Source {
    pub name: String,
    pub lexed: Lexed,
    pub parsed: Parsed,
}

pub(crate) struct Sources {
    pub files: Vec<Source>,
    /// Files and folders that were not read, each with why.
    pub problems: Vec<String>,
}

pub(crate) fn read(paths: &[String]) -> Result<Sources, String> {
    let w = walk::walk(paths, &[".git"], Some(&["c", "h", "cpp", "cc", "cxx", "hpp", "ino"][..]))?;
    let mut out = Sources { files: vec![], problems: w.problems.clone() };
    for l in &w.links {
        out.problems.push(format!("{l} is a link and was not followed"));
    }
    for f in &w.files {
        let name = crate::place::shown(f);
        let cpp = !matches!(f.extension().and_then(|e| e.to_str()), Some("c" | "h"));
        let one = (|| -> Result<Source, String> {
            let meta = std::fs::metadata(f).map_err(|e| format!("cannot be read: {e}"))?;
            if meta.len() > 16 * 1024 * 1024 {
                return Err("is larger than 16 MiB and is not read".into());
            }
            let bytes = std::fs::read(f).map_err(|e| format!("cannot be read: {e}"))?;
            let lexed = complexity::lex(&String::from_utf8_lossy(&bytes))?;
            let parsed = complexity::parse(&lexed, cpp)?;
            Ok(Source { name: name.clone(), lexed, parsed })
        })();
        match one {
            Ok(s) => {
                for (line, why) in &s.parsed.unread {
                    out.problems.push(format!("{}:{line}: {why}", s.name));
                }
                out.files.push(s);
            }
            Err(e) => out.problems.push(format!("{name}: {e}")),
        }
    }
    if out.files.is_empty() && out.problems.is_empty() {
        return Err("no C or C++ file was found".into());
    }
    Ok(out)
}

/// The statements at file level (outside every function), each as its tokens without the `;`. The braces of a type or an
/// initialiser belong to their statement.
pub(crate) fn top_statements(s: &Source) -> Vec<Vec<&Tok>> {
    let t = &s.lexed.toks;
    let mut out = vec![];
    let mut cur: Vec<&Tok> = vec![];
    let (mut i, mut depth) = (0usize, 0i32);
    while i < t.len() {
        if depth == 0 {
            if let Some(f) = s.parsed.funcs.iter().find(|f| f.lo == i) {
                cur.clear();
                i = f.hi + 1;
                continue;
            }
        }
        match t[i].text.as_str() {
            "{" => depth += 1,
            "}" => depth -= 1,
            ";" if depth == 0 => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                i += 1;
                continue;
            }
            _ => {}
        }
        cur.push(&t[i]);
        i += 1;
    }
    out
}

/// The words of every `#define NAME body`, with the name. A macro with parameters is left out.
pub(crate) fn defines(s: &Source) -> Vec<(String, usize, Vec<String>)> {
    s.lexed
        .dirs
        .iter()
        .filter(|d| d.toks.first().is_some_and(|t| t.text == "define"))
        .filter_map(|d| {
            let name = d.toks.get(1).filter(|t| t.kind == K::Ident)?;
            let body = &d.toks[2..];
            Some((name.text.clone(), d.line, body.iter().map(|t| t.text.clone()).collect()))
        })
        .collect()
}
