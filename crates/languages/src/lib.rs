//! The grammars of the less common languages. They are most of what the apps weigh, and most people never open such a
//! file, so they are a library of their own beside the program.

use tree_sitter_language::LanguageFn;

/// A grammar by the name of its crate.
pub fn language(name: &str) -> Option<LanguageFn> {
    Some(match name {
        "ada" => tree_sitter_ada::LANGUAGE,
        "astro_next" => tree_sitter_astro_next::LANGUAGE,
        "bicep" => tree_sitter_bicep::LANGUAGE,
        "c_sharp" => tree_sitter_c_sharp::LANGUAGE,
        "clojure_orchard" => tree_sitter_clojure_orchard::LANGUAGE,
        "commonlisp" => tree_sitter_commonlisp::LANGUAGE_COMMONLISP,
        "d" => tree_sitter_d::LANGUAGE,
        "dart" => tree_sitter_dart::LANGUAGE,
        "elisp" => tree_sitter_elisp::LANGUAGE,
        "elixir" => tree_sitter_elixir::LANGUAGE,
        "elm" => tree_sitter_elm::LANGUAGE,
        "erlang" => tree_sitter_erlang::LANGUAGE,
        "fortran" => tree_sitter_fortran::LANGUAGE,
        "gdscript" => tree_sitter_gdscript::LANGUAGE,
        "gleam" => tree_sitter_gleam::LANGUAGE,
        "glsl" => tree_sitter_glsl::LANGUAGE_GLSL,
        "graphql" => tree_sitter_graphql::LANGUAGE,
        "groovy" => tree_sitter_groovy::LANGUAGE,
        "haskell" => tree_sitter_haskell::LANGUAGE,
        "hcl" => tree_sitter_hcl::LANGUAGE,
        "hlsl" => tree_sitter_hlsl::LANGUAGE_HLSL,
        "julia" => tree_sitter_julia::LANGUAGE,
        "kotlin_ng" => tree_sitter_kotlin_ng::LANGUAGE,
        "lua" => tree_sitter_lua::LANGUAGE,
        "matlab" => tree_sitter_matlab::LANGUAGE,
        "nix" => tree_sitter_nix::LANGUAGE,
        "objc" => tree_sitter_objc::LANGUAGE,
        "ocaml" => tree_sitter_ocaml::LANGUAGE_OCAML,
        "odin" => tree_sitter_odin::LANGUAGE,
        "pascal" => tree_sitter_pascal::LANGUAGE,
        "php" => tree_sitter_php::LANGUAGE_PHP,
        "powershell" => tree_sitter_powershell::LANGUAGE,
        "prisma_io" => tree_sitter_prisma_io::LANGUAGE,
        "proto" => tree_sitter_proto::LANGUAGE,
        "qmljs" => tree_sitter_qmljs::LANGUAGE,
        "r" => tree_sitter_r::LANGUAGE,
        "ruby" => tree_sitter_ruby::LANGUAGE,
        "scala" => tree_sitter_scala::LANGUAGE,
        "scheme" => tree_sitter_scheme::LANGUAGE,
        "sequel" => tree_sitter_sequel::LANGUAGE,
        "solidity" => tree_sitter_solidity::LANGUAGE,
        "starlark" => tree_sitter_starlark::LANGUAGE,
        "svelte_ng" => tree_sitter_svelte_ng::LANGUAGE,
        "swift" => tree_sitter_swift::LANGUAGE,
        "systemverilog" => tree_sitter_systemverilog::LANGUAGE,
        "vhdl" => tree_sitter_vhdl::LANGUAGE,
        "wgsl_bevy" => tree_sitter_wgsl_bevy::LANGUAGE,
        "xml" => tree_sitter_xml::LANGUAGE_XML,
        "zig" => tree_sitter_zig::LANGUAGE,
        _ => return None,
    })
}

/// The same for a program that loads this library: the grammar's own function, which takes nothing and gives its
/// tables, or null for a name it does not have.
///
/// # Safety
/// `name` points to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quarter_language(name: *const u8, len: usize) -> *const () {
    // SAFETY: the caller gives a name and its length.
    let name = unsafe { std::slice::from_raw_parts(name, len) };
    std::str::from_utf8(name).ok().and_then(language).map_or(std::ptr::null(), |f| f.into_raw() as *const ())
}
