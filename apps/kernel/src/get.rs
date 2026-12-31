//! How to get a program that a project needs and this computer lacks. Kernel never installs by itself: a person
//! presses a button, sees the line, and it runs in their own terminal with the system's own installer.

/// The installers a line can be for, the best first on each system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// winget, by the id of the package.
    Winget,
    Brew,
    Apt,
    /// On any system that has the tool named here.
    Npm,
    Cargo,
    Uv,
    Go,
    Rustup,
    Dotnet,
    Gem,
}
use By::*;

/// Program, what it is, and how to get it.
type Row = (&'static str, &'static str, &'static [(By, &'static str)]);

const ALL: &[Row] = &[
    // Language servers
    ("clangd", "errors and completion for C and C++", &[(Winget, "LLVM.LLVM"), (Brew, "llvm"), (Apt, "clangd")]),
    ("rust-analyzer", "errors and completion for Rust", &[(Rustup, "rust-analyzer")]),
    ("basedpyright-langserver", "errors and completion for Python", &[(Uv, "basedpyright"), (Npm, "basedpyright")]),
    // TypeScript 7 has no `tsserver`, which this server is made of.
    ("typescript-language-server", "errors and completion for TypeScript and JavaScript", &[(Npm, "typescript@6 typescript-language-server")]),
    ("gopls", "errors and completion for Go", &[(Go, "golang.org/x/tools/gopls@latest")]),
    ("bash-language-server", "errors and completion for shell scripts", &[(Npm, "bash-language-server")]),
    ("yaml-language-server", "errors and completion for YAML", &[(Npm, "yaml-language-server")]),
    ("vscode-json-language-server", "errors and completion for JSON, HTML and CSS", &[(Npm, "vscode-langservers-extracted")]),
    ("csharp-ls", "errors and completion for C#", &[(Dotnet, "csharp-ls")]),
    ("ruby-lsp", "errors and completion for Ruby", &[(Gem, "ruby-lsp")]),
    ("intelephense", "errors and completion for PHP", &[(Npm, "intelephense")]),
    ("zls", "errors and completion for Zig", &[(Winget, "zigtools.zls"), (Brew, "zls")]),
    ("lua-language-server", "errors and completion for Lua", &[(Winget, "LuaLS.lua-language-server"), (Brew, "lua-language-server")]),
    ("jdtls", "errors and completion for Java", &[(Brew, "jdtls")]),
    ("neocmakelsp", "errors and completion for CMake", &[(Cargo, "neocmakelsp"), (Brew, "neocmakelsp")]),
    ("docker-langserver", "errors and completion for Dockerfiles", &[(Npm, "dockerfile-language-server-nodejs")]),
    ("terraform-ls", "errors and completion for Terraform", &[(Winget, "Hashicorp.TerraformLanguageServer"), (Brew, "hashicorp/tap/terraform-ls")]),
    ("svelteserver", "errors and completion for Svelte", &[(Npm, "svelte-language-server")]),
    ("vue-language-server", "errors and completion for Vue", &[(Npm, "@vue/language-server")]),
    ("fortls", "errors and completion for Fortran", &[(Uv, "fortls")]),
    ("texlab", "errors and completion for LaTeX", &[(Winget, "LaTeX.TexLab"), (Brew, "texlab")]),
    ("taplo", "errors and completion for TOML", &[(Cargo, "taplo-cli --locked --features lsp"), (Brew, "taplo")]),
    ("marksman", "links and headings in Markdown", &[(Winget, "Artempyanykh.Marksman"), (Brew, "marksman")]),
    ("asm-lsp", "what each instruction does, in assembly", &[(Cargo, "asm-lsp")]),
    ("svls", "errors for Verilog and SystemVerilog", &[(Cargo, "svls")]),
    ("dts-lsp", "errors and completion for devicetree", &[(Cargo, "dts-lsp")]),
    ("ginko_ls", "errors and completion for devicetree", &[(Cargo, "ginko_ls")]),
    // What builds and runs
    ("make", "runs a Makefile", &[(Apt, "make"), (Winget, "ezwinports.make")]),
    ("clang", "builds C and C++", &[(Winget, "LLVM.LLVM"), (Apt, "clang")]),
    ("valgrind", "finds mistakes with memory", &[(Apt, "valgrind")]),
    ("cmake", "builds a CMake project", &[(Winget, "Kitware.CMake"), (Brew, "cmake"), (Apt, "cmake")]),
    ("ninja", "builds fast", &[(Winget, "Ninja-build.Ninja"), (Brew, "ninja"), (Apt, "ninja-build")]),
    ("meson", "builds a Meson project", &[(Winget, "mesonbuild.meson"), (Brew, "meson"), (Apt, "meson")]),
    ("cargo", "builds Rust", &[(Winget, "Rustlang.Rustup"), (Brew, "rustup"), (Apt, "rustup")]),
    ("npm", "runs JavaScript projects", &[(Winget, "OpenJS.NodeJS.LTS"), (Brew, "node"), (Apt, "nodejs npm")]),
    ("pnpm", "runs JavaScript projects", &[(Npm, "pnpm")]),
    ("yarn", "runs JavaScript projects", &[(Npm, "yarn")]),
    ("bun", "runs JavaScript projects", &[(Winget, "Oven-sh.Bun"), (Npm, "bun")]),
    ("deno", "runs TypeScript", &[(Winget, "DenoLand.Deno"), (Brew, "deno")]),
    ("uv", "Python and its packages", &[(Winget, "astral-sh.uv"), (Brew, "uv")]),
    ("python", "runs Python", &[(Winget, "Python.Python.3.13"), (Apt, "python3"), (Brew, "python")]),
    ("go", "builds Go", &[(Winget, "GoLang.Go"), (Brew, "go"), (Apt, "golang-go")]),
    ("dotnet", "builds C# and F#", &[(Winget, "Microsoft.DotNet.SDK.10"), (Brew, "dotnet")]),
    ("zig", "builds Zig", &[(Winget, "zig.zig"), (Brew, "zig")]),
    ("just", "runs a justfile", &[(Winget, "Casey.Just"), (Brew, "just"), (Cargo, "just")]),
    ("task", "runs a Taskfile", &[(Winget, "Task.Task"), (Brew, "go-task")]),
    ("java", "runs Java", &[(Winget, "EclipseAdoptium.Temurin.21.JDK"), (Brew, "openjdk"), (Apt, "default-jdk")]),
    ("mvn", "builds Maven projects", &[(Brew, "maven"), (Apt, "maven")]),
    ("php", "runs PHP", &[(Winget, "PHP.PHP.8.4"), (Brew, "php"), (Apt, "php-cli")]),
    ("ruby", "runs Ruby", &[(Winget, "RubyInstallerTeam.RubyWithDevKit.3.4"), (Brew, "ruby"), (Apt, "ruby-full")]),
    ("terraform", "plans and makes cloud machines", &[(Winget, "Hashicorp.Terraform"), (Brew, "hashicorp/tap/terraform")]),
    // Boards and chips
    ("pio", "PlatformIO: builds and loads firmware for 1,000 boards", &[(Uv, "platformio"), (Brew, "platformio")]),
    ("arduino-cli", "builds and loads Arduino sketches", &[(Winget, "ArduinoSA.CLI"), (Brew, "arduino-cli")]),
    ("west", "Zephyr's own tool", &[(Uv, "west")]),
    ("cargo-embed", "loads Rust onto a board and shows its log", &[(Cargo, "probe-rs-tools --locked")]),
    ("picotool", "loads a program onto a Raspberry Pi Pico", &[(Brew, "picotool")]),
    ("openocd", "talks to a chip through a debug probe", &[(Brew, "open-ocd"), (Apt, "openocd")]),
    ("arm-none-eabi-gcc", "builds for Arm chips", &[(Winget, "Arm.GnuArmEmbeddedToolchain"), (Brew, "gcc-arm-embedded"), (Apt, "gcc-arm-none-eabi")]),
    ("qemu-system-arm", "runs Arm firmware with no board", &[(Brew, "qemu"), (Apt, "qemu-system-arm")]),
    ("qemu-system-aarch64", "runs 64-bit Arm programs with no board", &[(Brew, "qemu"), (Apt, "qemu-system-arm")]),
    ("qemu-system-riscv32", "runs RISC-V firmware with no board", &[(Brew, "qemu"), (Apt, "qemu-system-misc")]),
    ("qemu-system-riscv64", "runs RISC-V firmware with no board", &[(Brew, "qemu"), (Apt, "qemu-system-misc")]),
    ("verilator", "checks and simulates Verilog", &[(Brew, "verilator"), (Apt, "verilator")]),
    ("iverilog", "simulates Verilog", &[(Brew, "icarus-verilog"), (Apt, "iverilog")]),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Get {
    pub program: String,
    pub does: String,
    /// What runs in the terminal.
    pub line: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Windows,
    Mac,
    Linux,
}

impl System {
    pub fn here() -> System {
        if cfg!(windows) {
            System::Windows
        } else if cfg!(target_os = "macos") {
            System::Mac
        } else {
            System::Linux
        }
    }
}

/// How to get a program here. `has` says whether a program is on this computer: the line is one whose own
/// installer is there. `None` when Kernel does not know a sure way.
pub fn get(program: &str, on: System, has: impl Fn(&str) -> bool) -> Option<Get> {
    let (name, does, ways) = ALL.iter().find(|r| r.0 == program)?;
    let line = ways.iter().find_map(|(by, what)| {
        let (tool, line) = match by {
            Winget if on == System::Windows => ("winget", format!("winget install --exact --id {what}")),
            Brew if on != System::Windows => ("brew", format!("brew install {what}")),
            Apt if on == System::Linux => ("apt-get", format!("sudo apt-get install {what}")),
            Winget | Brew | Apt => return None,
            // On Linux and the Mac the folder for everyone often needs an administrator. `~/.local` is the person's own,
            // and Kernel looks there.
            Npm if on == System::Windows => ("npm", format!("npm install --global {what}")),
            Npm => ("npm", format!("npm install --global --prefix \"$HOME/.local\" {what}")),
            Cargo => ("cargo", format!("cargo install {what}")),
            Uv => ("uv", format!("uv tool install {what}")),
            Go => ("go", format!("go install {what}")),
            Rustup => ("rustup", format!("rustup component add {what}")),
            Dotnet => ("dotnet", format!("dotnet tool install --global {what}")),
            Gem => ("gem", format!("gem install {what}")),
        };
        has(tool).then_some(line)
    })?;
    Some(Get { program: name.to_string(), does: does.to_string(), line })
}

/// The program that a task's line starts with, past `sudo`, settings and folders.
pub fn program_of(line: &str) -> Option<&str> {
    let mut words = line.split_whitespace().skip_while(|w| *w == "sudo" || w.contains('=') && !w.contains('/'));
    let first = words.next()?;
    let plain = first.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c));
    let program = plain.then_some(first)?;
    // Parts of the shell are always there.
    (!matches!(program, "cd" | "echo" | "export" | "set" | "if" | "for" | "test" | "true" | "source" | "exec" | ".")).then(|| match (program, words.next()) {
        ("cargo", Some("embed")) => "cargo-embed",
        _ => program,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_system_gets_its_own_line() {
        let line = |p: &str, on, has: &[&str]| get(p, on, |t| has.contains(&t)).map(|g| g.line);
        assert_eq!(line("cmake", System::Windows, &["winget", "brew"]).as_deref(), Some("winget install --exact --id Kitware.CMake"));
        assert_eq!(line("cmake", System::Mac, &["brew"]).as_deref(), Some("brew install cmake"));
        assert_eq!(line("cmake", System::Linux, &["apt-get"]).as_deref(), Some("sudo apt-get install cmake"));
        assert_eq!(line("basedpyright-langserver", System::Linux, &["npm"]).as_deref(), Some("npm install --global --prefix \"$HOME/.local\" basedpyright"), "the second way when the first has no installer");
        assert_eq!(line("cmake", System::Windows, &[]), None);
        assert_eq!(line("valgrind", System::Mac, &["brew"]), None, "there is none for a Mac, and that is not hidden");
        assert_eq!(line("no-such", System::Mac, &["brew"]), None);
    }

    #[test]
    fn a_line_says_which_program_it_needs() {
        assert_eq!(program_of("pio run --target upload"), Some("pio"));
        assert_eq!(program_of("CC=clang make all"), Some("make"));
        assert_eq!(program_of("cargo embed --release"), Some("cargo-embed"));
        for not in ["./run.sh", "cd a && make", "\"C:/a b/c.exe\" x", "", "echo hi", "vendor/bin/phpunit"] {
            assert_eq!(program_of(not), None, "{not}");
        }
    }

    #[test]
    fn no_program_is_listed_twice_and_no_line_can_hold_a_second_command() {
        let mut names: Vec<_> = ALL.iter().map(|r| r.0).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
        assert!(ALL.iter().flat_map(|r| r.2).all(|(_, w)| w.chars().all(|c| c.is_ascii_alphanumeric() || " -_./@+".contains(c))));
    }
}
