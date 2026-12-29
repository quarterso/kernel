//! The rest of the languages, as a table: one line has all there is to know about each. A language with a grammar is
//! coloured from the grammar's own rules; one without is read by `simple`, which knows its words and its comments.

use super::simple::Words;
use super::{CommentStyle, Language};
use Language::*;

pub(super) struct Info {
    pub language: Language,
    pub name: &'static str,
    /// The word the language server protocol has for it.
    pub id: &'static str,
    /// File endings, apart from each other by spaces.
    pub ext: &'static str,
    /// Whole file names in small letters. One that ends with `*` is how a name begins.
    pub files: &'static str,
    pub line: Option<&'static str>,
    pub block: Option<(&'static str, &'static str)>,
    /// Whether `'` is a quote here.
    pub single: bool,
    /// Line ends that ask for one more indent.
    pub after: &'static [&'static str],
    pub words: Option<Words>,
}

const C: Option<(&str, &str)> = Some(("/*", "*/"));

const fn info(language: Language, name: &'static str, id: &'static str, ext: &'static str, files: &'static str, line: Option<&'static str>, block: Option<(&'static str, &'static str)>, single: bool) -> Info {
    Info { language, name, id, ext, files, line, block, single, after: &[], words: None }
}

const fn after(i: Info, after: &'static [&'static str]) -> Info {
    Info { after, ..i }
}

const fn words(i: Info, keywords: &'static str, types: &'static str) -> Info {
    let w = Words { keywords, types, any_case: false, command: None, section: None };
    Info { words: Some(w), ..i }
}

const fn tune(i: Info, any_case: bool, command: Option<char>, section: Option<&'static str>) -> Info {
    match i.words {
        Some(w) => Info { words: Some(Words { any_case, command, section, ..w }), ..i },
        None => i,
    }
}

pub(super) const MORE: &[Info] = &[
    // ---------- software
    info(CSharp, "C#", "csharp", "cs csx cake", "", Some("//"), C, true),
    info(Kotlin, "Kotlin", "kotlin", "kt kts", "", Some("//"), C, true),
    info(Swift, "Swift", "swift", "swift", "", Some("//"), C, false),
    after(info(Ruby, "Ruby", "ruby", "rb rake gemspec ru podspec", "gemfile rakefile podfile fastfile brewfile vagrantfile guardfile", Some("#"), None, true), &["do", "then", "else"]),
    info(Php, "PHP", "php", "php phtml php3 php4 php5", "", Some("//"), C, true),
    info(Scala, "Scala", "scala", "scala sc sbt", "", Some("//"), C, true),
    info(Zig, "Zig", "zig", "zig zon", "", Some("//"), None, true),
    after(info(Lua, "Lua", "lua", "lua luau rockspec", "", Some("--"), Some(("--[[", "]]")), true), &["then", "do", "else"]),
    after(info(Haskell, "Haskell", "haskell", "hs hsc", "", Some("--"), Some(("{-", "-}")), false), &["where", "do", "of"]),
    after(info(OCaml, "OCaml", "ocaml", "ml mli mll mly", "", None, Some(("(*", "*)")), false), &["=", "->", "struct", "begin"]),
    after(info(Elixir, "Elixir", "elixir", "ex exs", "mix.lock", Some("#"), None, true), &["do", "->", "else"]),
    after(info(Erlang, "Erlang", "erlang", "erl hrl", "rebar.config", Some("%"), None, true), &["->", "of"]),
    info(Dart, "Dart", "dart", "dart", "", Some("//"), C, true),
    info(R, "R", "r", "r rprofile", ".rprofile", Some("#"), None, true),
    after(info(Julia, "Julia", "julia", "jl", "", Some("#"), Some(("#=", "=#")), false), &["do", "else"]),
    info(Nix, "Nix", "nix", "nix", "", Some("#"), C, false),
    info(PowerShell, "PowerShell", "powershell", "ps1 psm1 psd1", "", Some("#"), Some(("<#", "#>")), true),
    info(Groovy, "Groovy", "groovy", "groovy gradle gvy nf", "jenkinsfile", Some("//"), C, true),
    info(Svelte, "Svelte", "svelte", "svelte", "", None, Some(("<!--", "-->")), true),
    info(Vue, "Vue", "vue", "vue", "", None, Some(("<!--", "-->")), true),
    info(Astro, "Astro", "astro", "astro", "", None, Some(("<!--", "-->")), true),
    info(GraphQl, "GraphQL", "graphql", "graphql gql graphqls", "", Some("#"), None, false),
    info(Prisma, "Prisma", "prisma", "prisma", "", Some("//"), None, false),
    info(Proto, "Protocol Buffers", "proto", "proto", "", Some("//"), C, true),
    info(Solidity, "Solidity", "solidity", "sol", "", Some("//"), C, true),
    info(Elm, "Elm", "elm", "elm", "", Some("--"), Some(("{-", "-}")), false),
    info(Gleam, "Gleam", "gleam", "gleam", "", Some("//"), None, false),
    info(Clojure, "Clojure", "clojure", "clj cljs cljc edn bb", "", Some(";"), None, false),
    info(Lisp, "Common Lisp", "commonlisp", "lisp lsp asd", "", Some(";"), Some(("#|", "|#")), false),
    info(EmacsLisp, "Emacs Lisp", "elisp", "el", ".emacs", Some(";"), None, false),
    info(Scheme, "Scheme", "scheme", "scm ss rkt sld", "", Some(";"), Some(("#|", "|#")), false),
    after(info(Pascal, "Pascal", "pascal", "pas pp dpr lpr", "", Some("//"), Some(("{", "}")), true), &["begin", "then", "do", "else"]),
    info(D, "D", "d", "d di", "", Some("//"), C, true),
    info(Odin, "Odin", "odin", "odin", "", Some("//"), C, true),
    after(info(GdScript, "GDScript", "gdscript", "gd", "", Some("#"), None, true), &[":"]),
    info(Qml, "QML", "qml", "qml", "", Some("//"), C, true),
    info(ObjectiveC, "Objective-C", "objective-c", "mm", "", Some("//"), C, true),
    // ---------- science and older engineering code
    after(info(Matlab, "MATLAB", "matlab", "m", "", Some("%"), Some(("%{", "%}")), false), &["else", "otherwise"]),
    after(info(Fortran, "Fortran", "fortran", "f90 f95 f03 f08 f for f77 ftn", "", Some("!"), None, true), &["then", "else"]),
    after(info(Ada, "Ada", "ada", "adb ads gpr", "", Some("--"), None, false), &["is", "begin", "then", "loop", "else"]),
    // ---------- embedded, hardware and graphics
    info(DeviceTree, "Devicetree", "dts", "dts dtsi dtso overlay", "", Some("//"), C, false),
    info(Kconfig, "Kconfig", "kconfig", "", "kconfig kconfig*", Some("#"), None, true),
    info(Glsl, "GLSL", "glsl", "glsl vert frag geom comp tesc tese rgen rchit rmiss", "", Some("//"), C, false),
    info(Hlsl, "HLSL", "hlsl", "hlsl hlsli fx cginc compute", "", Some("//"), C, false),
    info(Wgsl, "WGSL", "wgsl", "wgsl", "", Some("//"), C, false),
    words(info(LinkerScript, "Linker script", "ld", "ld lds lcf x icf sct", "", None, C, false), "SECTIONS MEMORY ENTRY OUTPUT_FORMAT OUTPUT_ARCH PROVIDE PROVIDE_HIDDEN KEEP SORT SORT_BY_NAME ASSERT INCLUDE INPUT GROUP PHDRS VERSION EXTERN AT ALIGN ADDR LOADADDR SIZEOF ORIGIN LENGTH BYTE SHORT LONG QUAD FILL CONSTANT DEFINED MAX MIN EXCLUDE_FILE COMMON define symbol region place in block keep", "org len o l ORG LEN"),
    tune(words(info(StructuredText, "Structured Text", "st", "st iecst scl exp", "", Some("//"), Some(("(*", "*)")), true), "PROGRAM END_PROGRAM FUNCTION END_FUNCTION FUNCTION_BLOCK END_FUNCTION_BLOCK VAR VAR_INPUT VAR_OUTPUT VAR_IN_OUT VAR_GLOBAL VAR_EXTERNAL VAR_TEMP END_VAR CONSTANT RETAIN AT IF THEN ELSIF ELSE END_IF CASE OF END_CASE FOR TO BY DO END_FOR WHILE END_WHILE REPEAT UNTIL END_REPEAT EXIT RETURN AND OR XOR NOT MOD TRUE FALSE TYPE END_TYPE STRUCT END_STRUCT METHOD END_METHOD CONFIGURATION END_CONFIGURATION RESOURCE END_RESOURCE TASK WITH", "BOOL BYTE WORD DWORD LWORD SINT INT DINT LINT USINT UINT UDINT ULINT REAL LREAL TIME DATE STRING ARRAY TON TOF TP CTU CTD R_TRIG F_TRIG"), true, None, None),
    tune(words(info(GCode, "G-code", "gcode", "gcode nc ngc tap cnc gco", "", Some(";"), Some(("(", ")")), false), "", ""), true, None, None),
    words(info(Pio, "RP2040 PIO", "pio", "pio", "", Some(";"), C, false), "jmp wait in out push pull mov irq set nop side iffull ifempty block noblock pin gpio clear nowait prev next", "pins x y null isr osr pindirs pc exec status"),
    words(info(Tcl, "Tcl", "tcl", "tcl xdc sdc tk do", "", Some("#"), None, false), "proc set if else elseif while for foreach return break continue switch catch error expr puts source package require namespace eval global variable upvar uplevel list lappend lindex llength string regexp regsub open close array dict incr unset exec after create_clock set_property get_ports get_pins get_cells create_project add_files launch_runs set_input_delay set_output_delay set_false_path", ""),
    info(CMake, "CMake", "cmake", "cmake", "cmakelists.txt", Some("#"), Some(("#[[", "]]")), false),
    words(info(Meson, "Meson", "meson", "", "meson.build meson_options.txt meson.options", Some("#"), None, true), "if elif else endif foreach endforeach and or not in break continue true false", "project executable library static_library shared_library dependency subdir include_directories files custom_target configure_file install_headers test import find_program declare_dependency meson get_option"),
    words(info(Ninja, "Ninja", "ninja", "ninja", "", Some("#"), None, false), "rule build default pool include subninja command deps depfile description generator restat rspfile", ""),
    info(Starlark, "Starlark", "starlark", "bzl bazel star", "build build.bazel workspace workspace.bazel module.bazel tiltfile", Some("#"), None, true),
    words(info(Just, "Just", "just", "just", "justfile .justfile", Some("#"), None, true), "set alias export import mod if else shell dotenv-load positional-arguments", "env_var justfile_directory os arch"),
    // ---------- settings and what runs elsewhere
    info(Docker, "Dockerfile", "dockerfile", "dockerfile containerfile", "dockerfile dockerfile.* containerfile containerfile.*", Some("#"), None, true),
    info(Hcl, "HCL", "terraform", "tf tfvars hcl nomad", "", Some("#"), C, false),
    info(Bicep, "Bicep", "bicep", "bicep bicepparam", "", Some("//"), C, true),
    info(Xml, "XML", "xml", "xml xsd xsl xslt svg xaml csproj fsproj vbproj vcxproj props targets nuspec plist launch urdf xacro sdf storyboard xib ui qrc uvprojx ewp cproject project mxml resx config wsdl rss kml gpx", ".cproject .project .classpath", None, Some(("<!--", "-->")), true),
    info(Ini, "INI", "ini", "ini cfg conf properties ioc desktop service timer socket inf reg editorconfig eds", ".editorconfig .gitconfig .npmrc .pylintrc platformio.ini sdkconfig sdkconfig.*", Some("#"), None, false),
    info(Diff, "Diff", "diff", "diff patch", "", None, None, false),
    words(info(Ignore, "Ignore list", "ignore", "gitignore dockerignore", ".gitignore .dockerignore .gitattributes .npmignore .eslintignore .prettierignore codeowners", Some("#"), None, false), "", ""),
    tune(words(info(Latex, "LaTeX", "latex", "tex sty cls bib ltx", "", Some("%"), None, false), "", ""), false, Some('\\'), Some("\\section \\subsection \\subsubsection \\chapter \\part \\paragraph")),
    info(Scss, "SCSS", "scss", "scss sass less", "", Some("//"), C, true),
    tune(words(info(Batch, "Batch", "bat", "bat cmd", "", Some("rem"), None, false), "echo set setlocal endlocal if else not exist defined errorlevel for in do goto call exit pause cd pushd popd shift start copy xcopy del move mkdir md rmdir rd type find findstr off on", ""), true, None, None),
    words(info(Fish, "Fish", "fish", "fish", "", Some("#"), None, true), "function end if else switch case for in while begin and or not return break continue set echo test argparse string math source", ""),
    words(info(Vim, "Vim script", "vim", "vim", ".vimrc .gvimrc", Some("\""), None, true), "if elseif else endif for endfor while endwhile function endfunction return let unlet set setlocal call execute autocmd augroup command nnoremap inoremap vnoremap noremap map nmap imap vmap syntax highlight colorscheme filetype plugin source abort try catch endtry", ""),
    words(info(FSharp, "F#", "fsharp", "fs fsx fsi", "", Some("//"), Some(("(*", "*)")), false), "abstract and as assert base begin class default delegate do done downcast downto elif else end exception extern false finally fixed for fun function global if in inherit inline interface internal lazy let match member module mutable namespace new null of open or override private public rec return static struct then to true try type upcast use val void when while with yield async task seq", "int float string bool char byte decimal double unit list option array seq obj int64 uint32 float32"),
    after(words(info(Nim, "Nim", "nim", "nim nims nimble", "", Some("#"), Some(("#[", "]#")), false), "addr and as asm bind block break case cast concept const continue converter defer discard distinct div do elif else end enum except export finally for from func if import in include interface is isnot iterator let macro method mixin mod nil not notin object of or out proc ptr raise ref return shl shr static template try tuple type using var when while xor yield true false", "int float string bool char byte seq array set cstring int8 int16 int32 int64 uint8 uint16 uint32 uint64 float32 float64"), &[":", "="]),
    after(words(info(Crystal, "Crystal", "crystal", "cr", "", Some("#"), None, false), "abstract alias annotation as begin break case class def do else elsif end ensure enum extend false for fun if in include instance_sizeof lib loop macro module next nil of out pointerof private protected require rescue return self select sizeof struct super then true type typeof uninitialized union unless until verbatim when while with yield", "Int32 Int64 UInt8 UInt32 Float64 String Bool Char Array Hash Nil"), &["do", "then", "else"]),
    tune(words(info(Cobol, "COBOL", "cobol", "cob cbl cpy cobol", "", Some("*>"), None, true), "identification division program-id environment data working-storage section procedure pic picture value occurs times redefines perform until varying move to add subtract multiply divide compute giving if else end-if evaluate when end-evaluate display accept call using stop run goback open close read write input output file fd select assign copy exec sql end-exec end-perform not and or is equal greater less than linkage", ""), true, None, None),
    words(info(Thrift, "Thrift", "thrift", "thrift", "", Some("//"), C, true), "namespace include struct union exception enum service extends typedef const required optional oneway throws void async", "bool byte i8 i16 i32 i64 double string binary map set list"),
    words(info(CapnProto, "Cap'n Proto", "capnp", "capnp", "", Some("#"), None, false), "struct union group enum interface const annotation using import extends", "Void Bool Int8 Int16 Int32 Int64 UInt8 UInt16 UInt32 UInt64 Float32 Float64 Text Data List AnyPointer"),
    words(info(Rego, "Rego", "rego", "rego", "", Some("#"), None, false), "package import as default else false true not null some with if in contains every", ""),
    words(info(Dot, "Graphviz", "dot", "dot gv", "", Some("//"), C, false), "graph digraph subgraph node edge strict", "label shape color style rankdir fillcolor fontname fontsize"),
    words(info(Mermaid, "Mermaid", "mermaid", "mmd mermaid", "", Some("%%"), None, false), "graph flowchart sequenceDiagram classDiagram stateDiagram erDiagram gantt pie journey gitGraph mindmap timeline subgraph end participant actor as loop alt else opt par and note over left right of title section class state direction", ""),
    words(info(OpenQasm, "OpenQASM", "qasm", "qasm", "", Some("//"), C, false), "OPENQASM include qreg creg qubit bit gate measure barrier reset if else for while def return opaque", "int uint float angle bool U CX h x y z s t cx ccx rx ry rz u1 u2 u3"),
];

pub(super) fn of(l: Language) -> Option<&'static Info> {
    MORE.iter().find(|i| i.language == l)
}

pub(super) fn by_file(name: &str) -> Option<Language> {
    MORE.iter().find(|i| i.files.split(' ').filter(|f| !f.is_empty()).any(|f| f == name || f.strip_suffix('*').is_some_and(|f| name.starts_with(f)))).map(|i| i.language)
}

pub(super) fn by_extension(ext: &str) -> Option<Language> {
    MORE.iter().find(|i| i.ext.split(' ').any(|e| !e.is_empty() && e == ext)).map(|i| i.language)
}

impl Info {
    pub fn comments(&self) -> CommentStyle {
        CommentStyle { line: self.line, block: self.block }
    }
}
