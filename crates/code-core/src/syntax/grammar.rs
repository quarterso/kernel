//! One tree-sitter grammar with its queries, built once per process at first use.

use super::{Language, TokenKind};
use std::sync::OnceLock;
use tree_sitter::Query;

/// A grammar by name. Markdown has two: one for the blocks and one for the text inside them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Id {
    Of(Language),
    MarkdownInline,
}

/// What a capture in a highlight query does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Action {
    Paint(TokenKind),
    /// The node holds text in this other language.
    Inject(Id),
    /// The node names the language of the `@inject.content` in the same match, as in a Markdown code block.
    InjectName,
    InjectContent,
    /// Only used in a condition of the query.
    Nothing,
}

pub(crate) struct Grammar {
    pub language: tree_sitter::Language,
    pub highlights: Query,
    pub actions: Vec<Action>,
    pub symbols: Option<Query>,
    /// The colour of a token that no query names, by the id of its node kind. Keywords and operators are such tokens
    /// in every grammar, so the queries only have to say what the names are.
    pub tokens: Vec<Option<TokenKind>>,
    /// The rules are the grammar's own, whose names for colours differ from ours.
    pub borrowed: bool,
}

const C: &str = include_str!("queries/c.scm");
const CPP: &str = include_str!("queries/cpp.scm");
const JS: &str = include_str!("queries/javascript.scm");
const JSX: &str = include_str!("queries/jsx.scm");
const TS: &str = include_str!("queries/typescript.scm");

/// The grammar, or `None` for a language without one.
pub(crate) fn get(id: Id) -> Option<&'static Grammar> {
    static ALL: [OnceLock<Option<Grammar>>; Language::ALL.len() + 1] =
        [const { OnceLock::new() }; Language::ALL.len() + 1];
    // Verilog is a part of SystemVerilog, and one grammar of that size is enough.
    let id = if id == Id::Of(Language::Verilog) { Id::Of(Language::SystemVerilog) } else { id };
    let slot = match id {
        Id::Of(language) => language as usize,
        Id::MarkdownInline => Language::ALL.len(),
    };
    // The tests build every grammar, so a query that fails to compile never ships. It would only cost the colours.
    ALL[slot].get_or_init(|| build(id).and_then(Result::ok)).as_ref()
}

/// A grammar that is not in the program but in a file beside it, loaded when the first such file is opened: together
/// they are larger than all the rest. Without that file these languages have no colours.
#[cfg(not(feature = "together"))]
fn far(name: &str) -> Option<tree_sitter::Language> {
    use libloading::{Library, Symbol};
    static FILE: OnceLock<Option<Library>> = OnceLock::new();
    let library = FILE.get_or_init(|| {
        let dir = std::env::current_exe().ok()?.canonicalize().ok()?.parent()?.to_path_buf();
        let file = libloading::library_filename("quarter_languages");
        let path = [dir.join(&file), dir.join("../lib").join(&file)].into_iter().find(|p| p.is_file())?;
        // SAFETY: it is our own library, made together with this program and named by its whole path. It runs nothing
        // when it is loaded, and it stays loaded until the program ends.
        unsafe { Library::new(path) }.ok()
    });
    // SAFETY: `quarter_language` has this signature in `crates/languages`, which says what it gives back.
    let give: Symbol<unsafe extern "C" fn(*const u8, usize) -> *const ()> = unsafe { library.as_ref()?.get(b"quarter_language") }.ok()?;
    let at = unsafe { give(name.as_ptr(), name.len()) };
    if at.is_null() {
        return None;
    }
    // SAFETY: not null, so it is the function of one grammar.
    let f: unsafe extern "C" fn() -> *const () = unsafe { std::mem::transmute(at) };
    Some(unsafe { tree_sitter_language::LanguageFn::from_raw(f) }.into())
}

#[cfg(feature = "together")]
fn far(name: &str) -> Option<tree_sitter::Language> {
    quarter_languages::language(name).map(Into::into)
}

/// `None` when there is no grammar for this language, and an error when one of its queries is wrong.
pub(crate) fn build(id: Id) -> Option<Result<Grammar, String>> {
    use Language::*;
    let Id::Of(language) = id else {
        let query = include_str!("queries/markdown_inline.scm");
        return Some(Grammar::new(tree_sitter_md::INLINE_LANGUAGE.into(), query, ""));
    };
    macro_rules! symbols {
        ($name:literal) => {
            include_str!(concat!("queries/", $name, ".symbols.scm"))
        };
    }
    let (language, highlights, symbols): (tree_sitter::Language, String, &str) = match language {
        Rust => (tree_sitter_rust::LANGUAGE.into(), include_str!("queries/rust.scm").into(), symbols!("rust")),
        Python => (tree_sitter_python::LANGUAGE.into(), include_str!("queries/python.scm").into(), symbols!("python")),
        JavaScript => (tree_sitter_javascript::LANGUAGE.into(), format!("{JS}{JSX}"), symbols!("javascript")),
        TypeScript => {
            (tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), format!("{JS}{TS}"), symbols!("typescript"))
        }
        Tsx => (tree_sitter_typescript::LANGUAGE_TSX.into(), format!("{JS}{TS}{JSX}"), symbols!("typescript")),
        Json => (tree_sitter_json::LANGUAGE.into(), include_str!("queries/json.scm").into(), ""),
        Toml => (tree_sitter_toml_ng::LANGUAGE.into(), include_str!("queries/toml.scm").into(), symbols!("toml")),
        Yaml => (tree_sitter_yaml::LANGUAGE.into(), include_str!("queries/yaml.scm").into(), ""),
        Html => (tree_sitter_html::LANGUAGE.into(), include_str!("queries/html.scm").into(), ""),
        Css => (tree_sitter_css::LANGUAGE.into(), include_str!("queries/css.scm").into(), symbols!("css")),
        Language::C => (tree_sitter_c::LANGUAGE.into(), self::C.into(), symbols!("c")),
        Cpp => (tree_sitter_cpp::LANGUAGE.into(), format!("{}{CPP}", self::C), symbols!("cpp")),
        Go => (tree_sitter_go::LANGUAGE.into(), include_str!("queries/go.scm").into(), symbols!("go")),
        Java => (tree_sitter_java::LANGUAGE.into(), include_str!("queries/java.scm").into(), symbols!("java")),
        Bash => (tree_sitter_bash::LANGUAGE.into(), include_str!("queries/bash.scm").into(), symbols!("bash")),
        Markdown => {
            (tree_sitter_md::LANGUAGE.into(), include_str!("queries/markdown.scm").into(), symbols!("markdown"))
        }
        Verilog | SystemVerilog => (
            far("systemverilog")?,
            include_str!("queries/verilog.scm").into(),
            symbols!("verilog"),
        ),
        Vhdl => (far("vhdl")?, include_str!("queries/vhdl.scm").into(), symbols!("vhdl")),
        Sql => (far("sequel")?, include_str!("queries/sql.scm").into(), symbols!("sql")),
        Makefile => {
            (tree_sitter_make::LANGUAGE.into(), include_str!("queries/makefile.scm").into(), symbols!("makefile"))
        }
        Assembly | Spice | PlainText => return None,
        other => return borrowed(other),
    };
    Some(Grammar::new(language, &highlights, symbols))
}

/// The languages whose rules come with their grammars, in `queries/vendor`, and a few rules of our own in `queries`.
fn borrowed(language: Language) -> Option<Result<Grammar, String>> {
    use Language::*;
    macro_rules! theirs {
        ($name:literal) => {
            include_str!(concat!("queries/vendor/", $name, ".scm"))
        };
    }
    macro_rules! tags {
        ($name:literal) => {
            include_str!(concat!("queries/vendor/", $name, ".tags.scm"))
        };
    }
    macro_rules! ours {
        ($name:literal) => {
            include_str!(concat!("queries/", $name, ".symbols.scm"))
        };
    }
    const HTML: &str = include_str!("queries/html.scm");
    let (grammar, rules, symbols): (tree_sitter::Language, std::string::String, &str) = match language {
        CSharp => (far("c_sharp")?, theirs!("c-sharp").into(), tags!("c-sharp")),
        Kotlin => (far("kotlin_ng")?, include_str!("queries/kotlin.scm").into(), ours!("kotlin")),
        Swift => (far("swift")?, theirs!("swift").into(), tags!("swift")),
        Ruby => (far("ruby")?, theirs!("ruby").into(), tags!("ruby")),
        Php => (far("php")?, theirs!("php").into(), tags!("php")),
        Scala => (far("scala")?, theirs!("scala").into(), tags!("scala")),
        Zig => (far("zig")?, theirs!("zig").into(), ours!("zig")),
        Lua => (far("lua")?, theirs!("lua").into(), tags!("lua")),
        Haskell => (far("haskell")?, theirs!("haskell").into(), ours!("haskell")),
        OCaml => (far("ocaml")?, theirs!("ocaml").into(), tags!("ocaml")),
        Elixir => (far("elixir")?, theirs!("elixir").into(), tags!("elixir")),
        Erlang => (far("erlang")?, theirs!("erlang").into(), ours!("erlang")),
        Dart => (far("dart")?, theirs!("dart").into(), tags!("dart")),
        R => (far("r")?, theirs!("r").into(), tags!("r")),
        Julia => (far("julia")?, theirs!("julia").into(), ours!("julia")),
        Nix => (far("nix")?, theirs!("nix").into(), tags!("nix")),
        PowerShell => (far("powershell")?, theirs!("powershell").into(), ours!("powershell")),
        Groovy => (far("groovy")?, include_str!("queries/groovy.scm").into(), ours!("groovy")),
        // Its script and style are the same as in a page.
        Svelte => (far("svelte_ng")?, format!("{HTML}{}", theirs!("svelte-ng")), ""),
        Vue => (tree_sitter_html::LANGUAGE.into(), HTML.into(), ""),
        Astro => (far("astro_next")?, theirs!("astro-next").into(), ""),
        GraphQl => (far("graphql")?, include_str!("queries/graphql.scm").into(), ours!("graphql")),
        Prisma => (far("prisma_io")?, theirs!("prisma-io").into(), ours!("prisma")),
        Proto => (far("proto")?, theirs!("proto").into(), tags!("proto")),
        Solidity => (far("solidity")?, theirs!("solidity").into(), tags!("solidity")),
        Elm => (far("elm")?, theirs!("elm").into(), tags!("elm")),
        Gleam => (far("gleam")?, theirs!("gleam").into(), tags!("gleam")),
        Clojure => (far("clojure_orchard")?, theirs!("clojure-orchard").into(), ""),
        Lisp => (far("commonlisp")?, include_str!("queries/commonlisp.scm").into(), tags!("commonlisp")),
        EmacsLisp => (far("elisp")?, theirs!("elisp").into(), tags!("elisp")),
        Scheme => (far("scheme")?, theirs!("scheme").into(), ""),
        Pascal => (far("pascal")?, theirs!("pascal").into(), ours!("pascal")),
        D => (far("d")?, theirs!("d").into(), tags!("d")),
        Odin => (far("odin")?, theirs!("odin").into(), ours!("odin")),
        GdScript => (far("gdscript")?, include_str!("queries/gdscript.scm").into(), ours!("gdscript")),
        Qml => (far("qmljs")?, theirs!("qmljs").into(), ""),
        ObjectiveC => (far("objc")?, format!("{}{}", self::C, theirs!("objc")), ours!("objc")),
        Matlab => (far("matlab")?, theirs!("matlab").into(), tags!("matlab")),
        Fortran => (far("fortran")?, theirs!("fortran").into(), tags!("fortran")),
        Ada => (far("ada")?, theirs!("ada").into(), ours!("ada")),
        DeviceTree => (tree_sitter_devicetree::LANGUAGE.into(), theirs!("devicetree").into(), ours!("devicetree")),
        Kconfig => (tree_sitter_kconfig::LANGUAGE.into(), theirs!("kconfig").into(), ours!("kconfig")),
        Glsl => (far("glsl")?, format!("{}{}", self::C, theirs!("glsl")), include_str!("queries/c.symbols.scm")),
        Hlsl => (far("hlsl")?, format!("{}{CPP}", self::C), include_str!("queries/c.symbols.scm")),
        Wgsl => (far("wgsl_bevy")?, include_str!("queries/wgsl.scm").into(), ours!("wgsl")),
        CMake => (tree_sitter_cmake::LANGUAGE.into(), theirs!("cmake").into(), ours!("cmake")),
        Starlark => (far("starlark")?, theirs!("starlark").into(), ours!("starlark")),
        Docker => (tree_sitter_containerfile::LANGUAGE.into(), theirs!("containerfile").into(), ""),
        Hcl => (far("hcl")?, include_str!("queries/hcl.scm").into(), ours!("hcl")),
        Bicep => (far("bicep")?, theirs!("bicep").into(), ""),
        Xml => (far("xml")?, theirs!("xml").into(), ""),
        Ini => (tree_sitter_ini::LANGUAGE.into(), theirs!("ini").into(), ours!("ini")),
        Diff => (tree_sitter_diff::LANGUAGE.into(), theirs!("diff").into(), ""),
        // The CSS grammar reads a nested rule and a variable too.
        Scss => (tree_sitter_css::LANGUAGE.into(), include_str!("queries/css.scm").into(), include_str!("queries/css.symbols.scm")),
        _ => return None,
    };
    Some(Grammar::with(grammar, &rules, symbols, true))
}

impl Grammar {
    fn new(language: tree_sitter::Language, highlights: &str, symbols: &str) -> Result<Self, String> {
        Self::with(language, highlights, symbols, false)
    }

    fn with(language: tree_sitter::Language, highlights: &str, symbols: &str, borrowed: bool) -> Result<Self, String> {
        let mut highlights = Query::new(&language, highlights).map_err(|e| e.to_string())?;
        let name = |n: &&str| if borrowed { Ok(loose(n)) } else { action(n) };
        let actions = highlights.capture_names().iter().map(name).collect::<Result<_, _>>()?;
        if borrowed {
            // A condition that tree-sitter does not know would count as met, and colour what it should not.
            for i in 0..highlights.pattern_count() {
                if !highlights.general_predicates(i).is_empty() {
                    highlights.disable_pattern(i);
                }
            }
        }
        let symbols = match symbols {
            "" => None,
            s => Some(Query::new(&language, s).map_err(|e| format!("symbols: {e}"))?),
        };
        // In prose a full stop is not an operator, so there only the rules count.
        let prose = [tree_sitter_md::LANGUAGE, tree_sitter_md::INLINE_LANGUAGE].iter().any(|&l| language == l.into());
        let sql = (0..language.node_kind_count() as u16).any(|id| language.node_kind_for_id(id) == Some("keyword_select"));
        let tokens = (0..if prose { 0 } else { language.node_kind_count() as u16 })
            .map(|id| {
                let kind = language.node_kind_for_id(id)?;
                if language.node_kind_is_named(id) {
                    // The SQL grammar is the one that names its keywords.
                    return (sql && kind.starts_with("keyword_")).then_some(TokenKind::Keyword);
                }
                token(kind)
            })
            .collect();
        Ok(Grammar { language, highlights, actions, symbols, tokens, borrowed })
    }
}

fn token(text: &str) -> Option<TokenKind> {
    let mut chars = text.chars();
    let (first, second) = (chars.next()?, chars.next());
    let letter = |c: char| c.is_alphabetic() || c == '_';
    // Quotes belong to the string around them.
    if text.contains(['"', '\'']) || text.chars().any(char::is_whitespace) && !letter(first) {
        return None;
    }
    if letter(first) {
        return Some(TokenKind::Keyword);
    }
    if second.is_some_and(letter) {
        return Some(match first {
            '#' | '`' => TokenKind::Preprocessor,
            '$' => TokenKind::Function,
            '@' | '-' => TokenKind::Keyword,
            _ => TokenKind::Constant,
        });
    }
    if first == '`' {
        return None;
    }
    let punctuation = text.chars().all(|c| "()[]{};,.:".contains(c));
    Some(if punctuation { TokenKind::Punctuation } else { TokenKind::Operator })
}

fn action(name: &str) -> Result<Action, String> {
    use TokenKind::*;
    Ok(Action::Paint(match name {
        "keyword" => Keyword,
        "function" => Function,
        "type" => Type,
        "string" => String,
        "number" => Number,
        "comment" => Comment,
        "constant" => Constant,
        "variable" => Variable,
        "property" => Property,
        "operator" => Operator,
        "punctuation" => Punctuation,
        "attribute" => Attribute,
        "tag" => Tag,
        "escape" => Escape,
        "preprocessor" => Preprocessor,
        "heading" => Heading,
        "link" => Link,
        "plain" => Plain,
        "inject.name" => return Ok(Action::InjectName),
        "inject.content" => return Ok(Action::InjectContent),
        "inject.markdown_inline" => return Ok(Action::Inject(Id::MarkdownInline)),
        "inject.javascript" => return Ok(Action::Inject(Id::Of(Language::JavaScript))),
        "inject.c" => return Ok(Action::Inject(Id::Of(Language::C))),
        "inject.css" => return Ok(Action::Inject(Id::Of(Language::Css))),
        "inject.html" => return Ok(Action::Inject(Id::Of(Language::Html))),
        "inject.yaml" => return Ok(Action::Inject(Id::Of(Language::Yaml))),
        "inject.toml" => return Ok(Action::Inject(Id::Of(Language::Toml))),
        _ if name.starts_with('_') => return Ok(Action::Nothing),
        _ => return Err(format!("no meaning for the capture @{name}")),
    }))
}

/// What a capture of a grammar's own rules means here. They all write "keyword.function", in two or three dialects.
fn loose(name: &str) -> Action {
    use TokenKind::*;
    if let Ok(known) = action(name) {
        return known;
    }
    let (head, rest) = name.split_once('.').unwrap_or((name, ""));
    Action::Paint(match head {
        "string" if rest.starts_with("escape") => Escape,
        "string" if rest.contains("symbol") => Constant,
        "string" | "char" => String,
        "character" => if rest.is_empty() { String } else { Escape },
        "constant" if rest.contains("numeric") => Number,
        "constant" if rest.contains("escape") => Escape,
        "constant" | "boolean" | "label" => Constant,
        "keyword" if rest.starts_with("directive") => Preprocessor,
        "keyword" | "conditional" | "repeat" | "include" | "import" | "exception" | "storageclass" | "storage" => Keyword,
        "preproc" | "define" => Preprocessor,
        "type" if rest == "qualifier" => Keyword,
        "type" | "constructor" | "module" | "namespace" | "structure" | "class" => Type,
        "function" | "method" => Function,
        "number" | "float" => Number,
        "variable" if matches!(rest, "member" | "other.member") => Property,
        "variable" if rest.starts_with("builtin") => Constant,
        "variable" | "parameter" => Variable,
        "property" | "field" => Property,
        "attribute" | "annotation" | "decorator" => Attribute,
        "tag" => if rest == "attribute" { Property } else if rest == "delimiter" { Punctuation } else { Tag },
        "comment" => Comment,
        "operator" => Operator,
        "punctuation" | "delimiter" => Punctuation,
        "text" | "markup" if rest.contains("title") || rest.contains("heading") => Heading,
        "text" | "markup" if rest.contains("uri") || rest.contains("link") => Link,
        _ => return Action::Nothing,
    })
}

/// The language of a Markdown code block, by the word after the fence: a name, or a file extension.
pub(crate) fn by_fence(word: &str) -> Option<Language> {
    let word = word.trim().to_lowercase();
    let word = match word.as_str() {
        "c++" => "cpp",
        "shell" | "console" | "shellsession" => "sh",
        "golang" => "go",
        "make" => "mk",
        other => other,
    };
    if let Some(l) = Language::ALL.into_iter().find(|l| l.name().to_lowercase() == word) {
        return Some(l);
    }
    if word.contains(['/', '.', '\\']) {
        return None;
    }
    Some(Language::detect(format!("x.{word}"), "")).filter(|&l| l != Language::PlainText)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_query_compiles() {
        let ids = Language::ALL.into_iter().map(Id::Of).chain([Id::MarkdownInline]);
        let wrong: Vec<_> = ids.filter_map(|id| Some((id, build(id)?.err()?))).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
