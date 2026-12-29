//! Which server speaks for which language, and where it is installed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::launch;
use crate::paths::split_wsl;

/// How to start one language server. Make your own for a server that is not in the list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ServerSpec {
    /// A short name to show and to keep in settings, such as "clangd".
    pub id: String,
    /// A program name to look for, or a full path.
    pub program: String,
    pub args: Vec<String>,
    /// Language ids as the protocol writes them, such as "c" or "shellscript".
    pub language_ids: Vec<String>,
    /// What to tell a person who does not have it.
    pub install_hint: String,
}

/// The servers for a language, best first. Use the first one that [`find`] finds.
pub fn servers_for(language_id: &str) -> Vec<ServerSpec> {
    all_servers().into_iter().filter(|spec| spec.language_ids.iter().any(|id| id == language_id)).collect()
}

/// Every server this crate knows, clangd first.
pub fn all_servers() -> Vec<ServerSpec> {
    let clangd = if cfg!(windows) {
        "In WSL: sudo apt install clangd. On Windows: winget install LLVM.LLVM"
    } else if cfg!(target_os = "macos") {
        "xcode-select --install"
    } else {
        "sudo apt install clangd"
    };
    let spec = |id: &str, program: &str, args: &[&str], languages: &[&str], hint: &str| ServerSpec {
        id: id.into(),
        program: program.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        language_ids: languages.iter().map(|language| language.to_string()).collect(),
        install_hint: hint.into(),
    };
    vec![
        // `--log=error`: by default clangd logs every request. `--pch-storage=memory`: no large
        // temporary files on the disk for each open file.
        spec(
            "clangd",
            "clangd",
            &["--background-index", "--clang-tidy", "--log=error", "--pch-storage=memory"],
            &["c", "cpp", "objective-c", "objective-cpp", "cuda-cpp"],
            clangd,
        ),
        spec("rust-analyzer", "rust-analyzer", &[], &["rust"], "rustup component add rust-analyzer"),
        spec("basedpyright", "basedpyright-langserver", &["--stdio"], &["python"], "uv tool install basedpyright"),
        spec("pyright", "pyright-langserver", &["--stdio"], &["python"], "npm install -g pyright"),
        spec(
            "typescript-language-server",
            "typescript-language-server",
            &["--stdio"],
            &["typescript", "typescriptreact", "javascript", "javascriptreact"],
            "npm install -g typescript@6 typescript-language-server",
        ),
        spec("gopls", "gopls", &[], &["go", "gomod", "gowork"], "go install golang.org/x/tools/gopls@latest"),
        spec(
            "verible",
            "verible-verilog-ls",
            &[],
            &["systemverilog", "verilog"],
            "Download a release from github.com/chipsalliance/verible and put its bin folder on PATH",
        ),
        spec("svls", "svls", &[], &["systemverilog", "verilog"], "cargo install svls"),
        spec(
            "bash-language-server",
            "bash-language-server",
            &["start"],
            &["shellscript"],
            "npm install -g bash-language-server",
        ),
        spec(
            "json",
            "vscode-json-language-server",
            &["--stdio"],
            &["json", "jsonc"],
            "npm install -g vscode-langservers-extracted",
        ),
        spec("yaml", "yaml-language-server", &["--stdio"], &["yaml"], "npm install -g yaml-language-server"),
        spec("html", "vscode-html-language-server", &["--stdio"], &["html"], "npm install -g vscode-langservers-extracted"),
        spec("css", "vscode-css-language-server", &["--stdio"], &["css", "scss"], "npm install -g vscode-langservers-extracted"),
        spec("csharp-ls", "csharp-ls", &[], &["csharp"], "dotnet tool install -g csharp-ls"),
        spec("jdtls", "jdtls", &[], &["java"], "brew install jdtls"),
        spec("kotlin-lsp", "kotlin-lsp", &["--stdio"], &["kotlin"], "brew install JetBrains/utils/kotlin-lsp"),
        spec("ruby-lsp", "ruby-lsp", &[], &["ruby"], "gem install ruby-lsp"),
        spec("intelephense", "intelephense", &["--stdio"], &["php"], "npm install -g intelephense"),
        spec("sourcekit-lsp", "sourcekit-lsp", &[], &["swift", "objective-c"], "It comes with Swift and with Xcode"),
        spec("zls", "zls", &[], &["zig"], "Download it from github.com/zigtools/zls for your version of Zig"),
        spec("lua-language-server", "lua-language-server", &[], &["lua"], "brew install lua-language-server"),
        spec("hls", "haskell-language-server-wrapper", &["--lsp"], &["haskell"], "ghcup install hls"),
        spec("ocamllsp", "ocamllsp", &[], &["ocaml"], "opam install ocaml-lsp-server"),
        spec("elixir-ls", "elixir-ls", &[], &["elixir"], "brew install elixir-ls"),
        spec("elp", "elp", &["server"], &["erlang"], "Download it from github.com/WhatsApp/erlang-language-platform"),
        spec("dart", "dart", &["language-server", "--protocol=lsp"], &["dart"], "It comes with Dart and with Flutter"),
        spec("gleam", "gleam", &["lsp"], &["gleam"], "It comes with Gleam"),
        spec("metals", "metals", &[], &["scala"], "coursier install metals"),
        spec("nixd", "nixd", &[], &["nix"], "nix profile install nixpkgs#nixd"),
        spec("fsautocomplete", "fsautocomplete", &[], &["fsharp"], "dotnet tool install -g fsautocomplete"),
        spec("ada", "ada_language_server", &[], &["ada"], "Download it from github.com/AdaCore/ada_language_server"),
        spec("fortls", "fortls", &["--notify_init"], &["fortran"], "uv tool install fortls"),
        spec("vhdl_ls", "vhdl_ls", &[], &["vhdl"], "Download it from github.com/VHDL-LS/rust_hdl"),
        spec("asm-lsp", "asm-lsp", &[], &["asm"], "cargo install asm-lsp"),
        spec("dts-lsp", "dts-lsp", &[], &["dts"], "cargo install dts-lsp"),
        spec("ginko", "ginko_ls", &[], &["dts"], "cargo install ginko_ls"),
        spec("glsl_analyzer", "glsl_analyzer", &[], &["glsl"], "Download it from github.com/nolanderc/glsl_analyzer"),
        spec("wgsl-analyzer", "wgsl-analyzer", &[], &["wgsl"], "Download it from github.com/wgsl-analyzer/wgsl-analyzer"),
        spec("neocmakelsp", "neocmakelsp", &["stdio"], &["cmake"], "cargo install neocmakelsp"),
        spec("docker", "docker-langserver", &["--stdio"], &["dockerfile"], "npm install -g dockerfile-language-server-nodejs"),
        spec("terraform-ls", "terraform-ls", &["serve"], &["terraform"], "brew install hashicorp/tap/terraform-ls"),
        spec("svelte", "svelteserver", &["--stdio"], &["svelte"], "npm install -g svelte-language-server"),
        spec("texlab", "texlab", &[], &["latex"], "brew install texlab"),
        spec("taplo", "taplo", &["lsp", "stdio"], &["toml"], "cargo install taplo-cli --locked --features lsp"),
        spec("marksman", "marksman", &["server"], &["markdown"], "brew install marksman"),
        spec("solidity", "nomicfoundation-solidity-language-server", &["--stdio"], &["solidity"], "npm install -g @nomicfoundation/solidity-language-server"),
        spec("elm", "elm-language-server", &[], &["elm"], "npm install -g @elm-tooling/elm-language-server"),
        spec("prisma", "prisma-language-server", &["--stdio"], &["prisma"], "npm install -g @prisma/language-server"),
        spec("ols", "ols", &[], &["odin"], "Build it from github.com/DanielGavin/ols"),
        spec("qmlls", "qmlls", &[], &["qml"], "It comes with Qt 6"),
        spec("nimlangserver", "nimlangserver", &[], &["nim"], "nimble install nimlangserver"),
    ]
}

/// Looks on PATH, then in the folders installers use (an app started from the Dock has almost no
/// PATH), then, on Windows, in the default WSL distribution. A server in WSL comes back as
/// `\\wsl.localhost\Ubuntu\usr\bin\clangd`, which [`crate::Client`] knows how to run.
///
/// The WSL step can take seconds the first time after a restart, because WSL has to start. Do not
/// call this on the window's thread on Windows.
pub fn find(spec: &ServerSpec) -> Option<PathBuf> {
    find_here(spec).or_else(|| find_in_wsl(spec, None))
}

/// The server for a project in `root`. A project inside WSL gets that distribution's server and
/// never a Windows one, because only the first sees its compiler and headers.
pub fn find_for(spec: &ServerSpec, root: &Path) -> Option<PathBuf> {
    match split_wsl(&root.to_string_lossy()) {
        Some((distro, share, _)) if cfg!(windows) => find_in_wsl(spec, Some((distro, share))),
        _ => find(spec),
    }
}

fn find_here(spec: &ServerSpec) -> Option<PathBuf> {
    let program = Path::new(&spec.program);
    if program.components().count() > 1 {
        return (program.is_file() || split_wsl(&spec.program).is_some()).then(|| program.to_path_buf());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        // Apple's /usr/bin/clangd is a stub that opens an install window. The real one is in
        // `usual_folders`.
        .filter(|dir| !cfg!(target_os = "macos") || dir != Path::new("/usr/bin"))
        .chain(usual_folders())
        .find_map(|dir| program_in(&dir, &spec.program))
}

fn program_in(dir: &Path, name: &str) -> Option<PathBuf> {
    if dir.as_os_str().is_empty() {
        return None; // An empty PATH entry means the current folder, which is the student's project.
    }
    // npm puts a script for Unix next to the `.cmd`. Windows cannot run the first.
    let endings: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    endings.iter().map(|ending| dir.join(format!("{name}{ending}"))).find(|path| runs(path))
}

#[cfg(unix)]
pub(crate) fn runs(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
pub(crate) fn runs(path: &Path) -> bool {
    path.is_file()
}

/// `~` is the person's folder. `*` is any one name, and the newest version comes first.
const UNIX_FOLDERS: &[&str] = &[
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/opt/homebrew/opt/llvm/bin",
    "/usr/local/opt/llvm/bin",
    "/Library/Developer/CommandLineTools/usr/bin",
    "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin",
    "~/.local/bin",
    "~/.cargo/bin",
    "~/go/bin",
    "~/.volta/bin",
    "~/.bun/bin",
    "~/.npm-global/bin",
    "~/.nvm/versions/node/*/bin",
    "/usr/lib/llvm-*/bin",
    "/snap/bin",
    // What the VS Code clangd extension downloaded.
    "~/.config/Code/User/globalStorage/llvm-vs-code-extensions.vscode-clangd/install/*/*/bin",
    "~/Library/Application Support/Code/User/globalStorage/llvm-vs-code-extensions.vscode-clangd/install/*/*/bin",
];

const WINDOWS_FOLDERS: &[&str] = &[
    "C:/Program Files/LLVM/bin",
    "C:/msys64/ucrt64/bin",
    "C:/msys64/clang64/bin",
    "C:/msys64/mingw64/bin",
    "~/scoop/shims",
    "C:/ProgramData/chocolatey/bin",
    "~/.cargo/bin",
    "~/.local/bin",
    "~/go/bin",
    "~/AppData/Roaming/npm",
    "~/AppData/Local/Volta/bin",
    "~/AppData/Roaming/Code/User/globalStorage/llvm-vs-code-extensions.vscode-clangd/install/*/*/bin",
    "C:/Program Files/Microsoft Visual Studio/*/*/VC/Tools/Llvm/x64/bin",
];

/// The folders that exist. Also put on the server's own PATH, so a server that needs `node` or
/// `cargo` finds it when the app was started from an icon.
pub(crate) fn usual_folders() -> Vec<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let list = if cfg!(windows) { WINDOWS_FOLDERS } else { UNIX_FOLDERS };
    list.iter()
        .filter_map(|pattern| match pattern.strip_prefix("~/") {
            Some(rest) => Some((home.clone()?, rest)),
            None => Some((PathBuf::new(), *pattern)),
        })
        .flat_map(|(start, pattern)| matching(start, pattern))
        .collect()
}

fn matching(start: PathBuf, pattern: &str) -> Vec<PathBuf> {
    let Some((before, after)) = pattern.split_once('*') else {
        let path = start.join(pattern);
        return if path.is_dir() { vec![path] } else { Vec::new() };
    };
    let (folder, name) = before.rsplit_once('/').unwrap_or(("", before));
    let after = after.strip_prefix('/').unwrap_or(after);
    let folder = start.join(if folder.is_empty() { "." } else { folder });
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|item| item.file_name().to_string_lossy().starts_with(name))
        .map(|item| item.path())
        .collect();
    // By number, so llvm-18 comes before llvm-9.
    found.sort_by_key(|path| std::cmp::Reverse(numbers(&path.file_name().unwrap_or_default().to_string_lossy())));
    found.into_iter().flat_map(|path| matching(path, after)).collect()
}

fn numbers(name: &str) -> Vec<u64> {
    name.split(|c: char| !c.is_ascii_digit()).filter_map(|part| part.parse().ok()).collect()
}

/// Finds a program from a login shell, where the person's own PATH is set. `$0` is its name.
const WSL_LOOK: &str = r#"p=$(command -v "$0" || ls -d "$HOME"/.local/bin/"$0" "$HOME"/.cargo/bin/"$0" "$HOME"/go/bin/"$0" "$HOME"/.npm-global/bin/"$0" "$HOME"/.nvm/versions/node/*/bin/"$0" /usr/lib/llvm-*/bin/"$0" 2>/dev/null | tail -n 1); printf '\nfound:%s:%s\n' "$WSL_DISTRO_NAME" "$p""#;

fn find_in_wsl(spec: &ServerSpec, distro: Option<(String, String)>) -> Option<PathBuf> {
    if !cfg!(windows) || Path::new(&spec.program).components().count() > 1 {
        return None;
    }
    // Only finds are kept. After "not found" the person may go and install it.
    type Found = HashMap<(String, Option<String>), PathBuf>;
    static FOUND: Mutex<Option<Found>> = Mutex::new(None);
    let key = (spec.program.clone(), distro.as_ref().map(|(_, share)| share.clone()));
    let found = || FOUND.lock().unwrap_or_else(|broken| broken.into_inner());
    if let Some(path) = found().get_or_insert_default().get(&key) {
        return Some(path.clone());
    }
    let mut command = std::process::Command::new("wsl.exe");
    if let Some((name, _)) = &distro {
        command.args(["-d", name]);
    }
    command.args(["--exec", "/bin/sh", "-lc", WSL_LOOK, &spec.program]);
    let out = launch::output(command, Duration::from_secs(20))?;
    let (name, program) = wsl_answer(&out)?;
    let share = distro.map_or_else(|| format!(r"\\wsl.localhost\{name}"), |(_, share)| share);
    let path = PathBuf::from(format!("{share}{}", program.replace('/', "\\")));
    found().get_or_insert_default().insert(key, path.clone());
    Some(path)
}

fn wsl_answer(out: &str) -> Option<(&str, &str)> {
    let (name, path) = out.lines().rev().find_map(|line| line.strip_prefix("found:"))?.split_once(':')?;
    // A program under /mnt/c is a Windows one that WSL put on its PATH. It cannot run as a Linux one.
    (path.starts_with('/') && !path.starts_with("/mnt/") && !name.is_empty()).then_some((name, path.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clangd_is_first_and_every_language_has_a_server() {
        assert_eq!(all_servers()[0].id, "clangd");
        assert_eq!(servers_for("c")[0].id, "clangd");
        let python: Vec<_> = servers_for("python").into_iter().map(|s| s.id).collect();
        assert_eq!(python, ["basedpyright", "pyright"]);
        for language in ["cpp", "rust", "typescript", "javascript", "go", "verilog", "systemverilog", "shellscript", "json", "yaml"] {
            assert!(!servers_for(language).is_empty(), "{language}");
        }
        assert!(servers_for("cobol").is_empty());
    }

    #[test]
    fn newest_version_first_and_missing_folders_are_dropped() {
        let root = std::env::temp_dir().join(format!("quarter-lsp-find-{}", std::process::id()));
        for name in ["llvm-9/bin", "llvm-18/bin", "llvm-20", "other/bin"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        let found = matching(root.clone(), "llvm-*/bin");
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found, [root.join("llvm-18").join("bin"), root.join("llvm-9").join("bin")]);
    }

    #[test]
    fn reads_the_answer_from_wsl() {
        assert_eq!(wsl_answer("Hello from .profile\n\nfound:Ubuntu:/usr/bin/clangd\n"), Some(("Ubuntu", "/usr/bin/clangd")));
        assert_eq!(wsl_answer("\nfound:Ubuntu:\n"), None);
        assert_eq!(wsl_answer("\nfound:Ubuntu:/mnt/c/LLVM/bin/clangd\n"), None);
        assert_eq!(wsl_answer("Windows Subsystem for Linux has no installed distributions."), None);
    }

    #[test]
    fn a_missing_program_is_not_found() {
        let spec = ServerSpec { program: "no-such-language-server".into(), ..Default::default() };
        assert_eq!(find_here(&spec), None);
        let spec = ServerSpec { program: "/no/such/server".into(), ..Default::default() };
        assert_eq!(find(&spec), None);
    }
}
