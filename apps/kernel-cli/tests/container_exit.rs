//! Row 27: a build inside a pinned container. `docker` is a stand-in that knows one image, checks its words and runs the build
//! in the folder that it is given as /work. Where a real Docker runs, the same is done with an image that is made here of one
//! program, so nothing is downloaded.
#![cfg(target_os = "linux")]

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const PIN: &str = "ghcr.io/lab/arm-gcc@sha256:1111111111111111111111111111111111111111111111111111111111111111";

/// It keeps its words in `docker.said`. `$0.has` is there when the image is on the computer.
const DOCKER: &str = r#"#!/bin/sh
echo "$@" >> "$0.said"
image=ghcr.io/lab/arm-gcc@sha256:1111111111111111111111111111111111111111111111111111111111111111
case "$1" in
image) test "$3" = "$image" && test -e "$0.has" || { echo "Error: No such image: $3" >&2; exit 1; }
    echo '[{"Id":"sha256:2222","RepoDigests":["ghcr.io/lab/arm-gcc@sha256:'$(cat "$0.has")'"]}]' ;;
pull) printf 1111111111111111111111111111111111111111111111111111111111111111 > "$0.has" ;;
run) while test "$1" != "$image"; do
        case "$1" in type=bind,*) w=${1#type=bind,source=}; w=${w%,target=/work} ;; esac
        shift
    done
    shift
    cd "$w" && exec "$@" ;;
esac
"#;

/// One test at a time: a script that one test is still writing is "busy" when another test starts a program.
static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn row_27_a_project_is_built_inside_a_pinned_container() {
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if common::no_arm_gcc() {
        return;
    }
    let p = Project::new("container", &[("main.c", "int main(void) { for (;;) {} }\n")]);
    let bin = p.base.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("docker"), DOCKER).unwrap();
    std::fs::set_permissions(bin.join("docker"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let build = |more: &[&str], image: &str, command: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["container-build", "--image", image]).args(more).arg("--").args(command).current_dir(&p.root).env("XDG_CONFIG_HOME", p.base.join("config")).env("PATH", &path).output().unwrap();
        let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        println!("{out}");
        (o.status.code().unwrap(), out)
    };
    let said = || std::fs::read_to_string(bin.join("docker.said")).unwrap_or_default();
    let gcc = ["arm-none-eabi-gcc", "-mcpu=cortex-m4", "-mthumb", "-nostdlib", "-Wl,-e,main", "main.c", "-o", "fw.elf"];
    // Not pinned, or not whole: refused.
    for image in ["ghcr.io/lab/arm-gcc:12", "ghcr.io/lab/arm-gcc", "ghcr.io/lab/arm-gcc@sha256:1111", "--privileged@sha256:1111111111111111111111111111111111111111111111111111111111111111"] {
        assert_eq!(build(&["--yes"], image, &gcc).0, 2, "{image}");
    }
    // Shown first; not in a folder that is not trusted.
    let (code, out) = build(&[], PIN, &gcc);
    assert!(code == 5 && out.contains("--network none") && out.contains(&format!("type=bind,source={},target=/work", p.root.display())), "{out}");
    assert_eq!(build(&["--yes"], PIN, &gcc).0, 2);
    assert_eq!(said(), "");
    p.trust();
    // The image is not here: it is not fetched without a word.
    let (code, out) = build(&["--yes"], PIN, &gcc);
    assert!(code == 5 && out.contains("--pull fetches it") && !said().contains("pull ghcr"), "{out}");
    let (code, out) = build(&["--yes", "--pull", "--artifact", "fw.elf", "--record", "build.txt"], PIN, &gcc);
    assert_eq!(code, 0, "{out}");
    let words = said();
    let last = words.lines().last().unwrap();
    assert!(last.starts_with("run --rm --pull never --security-opt no-new-privileges --network none --user ") && last.contains(" --workdir /work ghcr.io/lab/arm-gcc@sha256:1111") && last.ends_with("-o fw.elf"), "{last}");
    let sum = run("sha256sum", &["fw.elf"], &p.root)[..64].to_string();
    assert!(out.contains(&format!("fw.elf: SHA-256 {sum}")), "{out}");
    assert_eq!(p.read("build.txt"), format!("image: {PIN}\ncommand: {}\nnetwork: none\nsha256 of fw.elf: {sum}\n", gcc.join(" ")));
    // The build fails; it does not write the artifact; the image under the name is another one.
    assert_eq!(build(&["--yes"], PIN, &["sh", "-c", "exit 4"]).0, 3);
    let (code, out) = build(&["--yes", "--artifact", "fw.elf"], PIN, &["true"]);
    assert!(code == 3 && out.contains("fw.elf is from before") && !out.contains("PASS"), "{out}");
    // A command that ends well and was not asked for a file has built nothing that is known.
    let (code, out) = build(&["--yes"], PIN, &["true"]);
    assert!(code == 5 && !out.contains("PASS"), "{out}");
    std::fs::write(bin.join("docker.has"), "3".repeat(64)).unwrap();
    let (code, out) = build(&["--yes"], PIN, &gcc);
    assert!(code == 3 && out.contains("does not have the digest"), "{out}");
}

#[test]
fn a_real_docker_builds_in_an_image_that_is_made_here() {
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !Command::new("docker").arg("version").output().is_ok_and(|o| o.status.success()) {
        println!("skipped: no Docker runs here");
        return;
    }
    let p = Project::new("container-real", &[("tool.c", "#include <stdio.h>\nint main(void) { FILE *i = fopen(\"in.txt\", \"r\"), *o = fopen(\"out.txt\", \"w\"); int c; if (!i || !o) return 1; while ((c = fgetc(i)) != EOF) fputc(c + 1, o); return fclose(o); }\n"), ("in.txt", "HAL")]);
    p.trust();
    run("gcc", &["-static", "tool.c", "-o", "tool"], &p.root);
    run("tar", &["-cf", "image.tar", "tool"], &p.root);
    let id = run("docker", &["import", "image.tar"], &p.root).trim().to_string();
    let args = ["container-build", "--image", id.as_str(), "--artifact", "out.txt", "--yes", "--", "/tool"];
    let (code, out) = p.cli(&args);
    run("docker", &["image", "rm", &id], &p.root);
    assert_eq!(code, 0, "{out}");
    assert_eq!(p.read("out.txt"), "IBM");
}

/// The build makes no program, only a link to one of this computer. It passed, with the SHA-256 of /bin/sh as that of the build.
#[test]
fn a_link_out_of_the_project_is_no_artifact() {
    let _one = ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let p = Project::new("container-link", &[]);
    let bin = p.base.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("docker"), DOCKER).unwrap();
    std::fs::set_permissions(bin.join("docker"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(bin.join("docker.has"), "1".repeat(64)).unwrap();
    p.trust();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let build = |more: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(["container-build", "--image", PIN, "--yes", "--artifact", "fw.elf", "--record", "build.txt", "--"]).args(more).current_dir(&p.root).env("XDG_CONFIG_HOME", p.base.join("config")).env("PATH", &path).output().unwrap();
        (o.status.code().unwrap(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    let (code, out) = build(&["ln", "-s", "/bin/sh", "fw.elf"]);
    assert!(code == 3 && out.contains("made no fw.elf") && !out.contains("PASS") && !p.root.join("build.txt").exists(), "{out}");
    // A link to a file that the build made in the project is one.
    std::fs::remove_file(p.root.join("fw.elf")).unwrap();
    let (code, out) = build(&["sh", "-c", "echo 1 > fw-1.elf && ln -s fw-1.elf fw.elf"]);
    assert!(code == 0 && out.contains("PASS"), "{out}");
}
