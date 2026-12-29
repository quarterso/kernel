use super::more;
use std::path::Path;

/// How a language writes comments, for [`crate::Buffer::toggle_comment`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommentStyle {
    /// Starts a comment that runs to the end of the line.
    pub line: Option<&'static str>,
    /// Opens and closes a comment that can span lines.
    pub block: Option<(&'static str, &'static str)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Language {
    Rust,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Json,
    Toml,
    Yaml,
    Html,
    Css,
    C,
    Cpp,
    Go,
    Java,
    Bash,
    Markdown,
    Verilog,
    SystemVerilog,
    Vhdl,
    Assembly,
    Sql,
    Makefile,
    Spice,
    CSharp, Kotlin, Swift, Ruby, Php, Scala, Zig, Lua, Haskell, OCaml, Elixir, Erlang, Dart, R, Julia, Nix,
    PowerShell, Groovy, Svelte, Vue, Astro, GraphQl, Prisma, Proto, Solidity, Elm, Gleam, Clojure, Lisp, EmacsLisp,
    Scheme, Pascal, D, Odin, GdScript, Qml, ObjectiveC, Matlab, Fortran, Ada, DeviceTree, Kconfig, Glsl, Hlsl,
    Wgsl, LinkerScript, StructuredText, GCode, Pio, Tcl, CMake, Meson, Ninja, Starlark, Just, Docker, Hcl, Bicep,
    Xml, Ini, Diff, Ignore, Latex, Scss, Batch, Fish, Vim, FSharp, Nim, Crystal, Cobol, Thrift, CapnProto, Rego,
    Dot, Mermaid, OpenQasm,
    #[default]
    PlainText,
}

use Language::*;

impl Language {
    pub const ALL: [Language; 101] = [
        Rust, Python, JavaScript, TypeScript, Tsx, Json, Toml, Yaml, Html, Css, C, Cpp, Go, Java, Bash, Markdown,
        Verilog, SystemVerilog, Vhdl, Assembly, Sql, Makefile, Spice,
        CSharp, Kotlin, Swift, Ruby, Php, Scala, Zig, Lua, Haskell, OCaml, Elixir, Erlang, Dart, R, Julia, Nix,
        PowerShell, Groovy, Svelte, Vue, Astro, GraphQl, Prisma, Proto, Solidity, Elm, Gleam, Clojure, Lisp,
        EmacsLisp, Scheme, Pascal, D, Odin, GdScript, Qml, ObjectiveC, Matlab, Fortran, Ada, DeviceTree, Kconfig,
        Glsl, Hlsl, Wgsl, LinkerScript, StructuredText, GCode, Pio, Tcl, CMake, Meson, Ninja, Starlark, Just,
        Docker, Hcl, Bicep, Xml, Ini, Diff, Ignore, Latex, Scss, Batch, Fish, Vim, FSharp, Nim, Crystal, Cobol,
        Thrift, CapnProto, Rego, Dot, Mermaid, OpenQasm,
        PlainText,
    ];

    /// The language of a file by its name, and by its first line when the name says nothing.
    pub fn detect(path: impl AsRef<Path>, first_line: &str) -> Language {
        let name = path.as_ref().file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        let by_name = match name.as_str() {
            "makefile" | "gnumakefile" | "bsdmakefile" => Some(Makefile),
            "cargo.lock" | "uv.lock" | "poetry.lock" | "pipfile" => Some(Toml),
            ".bashrc" | ".bash_profile" | ".bash_aliases" | ".profile" | ".zshrc" | ".zshenv" | ".zprofile" => Some(Bash),
            ".clang-format" | ".clang-tidy" => Some(Yaml),
            ".prettierrc" | ".babelrc" | ".eslintrc" => Some(Json),
            // A Go module file, not a SPICE model.
            "go.mod" | "go.sum" => Some(PlainText),
            // Three languages share this ending. Objective-C says so at once; of the rest, engineers have MATLAB.
            n if n.ends_with(".m") && ["#import", "#include", "@", "//", "/*"].iter().any(|s| first_line.trim_start().starts_with(s)) => Some(ObjectiveC),
            n if n == ".env" || n.starts_with(".env.") => Some(Bash),
            "flake.lock" | "composer.lock" | ".swcrc" | ".jshintrc" => Some(Json),
            n => more::by_file(n),
        };
        by_name
            .or_else(|| name.rsplit_once('.').and_then(|(_, ext)| Self::by_extension(ext).or_else(|| more::by_extension(ext))))
            .or_else(|| Self::by_first_line(first_line))
            .unwrap_or(PlainText)
    }

    fn by_extension(ext: &str) -> Option<Language> {
        Some(match ext {
            "rs" => Rust,
            "py" | "pyw" | "pyi" => Python,
            "js" | "mjs" | "cjs" | "jsx" => JavaScript,
            "ts" | "mts" | "cts" => TypeScript,
            "tsx" => Tsx,
            "json" | "jsonc" | "geojson" | "ipynb" | "webmanifest" => Json,
            "toml" => Toml,
            "yaml" | "yml" | "cff" => Yaml,
            "html" | "htm" | "xhtml" => Html,
            "css" => Css,
            "c" | "h" | "cl" => C,
            "cpp" | "cc" | "cxx" | "c++" | "hpp" | "hh" | "hxx" | "h++" | "ipp" | "ino" | "pde" | "cu" | "cuh" | "metal" | "tpp" | "inl" | "cppm" | "ixx" => Cpp,
            "go" => Go,
            "java" => Java,
            "sh" | "bash" | "zsh" | "ksh" | "ebuild" | "bats" => Bash,
            "md" | "markdown" | "mdx" | "rmd" | "qmd" => Markdown,
            "v" | "vh" => Verilog,
            "sv" | "svh" => SystemVerilog,
            "vhd" | "vhdl" => Vhdl,
            "s" | "asm" | "nasm" => Assembly,
            "sql" => Sql,
            "mk" | "mak" => Makefile,
            "cir" | "ckt" | "sp" | "spi" | "spice" | "net" | "sub" | "subckt" | "lib" | "mod" | "mdl" => Spice,
            "txt" | "text" | "log" => PlainText,
            _ => return None,
        })
    }

    fn by_first_line(line: &str) -> Option<Language> {
        let line = line.trim_start_matches('\u{feff}').trim().to_lowercase();
        if let Some(command) = line.strip_prefix("#!") {
            // The program is the last part of the path, or the next word after env and its options.
            let program = command
                .split_whitespace()
                .map(|w| w.rsplit('/').next().unwrap_or(w))
                .find(|w| *w != "env" && !w.starts_with('-') && !w.contains('='))?;
            return match program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
                "python" | "pypy" | "uv" => Some(Python),
                "sh" | "bash" | "zsh" | "ksh" | "dash" => Some(Bash),
                "node" | "nodejs" | "bun" => Some(JavaScript),
                "deno" | "ts-node" | "tsx" => Some(TypeScript),
                "make" | "gmake" => Some(Makefile),
                "ruby" => Some(Ruby),
                "php" => Some(Php),
                "lua" | "luajit" => Some(Lua),
                "perl" => None,
                "rscript" => Some(R),
                "julia" => Some(Julia),
                "pwsh" => Some(PowerShell),
                "elixir" => Some(Elixir),
                "tclsh" | "wish" => Some(Tcl),
                "fish" => Some(Fish),
                "groovy" => Some(Groovy),
                _ => None,
            };
        }
        if line.starts_with("<?xml") {
            return Some(Xml);
        }
        (line.starts_with("<!doctype html") || line.starts_with("<html")).then_some(Html)
    }

    pub fn name(self) -> &'static str {
        match self {
            Rust => "Rust",
            Python => "Python",
            JavaScript => "JavaScript",
            TypeScript => "TypeScript",
            Tsx => "TSX",
            Json => "JSON",
            Toml => "TOML",
            Yaml => "YAML",
            Html => "HTML",
            Css => "CSS",
            C => "C",
            Cpp => "C++",
            Go => "Go",
            Java => "Java",
            Bash => "Shell",
            Markdown => "Markdown",
            Verilog => "Verilog",
            SystemVerilog => "SystemVerilog",
            Vhdl => "VHDL",
            Assembly => "Assembly",
            Sql => "SQL",
            Makefile => "Makefile",
            Spice => "SPICE",
            PlainText => "Plain text",
            _ => more::of(self).map_or("", |i| i.name),
        }
    }

    /// The word the language server protocol has for it.
    pub fn id(self) -> &'static str {
        match self {
            Rust => "rust",
            Python => "python",
            JavaScript => "javascript",
            TypeScript => "typescript",
            Tsx => "typescriptreact",
            Json => "json",
            Toml => "toml",
            Yaml => "yaml",
            Html => "html",
            Css => "css",
            C => "c",
            Cpp => "cpp",
            Go => "go",
            Java => "java",
            Bash => "shellscript",
            Markdown => "markdown",
            Verilog => "verilog",
            SystemVerilog => "systemverilog",
            Vhdl => "vhdl",
            Assembly => "asm",
            Sql => "sql",
            Makefile => "makefile",
            Spice => "spice",
            PlainText => "plaintext",
            _ => more::of(self).map_or("", |i| i.id),
        }
    }

    pub fn comment_style(self) -> CommentStyle {
        let (line, block) = match self {
            Rust | JavaScript | TypeScript | Tsx | C | Cpp | Go | Java | Verilog | SystemVerilog | Json => {
                (Some("//"), Some(("/*", "*/")))
            }
            Python | Toml | Yaml | Bash | Makefile => (Some("#"), None),
            // GNU as and RISC-V tools take both of these. NASM wants `;`, which no one enum value can know.
            Assembly => (Some("#"), Some(("/*", "*/"))),
            Html | Markdown => (None, Some(("<!--", "-->"))),
            Css => (None, Some(("/*", "*/"))),
            Vhdl => (Some("--"), Some(("/*", "*/"))),
            Sql => (Some("--"), Some(("/*", "*/"))),
            Spice => (Some("*"), None),
            PlainText => (None, None),
            _ => return more::of(self).map(more::Info::comments).unwrap_or_default(),
        };
        CommentStyle { line, block }
    }

    /// The pairs to close while typing. A quote that has another use in the language is left out: `'a` in Rust,
    /// `8'hFF` and `` `define `` in Verilog, an apostrophe in prose.
    pub fn auto_pairs(self) -> &'static [(char, char)] {
        const ALL: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\''), ('`', '`')];
        const QUOTES: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\'')];
        const DOUBLE: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}'), ('"', '"')];
        const BRACKETS: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}')];
        match self {
            JavaScript | TypeScript | Tsx | Go | Bash => ALL,
            Python | Json | Toml | Yaml | Html | Css | C | Cpp | Java | Sql | Makefile => QUOTES,
            Rust | Verilog | SystemVerilog | Vhdl | Assembly | Spice => DOUBLE,
            Markdown | PlainText => BRACKETS,
            _ if more::of(self).is_some_and(|i| i.single) => QUOTES,
            _ => DOUBLE,
        }
    }

    /// Line ends that ask for one more indent on the next line. Open brackets always do.
    pub fn indent_after(self) -> &'static [&'static str] {
        match self {
            Python | Yaml => &[":"],
            Verilog | SystemVerilog => &["begin"],
            Vhdl => &["begin", "is", "then", "else", "loop", "generate"],
            Bash => &["then", "do", "else"],
            _ => more::of(self).map_or(&[], |i| i.after),
        }
    }

    pub(crate) fn wants_tabs(self) -> bool {
        matches!(self, Go | Makefile | DeviceTree | Kconfig | Just)
    }
}
