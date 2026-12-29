//! Row 12: a project on another computer is opened, changed here, sent back and built there. The other computer is another
//! folder with its own home: `ssh` is a stand-in that leaves out its options and gives the command line to `sh`, as sshd gives
//! it to the shell of the person. Where this computer has an sshd that a person may start, the same goes over a real one too.
#![cfg(target_os = "linux")]

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Two {
    p: Project,
    /// The home of the person on the other computer.
    far: PathBuf,
    path: String,
}

impl Two {
    fn cli(&self, args: &[&str]) -> (i32, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("remote").args(args).current_dir(&self.p.root).env("XDG_CONFIG_HOME", self.p.base.join("config")).env("PATH", &self.path).output().unwrap();
        let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        println!("$ remote {}\n{out}", args.join(" "));
        (o.status.code().unwrap(), out)
    }

    fn there(&self, f: &str) -> String {
        std::fs::read_to_string(self.far.join("my work/fw").join(f)).unwrap_or_else(|e| panic!("{f}: {e}"))
    }

    fn write(&self, f: &str, t: &str) {
        let at = self.far.join("my work/fw").join(f);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, t).unwrap();
    }
}

fn two(name: &str) -> Two {
    let p = Project::new(name, &[]);
    let (far, bin) = (p.base.join("far"), p.base.join("bin"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("ssh"), format!("#!/bin/sh\nwhile test \"$1\" != --; do shift; done\nshift\ntest \"$1\" = me@lab || exit 255\nshift\nHOME='{0}'\nexport HOME\ncd \"$HOME\"\nexec sh -c \"$*\"\n", far.display())).unwrap();
    std::fs::set_permissions(bin.join("ssh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let t = Two { p, far, path };
    t.write("main.c", "int main(void) { return 1; }\n");
    t.write("inc/it's a \"name\" $x.h", "#define A 1\n");
    t.write("old.c", "int old;\n");
    t.write("build.sh", "mkdir -p build\narm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -nostdlib -Wl,-e,main main.c -o build/fw.elf\n");
    t.write(".git/config", "[core]\n");
    std::fs::write(t.far.join("my work/fw/data.bin"), (0..=255u8).cycle().take(70_001).collect::<Vec<u8>>()).unwrap();
    std::fs::set_permissions(t.far.join("my work/fw/build.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    t
}

#[test]
fn row_12_a_project_on_another_computer_is_worked_on_over_ssh() {
    if common::no_arm_gcc() {
        return;
    }
    let t = two("remote");
    let (code, out) = t.cli(&["open", "me@lab:~/my work/fw", "fw"]);
    assert!(code == 0 && out.contains("5 files of me@lab:~/my work/fw"), "{out}");
    assert_eq!(t.p.read("fw/inc/it's a \"name\" $x.h"), "#define A 1\n");
    assert!(std::fs::read(t.p.root.join("fw/data.bin")).unwrap() == std::fs::read(t.far.join("my work/fw/data.bin")).unwrap());
    assert!(!t.p.root.join("fw/.git").exists(), "what is skipped is not here");
    let (code, out) = t.cli(&["status", "fw"]);
    assert!(code == 0 && out.contains("Both sides are the same"), "{out}");

    // Changed, new and deleted here; then built there with one command, whose words and exit code come back.
    t.p.put("fw/main.c", "int main(void) { return x; }\n");
    let (code, out) = t.cli(&["run", "fw", "--", "./build.sh"]);
    assert!(code == 1 && out.contains("Sent: main.c") && out.contains("main.c:1:25: error"), "{out}");
    t.p.put("fw/main.c", "int main(void) { return 2; }\n");
    t.p.put("fw/src/new file.c", "int n;\n");
    std::fs::remove_file(t.p.root.join("fw/old.c")).unwrap();
    let (code, out) = t.cli(&["run", "fw", "--", "./build.sh", "&&", "echo built"]);
    assert!(code == 0 && out.contains("Sent: src/new file.c") && out.contains("Deleted there: old.c") && out.contains("built\n"), "{out}");
    assert_eq!((t.there("main.c").as_str(), t.there("src/new file.c").as_str()), ("int main(void) { return 2; }\n", "int n;\n"));
    assert!(!t.far.join("my work/fw/old.c").exists() && !t.far.join("my work/fw/main.c.kernel-part").exists());
    assert!(t.far.join("my work/fw/build.sh").metadata().unwrap().permissions().mode() & 0o111 != 0);
    // The program that came out of it.
    assert_eq!(t.cli(&["get", "fw", "build/fw.elf"]).0, 0);
    let elf = std::fs::read(t.p.root.join("fw/build/fw.elf")).unwrap();
    assert!(elf.starts_with(b"\x7fELF") && elf == std::fs::read(t.far.join("my work/fw/build/fw.elf")).unwrap());

    // Changed there: it is taken. Changed on both sides: neither is written over, and nothing is run on the wrong files.
    t.write("inc/b.h", "#define B 1\n");
    let (code, out) = t.cli(&["update", "fw"]);
    assert!(code == 0 && out.contains("Taken: inc/b.h") && t.p.read("fw/inc/b.h") == "#define B 1\n", "{out}");
    t.write("main.c", "int main(void) { return 30; }\n");
    t.p.put("fw/main.c", "int main(void) { return 4; }\n");
    t.p.put("fw/inc/b.h", "#define B 2\n");
    let (code, out) = t.cli(&["status", "fw"]);
    assert!(code == 3 && out.contains("Changed on both sides: main.c") && out.contains("Changed here: inc/b.h"), "{out}");
    let (code, out) = t.cli(&["run", "fw", "--", "touch", "ran"]);
    assert!(code == 3 && out.contains("not sent: main.c") && out.contains("Sent: inc/b.h") && !t.far.join("my work/fw/ran").exists(), "{out}");
    let (code, out) = t.cli(&["update", "fw"]);
    assert!(code == 3 && out.contains("the one here is kept: main.c"), "{out}");
    assert_eq!((t.there("main.c").as_str(), t.p.read("fw/main.c").as_str()), ("int main(void) { return 30; }\n", "int main(void) { return 4; }\n"));
    assert_eq!(t.there("inc/b.h"), "#define B 2\n");
    // The person makes both the same by hand.
    t.p.put("fw/main.c", "int main(void) { return 30; }\n");
    assert_eq!(t.cli(&["push", "fw"]).0, 0);
    assert_eq!(t.cli(&["status", "fw"]).0, 0);

    // A link is left out and said. No such folder, no such host, a host that is an option, a folder that is there already.
    std::os::unix::fs::symlink("main.c", t.far.join("my work/fw/link.c")).unwrap();
    let (code, out) = t.cli(&["update", "fw"]);
    assert!(code == 5 && out.contains("Not copied: link.c is a link"), "{out}");
    let (code, out) = t.cli(&["status", "fw"]);
    assert!(code == 5 && out.contains("Not copied: link.c is a link") && !out.contains("Both sides are the same"), "{out}");
    for (from, to) in [("me@lab:nowhere", "a"), ("me@gone:~/my work/fw", "a"), ("-oProxyCommand=id:x", "a"), ("me@lab:~/my work/fw", "fw")] {
        assert_eq!(t.cli(&["open", from, to]).0, 2, "{from}");
        assert!(!t.p.root.join("a").exists());
    }
    assert_eq!(t.cli(&["get", "fw", "../../secret"]).0, 2);
    assert_eq!(t.cli(&["push", "."]).0, 2, "a folder that was not opened so");
}

/// `get` wrote over a file that was made here and that nobody had sent. What it brought itself it may bring again.
#[test]
fn get_does_not_write_over_a_file_of_your_own() {
    let t = two("remote-get");
    assert_eq!(t.cli(&["open", "me@lab:~/my work/fw", "fw"]).0, 0);
    t.write("build/fw.map", "there 1\n");
    t.p.put("fw/build/fw.map", "mine\n");
    let (code, out) = t.cli(&["get", "fw", "build/fw.map"]);
    assert!(code == 2 && out.contains("is there already") && t.p.read("fw/build/fw.map") == "mine\n", "{out}");
    std::fs::remove_file(t.p.root.join("fw/build/fw.map")).unwrap();
    assert_eq!(t.cli(&["get", "fw", "build/fw.map"]).0, 0);
    t.write("build/fw.map", "there 2\n");
    assert_eq!(t.cli(&["get", "fw", "build/fw.map"]).0, 0);
    assert_eq!(t.p.read("fw/build/fw.map"), "there 2\n");
    t.p.put("fw/build/fw.map", "mine\n");
    t.write("build/fw.map", "there 3\n");
    let (code, out) = t.cli(&["get", "fw", "build/fw.map"]);
    assert!(code == 2 && out.contains("was changed here") && t.p.read("fw/build/fw.map") == "mine\n", "{out}");
}

/// A file and a folder of the project became links here. The files there stay, are named as not sent, and nothing is run on
/// them. A file that was deleted here is deleted there as ever.
#[test]
fn a_file_that_became_a_link_here_is_not_deleted_there() {
    let t = two("remote-link");
    t.write("src/drv/uart.c", "int uart;\n");
    assert_eq!(t.cli(&["open", "me@lab:~/my work/fw", "fw"]).0, 0);
    let here = t.p.root.join("fw");
    let shared = t.p.base.join("shared");
    std::fs::create_dir(&shared).unwrap();
    std::fs::rename(here.join("src"), shared.join("src")).unwrap();
    std::fs::rename(here.join("main.c"), shared.join("main.c")).unwrap();
    std::os::unix::fs::symlink(shared.join("src"), here.join("src")).unwrap();
    std::os::unix::fs::symlink(shared.join("main.c"), here.join("main.c")).unwrap();
    std::fs::remove_file(here.join("old.c")).unwrap();
    t.p.put("fw/new.c", "int n;\n");
    let (code, out) = t.cli(&["status", "fw"]);
    assert!(code == 5 && out.contains("Not compared: main.c") && out.contains("Not compared: src/drv/uart.c") && out.contains("Changed here: old.c") && !out.contains("Changed here: main.c"), "{out}");
    let (code, out) = t.cli(&["push", "fw"]);
    assert!(code == 5 && out.contains("Not sent, and not deleted there: main.c") && out.contains("Not sent, and not deleted there: src/drv/uart.c"), "{out}");
    assert!(out.contains("Sent: new.c") && out.contains("Deleted there: old.c") && !out.contains("Deleted there: main.c") && !out.contains("Deleted there: src"), "{out}");
    assert_eq!((t.there("main.c").as_str(), t.there("src/drv/uart.c").as_str()), ("int main(void) { return 1; }\n", "int uart;\n"));
    assert!(!t.far.join("my work/fw/old.c").exists());
    let (code, out) = t.cli(&["run", "fw", "--", "touch", "ran"]);
    assert!(code == 5 && out.contains("Nothing was run") && !t.far.join("my work/fw/ran").exists(), "{out}");

    // Changed there: nothing is written through the link, and the rest comes.
    t.write("main.c", "int main(void) { return 7; }\n");
    t.write("data.txt", "7\n");
    let (code, out) = t.cli(&["update", "fw"]);
    assert!(code == 3 && out.contains("it was not taken: main.c") && out.contains("Taken: data.txt"), "{out}");
    assert_eq!(std::fs::read_to_string(shared.join("main.c")).unwrap(), "int main(void) { return 1; }\n");

    // They stayed in the list: with the files themselves in their place, all goes on as before.
    std::fs::remove_file(here.join("src")).unwrap();
    std::fs::rename(shared.join("src"), here.join("src")).unwrap();
    std::fs::remove_file(here.join("main.c")).unwrap();
    t.p.put("fw/main.c", "int main(void) { return 7; }\n");
    assert_eq!(t.cli(&["push", "fw"]).0, 0);
    let (code, out) = t.cli(&["status", "fw"]);
    assert!(code == 0 && out.contains("Both sides are the same"), "{out}");
}

/// The same on the other side: a file that became a link there is not deleted here.
#[test]
fn a_file_that_became_a_link_there_is_not_deleted_here() {
    let t = two("remote-link-there");
    t.write("src/uart.c", "int uart;\n");
    assert_eq!(t.cli(&["open", "me@lab:~/my work/fw", "fw"]).0, 0);
    let there = t.far.join("my work/fw");
    std::fs::rename(there.join("src"), t.far.join("src")).unwrap();
    std::os::unix::fs::symlink(t.far.join("src"), there.join("src")).unwrap();
    std::fs::rename(there.join("main.c"), t.far.join("main.c")).unwrap();
    std::os::unix::fs::symlink(t.far.join("main.c"), there.join("main.c")).unwrap();
    std::fs::remove_file(there.join("old.c")).unwrap();
    let (code, out) = t.cli(&["update", "fw"]);
    assert!(code == 5 && out.contains("Not taken, and not deleted here: main.c") && out.contains("Not taken, and not deleted here: src/uart.c"), "{out}");
    assert!(out.contains("Deleted, as it is there: old.c") && !out.contains("Deleted, as it is there: main.c"), "{out}");
    assert_eq!((t.p.read("fw/main.c").as_str(), t.p.read("fw/src/uart.c").as_str()), ("int main(void) { return 1; }\n", "int uart;\n"));
    assert!(!t.p.root.join("fw/old.c").exists());

    // Changed here too: nothing is written or deleted through the links there.
    t.p.put("fw/main.c", "int main(void) { return 9; }\n");
    t.p.put("fw/src/new.c", "int n;\n");
    std::fs::remove_file(t.p.root.join("fw/src/uart.c")).unwrap();
    let (code, out) = t.cli(&["push", "fw"]);
    assert!(code == 3 && ["main.c", "src/new.c", "src/uart.c"].iter().all(|f| out.contains(&format!("Changed on both sides, not sent: {f}\n"))), "{out}");
    assert_eq!((t.there("main.c").as_str(), t.there("src/uart.c").as_str()), ("int main(void) { return 1; }\n", "int uart;\n"));
    assert!(!t.far.join("src/new.c").exists());
}

/// Git runs programs that its settings name. `.GIT/config` is those settings on a Mac, and a file `.git` can point at any folder
/// of the copy. Neither comes along, and a folder is not made behind a link.
#[test]
fn no_settings_of_git_come_along_and_no_folder_is_made_behind_a_link() {
    let t = two("remote-git");
    t.write(".GIT/config", "[core]\n\tfsmonitor = ./run.sh\n");
    t.write("sub/.git", "gitdir: ../x\n");
    let (code, out) = t.cli(&["open", "me@lab:~/my work/fw", "fw"]);
    assert!(code == 5 && out.contains("Not copied: .GIT/config") && out.contains("Not copied: sub/.git"), "{out}");
    assert!(!t.p.root.join("fw/.GIT").exists() && !t.p.root.join("fw/sub").exists() && t.p.root.join("fw/main.c").exists());
    let out_there = t.p.base.join("outside");
    std::fs::create_dir(&out_there).unwrap();
    std::os::unix::fs::symlink(&out_there, t.p.root.join("fw/build")).unwrap();
    t.write("build/deep/fw.map", "there\n");
    let (code, out) = t.cli(&["get", "fw", "build/deep/fw.map"]);
    assert!(code == 2 && out.contains("through a link") && !out_there.join("deep").exists(), "{out}");
}

/// The same over a real ssh and sshd of this computer, with a key and a port of its own. Without them it says so and ends.
#[test]
fn the_same_goes_over_a_real_sshd() {
    let t = two("remote-sshd");
    let d = t.p.base.join("sshd");
    std::fs::create_dir(&d).unwrap();
    let file = |f: &str| d.join(f).display().to_string();
    let key = |f: &str| Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f", &file(f)]).status().is_ok_and(|s| s.success());
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    if !PathBuf::from("/usr/sbin/sshd").exists() || !key("host") || !key("me") {
        println!("skipped: no sshd here");
        return;
    }
    std::fs::copy(d.join("me.pub"), d.join("keys")).unwrap();
    std::fs::write(d.join("sshd_config"), format!("Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\nPidFile none\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n", file("host"), file("keys"))).unwrap();
    std::fs::write(d.join("config"), format!("Host lab\n HostName 127.0.0.1\n Port {port}\n IdentityFile {}\n IdentitiesOnly yes\n BatchMode yes\n StrictHostKeyChecking no\n UserKnownHostsFile {}\n LogLevel ERROR\n", file("me"), file("known"))).unwrap();
    let mut sshd = Command::new("/usr/sbin/sshd").args(["-D", "-f", &file("sshd_config")]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(1));
    let ready = Command::new("ssh").args(["-F", &file("config"), "lab", "true"]).status().is_ok_and(|s| s.success());
    if ready {
        let real = Two { path: std::env::var("PATH").unwrap(), far: t.far.clone(), p: Project::new("remote-real", &[]) };
        let from = format!("lab:{}", t.far.join("my work/fw").display());
        let (opened, a) = real.cli(&["open", &from, "fw", "--ssh-config", &file("config")]);
        real.p.put("fw/main.c", "int main(void) { return 9; }\n");
        let (ran, b) = real.cli(&["run", "fw", "--", "cat main.c"]);
        let _ = sshd.kill();
        let _ = sshd.wait();
        assert!(opened == 0 && ran == 0 && b.contains("return 9;"), "{a}{b}");
        assert_eq!(real.there("main.c"), "int main(void) { return 9; }\n");
    } else {
        let _ = sshd.kill();
        let _ = sshd.wait();
        println!("skipped: this sshd lets nobody in");
    }
}
