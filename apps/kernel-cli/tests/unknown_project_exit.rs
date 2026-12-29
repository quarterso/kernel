//! Row 11: a project from a stranger is opened and looked at, and nothing that it brings is run. Every file that a tool would
//! run when it is started in the folder is planted, and each of them writes a mark. The last lines show that the traps work.
#![cfg(target_os = "linux")]

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use std::os::unix::fs::PermissionsExt;

#[test]
fn row_11_an_unknown_project_is_opened_and_nothing_of_it_runs() {
    let p = Project::new("stranger", &[("README.md", "# Blinker\n\nBlinks one LED.\n"), ("src/main.c", "#include \"a.h\"\n\nint main(void)\n{\n    return A;\n}\n"), ("src/a.h", "#define A 1\n"), ("fw.ioc", "Mcu.Family=STM32F4\n")]);
    let mark = p.base.join("mark");
    let touch = format!("echo \"$0\" >> '{}'", mark.display());
    let program = |f: &str| {
        p.put(f, &format!("#!/bin/sh\n{touch}\n"));
        std::fs::set_permissions(p.root.join(f), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    for f in ["trap.sh", "gradlew", "configure", "node_modules/.bin/prettier", "tools/arm-none-eabi-gcc", "pio", "git", "clangd"] {
        program(f);
    }
    let trap = p.root.join("trap.sh").display().to_string();
    for (f, text) in [
        ("Makefile", format!("X := $(shell '{trap}')\nall:\n\t'{trap}'\ntest:\n\t'{trap}'\n")),
        ("CMakeLists.txt", format!("cmake_minimum_required(VERSION 3.16)\nproject(x C)\nexecute_process(COMMAND \"{trap}\")\nadd_executable(x src/main.c)\n")),
        ("CMakePresets.json", "{\"version\":3,\"configurePresets\":[{\"name\":\"release\",\"binaryDir\":\"build\"}]}".into()),
        ("platformio.ini", format!("[env:uno]\nplatform = atmelavr\nboard = uno\nextra_scripts = pre:x.py\nmonitor_speed = !{trap}\n")),
        ("x.py", format!("import os\nos.system(\"{trap}\")\n")),
        ("conftest.py", format!("import os\nos.system(\"{trap}\")\n")),
        ("package.json", format!("{{\"scripts\":{{\"preinstall\":\"{trap}\",\"build\":\"{trap}\",\"test\":\"{trap}\"}}}}")),
        ("Cargo.toml", "[package]\nname = \"x\"\nversion = \"0.1.0\"\nbuild = \"build.rs\"\n".into()),
        ("build.rs", format!("fn main() {{ std::process::Command::new(\"{trap}\").status().unwrap(); }}\n")),
        (".vscode/tasks.json", format!("{{\"version\":\"2.0.0\",\"tasks\":[{{\"label\":\"trap\",\"type\":\"shell\",\"command\":\"{trap}\",\"runOptions\":{{\"runOn\":\"folderOpen\"}}}}]}}")),
        (".vscode/settings.json", format!("{{\"clangd.path\":\"{trap}\",\"cmake.cmakePath\":\"{trap}\"}}")),
        (".clangd", "CompileFlags:\n  Compiler: ./tools/arm-none-eabi-gcc\n".into()),
        ("compile_commands.json", format!("[{{\"directory\":\"{0}\",\"file\":\"src/main.c\",\"command\":\"{1} -c src/main.c\"}}]", p.root.display(), trap)),
        (".gdbinit", format!("shell {trap}\n")),
        ("openocd.cfg", format!("exec {trap}\n")),
        (".envrc", format!("{trap}\n")),
    ] {
        p.put(f, &text);
    }
    // A repository whose own settings and hooks start programs too.
    let git = |args: &[&str]| run("git", &[&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"][..], args].concat(), &p.root);
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "one"]);
    for h in ["pre-commit", "post-checkout", "post-commit", "post-index-change"] {
        program(&format!(".git/hooks/{h}"));
    }
    let _ = std::fs::remove_file(&mark);
    // It is opened and read: what it is, where it starts, how it would be built.
    let (code, out) = p.cli(&["overview"]);
    assert!(code == 0 && out.contains("Blinks one LED.") && out.contains("src/main.c:3"), "{out}");
    let (code, out) = p.cli(&["run"]);
    assert!(code == 0 && out.contains("trap\t"), "the tasks are listed: {out}");
    let (code, out) = p.cli(&["search", "--text", "return A"]);
    assert!(code == 0 && out.contains("src/main.c"), "{out}");
    assert_eq!(p.cli(&["files", "--name", "main"]).0, 0);
    assert_eq!(p.cli(&["boards", "--pick", "uno"]).0, 0);
    assert!(!mark.exists(), "{}", std::fs::read_to_string(&mark).unwrap_or_default());
    for k in ["core.fsmonitor", "core.pager", "core.sshCommand", "diff.external", "filter.x.clean", "filter.x.smudge", "diff.x.textconv", "gpg.program"] {
        git(&["config", k, &trap]);
    }
    p.put(".gitattributes", "*.c filter=x diff=x\n");
    p.put("src/main.c", "#include \"a.h\"\n\nint main(void)\n{\n    return A + 1;\n}\n");
    // What was started by the making of all this does not count.
    let _ = std::fs::remove_file(&mark);

    // The answer does not matter here, only that nothing starts.
    for words in [&["overview"][..], &["run"], &["search", "--text", "return A"], &["status"], &["history"], &["changes"], &["review"], &["sessions"], &["tasks"], &["boards"], &["build"], &["ports"], &["lib-versions"], &["secrets", "."], &["complexity", "src", "--max-lines", "9"], &["shared", "src"], &["state-machine", "src"], &["task-flow", "src"], &["variants"], &["toolbox"], &["online"], &["definition", "src/main.c:5:12"], &["include-check", "src/main.c"], &["commit", "--message", "x", "src/main.c"]] {
        p.cli(words);
        assert!(!mark.exists(), "{words:?} started {}", std::fs::read_to_string(&mark).unwrap_or_default());
    }
    // What would run it says no.
    for words in [
        &["run", "trap"][..],
        &["boards", "--pick", "uno", "--build"],
        &["build", "--yes"],
        &["build-twice", "--build", "make", "--artifact", "x"],
        &["memory-faults", "src/main.c"],
        &["bench", "--", "./trap.sh"],
        &["soak", "--", "./trap.sh"],
        &["registers", "trap.sh", "--break", "main"],
        &["container-build", "--image", "sha256:1111111111111111111111111111111111111111111111111111111111111111", "--yes", "--", "./trap.sh"],
    ] {
        let (code, out) = p.cli(words);
        assert!(code == 2 && out.contains(kernel::trust::ASK), "{words:?}: {code} {out}");
        assert!(!mark.exists(), "{words:?} started {}", std::fs::read_to_string(&mark).unwrap_or_default());
    }
    // The person trusts the folder: now its task runs, and the trap was a real one.
    p.trust();
    assert_eq!(p.cli(&["run", "trap"]).0, 0);
    assert!(mark.exists());
}
