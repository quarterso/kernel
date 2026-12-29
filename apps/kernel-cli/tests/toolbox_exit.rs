//! Row 18: a toolchain and a library are installed and updated from a list, with real curl and tar. The archives and the index
//! are made here and fetched by file: addresses, so nothing is downloaded. The compiler in them is a small script.
//! The public index of Arduino is played by a stand-in for curl, with an index in its form that was written by hand.
#![cfg(target_os = "linux")]

#[path = "jobs_c/common.rs"]
mod common;
use common::{Project, run};
use std::process::Command;

struct Shop {
    p: Project,
}

impl Shop {
    /// An archive with one folder at its top, and its line for a list.
    fn pack(&self, kind: &str, name: &str, version: &str, files: &[(&str, &str)], more: &str) -> String {
        let top = format!("{name}-{version}");
        for (f, t) in files {
            let at = self.p.base.join("shop").join(&top).join(f);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, t).unwrap();
        }
        let shop = self.p.base.join("shop");
        run("chmod", &["-R", "755", &top], &shop);
        run("tar", &["-czf", &format!("{top}.tar.gz"), &top], &shop);
        let sum = run("sha256sum", &[&format!("{top}.tar.gz")], &shop)[..64].to_string();
        format!("{kind} {name} {version} file://{}/{top}.tar.gz sha256={sum}{more}\n", shop.display())
    }

    fn cli(&self, args: &[&str]) -> (i32, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("toolbox").args(args).current_dir(&self.p.root).env("XDG_DATA_HOME", self.p.base.join("data")).env("PATH", format!("{}:{}", self.p.base.join("fake").display(), std::env::var("PATH").unwrap())).output().unwrap();
        let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        println!("$ toolbox {}\n{out}", args.join(" "));
        (o.status.code().unwrap(), out)
    }

    /// What the compiler of this list says its version is.
    fn gcc(&self) -> String {
        let (code, path) = self.cli(&["env"]);
        assert_eq!(code, 0, "{path}");
        let o = Command::new("sh").args(["-c", "my-gcc --version"]).env("PATH", path.trim()).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }
}

#[test]
fn row_18_toolchains_and_libraries_are_installed_and_updated() {
    let s = Shop { p: Project::new("toolbox", &[("main.c", "int main(void) { return 0; }\n")]) };
    let gcc = |v: &str| s.pack("tool", "gcc-arm", v, &[("bin/my-gcc", &format!("#!/bin/sh\necho {v}\n"))], " bin=bin");
    let json = |v: &str| s.pack("lib", "cjson", v, &[("cJSON.h", &format!("#define V \"{v}\"\n")), ("src/cJSON.c", "int cjson;\n")], "");
    let (gcc9, gcc10, gcc11, json1, json2) = (gcc("9.3.1"), gcc("10.2.0"), gcc("11.0.0-rc1"), json("1.7.9"), json("1.7.18"));
    let index = s.p.base.join("shop/index.txt");
    std::fs::write(&index, format!("{gcc9}{gcc10}{gcc11}{json1}{json2}")).unwrap();
    let list = format!("# what this project is built with\nindex file://{}\n{gcc9}{json1}", index.display());
    s.p.put("toolbox.txt", &list);
    // Shown first: nothing is fetched without a yes.
    let (code, out) = s.cli(&[]);
    assert!(code == 5 && out.contains("Not checked gcc-arm 9.3.1 is not here") && out.contains("Not checked cjson 1.7.9 is not here"), "{out}");
    assert_eq!(s.cli(&["install"]).0, 5);
    assert_eq!(s.cli(&["env"]).0, 5);
    assert!(!s.p.base.join("data").exists() && !s.p.root.join("lib").exists());
    let (code, out) = s.cli(&["install", "--yes"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!((s.gcc().as_str(), s.p.read("lib/cjson/cJSON.h").as_str()), ("9.3.1", "#define V \"1.7.9\"\n"));
    assert!(s.cli(&[]).0 == 0 && s.p.root.join("lib/cjson/src/cJSON.c").exists());

    // The newest by its numbers (10 is above 9, and 18 above 9), and not the one before a release.
    let (code, out) = s.cli(&["update"]);
    assert!(code == 5 && out.contains("gcc-arm: 9.3.1 -> 10.2.0") && out.contains("cjson: 1.7.9 -> 1.7.18"), "{out}");
    assert_eq!(s.p.read("toolbox.txt"), list, "nothing was changed yet");
    let (code, out) = s.cli(&["update", "--yes"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!((s.gcc().as_str(), s.p.read("lib/cjson/cJSON.h").as_str()), ("10.2.0", "#define V \"1.7.18\"\n"));
    assert_eq!(s.p.read("toolbox.txt"), format!("# what this project is built with\nindex file://{}\n{gcc10}{json2}", index.display()));
    let (code, out) = s.cli(&["update"]);
    assert!(code == 0 && out.contains("10.2.0 is the newest"), "{out}");
    // Both versions of the tool are kept: a list that names the old one has it at once.
    s.p.put("toolbox.txt", &format!("{gcc9}{json2}"));
    assert_eq!(s.gcc(), "9.3.1");

    // A library that was changed in the project is neither replaced nor deleted.
    s.p.put("lib/cjson/cJSON.h", "mine\n");
    s.p.put("toolbox.txt", &format!("{gcc9}{json1}"));
    let (code, out) = s.cli(&["install", "--yes"]);
    assert!(code == 3 && out.contains("was changed in the project"), "{out}");
    assert_eq!(s.cli(&["remove", "cjson", "--yes"]).0, 3);
    assert_eq!(s.p.read("lib/cjson/cJSON.h"), "mine\n");
    std::fs::remove_dir_all(s.p.root.join("lib")).unwrap();

    // Another file stands at the address: its sum is wrong, and nothing of it is unpacked.
    let old = s.p.base.join("shop/cjson-1.7.9.tar.gz");
    std::fs::copy(s.p.base.join("shop/cjson-1.7.18.tar.gz"), &old).unwrap();
    let (code, out) = s.cli(&["install", "--yes"]);
    assert!(code == 3 && out.contains("another SHA-256") && !s.p.root.join("lib/cjson").exists(), "{out}");
    // A link in an archive that leads out of it.
    let bad = s.p.base.join("shop/evil-1.0");
    std::fs::create_dir_all(&bad).unwrap();
    std::os::unix::fs::symlink("../../../..", bad.join("out")).unwrap();
    let evil = s.pack("lib", "evil", "1.0", &[("a.h", "")], "");
    s.p.put("toolbox.txt", &evil);
    let (code, out) = s.cli(&["install", "--yes"]);
    assert!(code == 2 && out.contains("leads out of it") && !s.p.root.join("lib/evil").exists(), "{out}");

    // A tool is deleted after a yes. Lists that cannot be right are refused.
    s.p.put("toolbox.txt", &gcc9);
    assert_eq!(s.cli(&["remove", "gcc-arm"]).0, 5);
    assert_eq!(s.cli(&["remove", "gcc-arm", "--yes"]).0, 0);
    assert_eq!(s.cli(&["env"]).0, 5);
    assert_eq!(s.cli(&["update"]).0, 2, "no index");
    for wrong in [gcc9.replace("sha256=", "sha256=x"), gcc9.replace("file://", "http://"), gcc9.replace("gcc-arm ", "../gcc "), format!("{gcc9}{gcc10}"), "tool gcc\n".into()] {
        s.p.put("toolbox.txt", &wrong);
        assert_eq!(s.cli(&["install", "--yes"]).0, 2, "{wrong}");
    }
}

/// A zip with Tiny_Lib-1.2.0/library.properties and Tiny_Lib-1.2.0/src/tiny.h, packed by Python's zipfile.
const TINY: &str = "504b03041400000008000000215cf51a6f501e0000001c0000002100000054696e795f4c69622d312e322e302f6c6962726172792e70726f70657274696573cb4bcc4db50dc9ccab54f0c94ce22a4b2d2acecccfb335d433d233e00200504b03041400000008000000215c6b70903612000000100000001900000054696e795f4c69622d312e322e302f7372632f74696e792e68534e494dcbcc4b5508f1f48b543034e20200504b010214031400000008000000215cf51a6f501e0000001c000000210000000000000000000000a4810000000054696e795f4c69622d312e322e302f6c6962726172792e70726f70657274696573504b010214031400000008000000215c6b7090361200000010000000190000000000000000000000a4815d00000054696e795f4c69622d312e322e302f7372632f74696e792e68504b0506000000000200020096000000a60000000000";

#[test]
fn row_18_a_platform_and_a_library_of_the_public_index_are_added_and_updated() {
    let s = Shop { p: Project::new("toolbox-arduino", &[("main.c", "int main(void) { return 0; }\n")]) };
    let shop = s.p.base.join("shop");
    // The name of the file and its sum, out of the line that `pack` gives.
    let made = |name: &str, version: &str, file: &str, text: &str| {
        let line = s.pack("tool", name, version, &[(file, text)], "");
        let words: Vec<&str> = line.split_whitespace().collect();
        (words[3].rsplit('/').next().unwrap().to_string(), words[4].trim_start_matches("sha256=").to_uppercase())
    };
    let gcc = |v: &str| made("avr-gcc", v, "bin/my-gcc", &format!("#!/bin/sh\necho {v}\n"));
    let core = |v: &str| made("avr", v, "boards.txt", &format!("version={v}\n"));
    let tools: Vec<String> = ["7.3.0-arduino7", "7.3.0-arduino8", "9.9.9"]
        .iter()
        .map(|v| {
            let (file, sum) = gcc(v);
            // The build for a Mac has a wrong sum: when it is taken, the test fails.
            format!("{{\"name\":\"avr-gcc\",\"version\":\"{v}\",\"systems\":[{{\"host\":\"x86_64-apple-darwin14\",\"url\":\"http://demo.example/{file}\",\"checksum\":\"SHA-256:{}\"}},{{\"host\":\"{}-linux-gnu\",\"url\":\"http://demo.example/{file}\",\"checksum\":\"SHA-256:{sum}\"}}]}}", "0".repeat(64), std::env::consts::ARCH)
        })
        .collect();
    let platforms: Vec<String> = [("1.8.5", "7.3.0-arduino7"), ("1.8.6", "7.3.0-arduino8")]
        .iter()
        .map(|(v, tool)| {
            let (file, sum) = core(v);
            format!("{{\"name\":\"Demo AVR Boards\",\"architecture\":\"avr\",\"version\":\"{v}\",\"url\":\"http://demo.example/{file}\",\"checksum\":\"SHA-256:{sum}\",\"toolsDependencies\":[{{\"packager\":\"demo\",\"name\":\"avr-gcc\",\"version\":\"{tool}\"}}]}}")
        })
        .collect();
    std::fs::write(shop.join("package_index.json"), format!("{{\"packages\":[{{\"name\":\"demo\",\"platforms\":[{}],\"tools\":[{}]}}]}}", platforms.join(","), tools.join(","))).unwrap();
    let zip: Vec<u8> = (0..TINY.len()).step_by(2).map(|i| u8::from_str_radix(&TINY[i..i + 2], 16).unwrap()).collect();
    std::fs::write(shop.join("Tiny_Lib-1.2.0.zip"), zip).unwrap();
    let sum = run("sha256sum", &["Tiny_Lib-1.2.0.zip"], &shop)[..64].to_string();
    // Beside it stands a library with an old kind of sum, which cannot be held against anything that Kernel trusts.
    std::fs::write(shop.join("library_index.json"), format!("{{\"libraries\":[{{\"name\":\"Tiny Lib\",\"version\":\"1.2.0\",\"url\":\"https://demo.example/Tiny_Lib-1.2.0.zip\",\"checksum\":\"SHA-256:{sum}\"}},{{\"name\":\"Old Lib\",\"version\":\"1.0\",\"url\":\"https://demo.example/Old.zip\",\"checksum\":\"MD5:00\"}}]}}")).unwrap();
    // Word 10 is the file to write, and word 12 the address: only its last part is looked for.
    std::fs::create_dir_all(s.p.base.join("fake")).unwrap();
    std::fs::write(s.p.base.join("fake/curl"), format!("#!/bin/sh\necho \"${{12}}\" >> {0}/asked.txt\ncp \"{0}/${{12##*/}}\" \"${{10}}\"\n", shop.display())).unwrap();
    run("chmod", &["755", "fake/curl"], &s.p.base);

    s.p.put("toolbox.txt", "index arduino\n");
    let (code, out) = s.cli(&["search", "AVR"]);
    assert!(code == 0 && out.contains("platform demo-avr 1.8.6") && out.contains("tool     demo-avr-gcc 9.9.9"), "{out}");
    assert_eq!(s.cli(&["search", "old_lib"]).0, 5);
    // Shown first, and then a platform with its tool, and a library whose name has a space.
    let words = ["add", "demo-avr@1.8.5", "Tiny_Lib"];
    let (code, out) = s.cli(&words);
    assert!(code == 5 && out.contains("demo-avr-gcc: 7.3.0-arduino7 is added, since demo-avr needs it") && s.p.read("toolbox.txt") == "index arduino\n", "{out}");
    let (code, out) = s.cli(&[&words[..], &["--yes"]].concat());
    assert_eq!(code, 0, "{out}");
    let list = s.p.read("toolbox.txt");
    assert!(list.starts_with("index arduino\nplatform demo-avr 1.8.5 https://demo.example/avr-1.8.5.tar.gz sha256=") && list.contains("\ntool demo-avr-gcc 7.3.0-arduino7 https://") && list.contains("\nlib Tiny_Lib 1.2.0 https://"), "{list}");
    assert_eq!((s.gcc().as_str(), s.p.read("lib/Tiny_Lib/src/tiny.h").as_str()), ("7.3.0-arduino7", "#define TINY 12\n"));
    assert_eq!(s.cli(&[]).0, 0);

    // The platform goes up, and its tool to the version that the platform names, not to the newest that there is.
    let (code, out) = s.cli(&["update", "--yes"]);
    assert!(code == 0 && out.contains("demo-avr: 1.8.5 -> 1.8.6") && out.contains("demo-avr-gcc: 7.3.0-arduino7 -> 7.3.0-arduino8, which demo-avr needs") && out.contains("Tiny_Lib: 1.2.0 is the newest"), "{out}");
    assert_eq!(s.gcc(), "7.3.0-arduino8");
    let (code, out) = s.cli(&["update"]);
    assert!(code == 0 && out.contains("demo-avr-gcc: 7.3.0-arduino8 is what demo-avr needs"), "{out}");
    let boards = std::fs::read_dir(s.p.base.join("data")).unwrap().count();
    assert!(boards > 0, "the platform is in Kernel's folder");
    let asked = std::fs::read_to_string(shop.join("asked.txt")).unwrap();
    assert!(asked.contains("https://downloads.arduino.cc/packages/package_index.json") && asked.contains("https://downloads.arduino.cc/libraries/library_index.json") && asked.lines().all(|l| l.starts_with("https://")), "{asked}");
    // What the index does not have, and a tool in the list that the platform cannot work with.
    assert_eq!(s.cli(&["add", "demo-arm", "--yes"]).0, 2);
    s.p.put("toolbox.txt", "index arduino\n");
    assert_eq!(s.cli(&["add", "demo-avr-gcc@9.9.9", "--yes"]).0, 0);
    let (code, out) = s.cli(&["add", "demo-avr", "--yes"]);
    assert!(code == 2 && out.contains("demo-avr needs demo-avr-gcc 7.3.0-arduino8, and the list has 9.9.9"), "{out}");
}

/// `toolbox.txt.part` as a link: the list, whose words the project chooses, was written over the file that it points at.
#[test]
fn the_list_is_not_written_through_a_link() {
    let s = Shop { p: Project::new("toolbox-list", &[]) };
    let (old, new) = (s.pack("lib", "a", "1.0", &[("a.h", "1\n")], ""), s.pack("lib", "a", "1.1", &[("a.h", "2\n")], ""));
    let (index, mine) = (s.p.base.join("shop/index.txt"), s.p.base.join("mine.txt"));
    std::fs::write(&index, &new).unwrap();
    std::fs::write(&mine, "mine\n").unwrap();
    s.p.put("toolbox.txt", &format!("index file://{}\n{old}", index.display()));
    std::os::unix::fs::symlink(&mine, s.p.root.join("toolbox.txt.part")).unwrap();
    let (code, out) = s.cli(&["update", "--yes"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine\n");
    assert!(s.p.read("toolbox.txt").contains("lib a 1.1 "));
}

/// Three ways out of the project: `lib` is a link, the note of a library is one, and an archive has a link "a/.." where "a" is a
/// link to its own folder, which by its words stays inside.
#[test]
fn a_library_never_lands_outside_of_the_project() {
    use std::os::unix::fs::symlink;
    let s = Shop { p: Project::new("toolbox-out", &[]) };
    let line = s.pack("lib", "a", "1.0", &[("a.h", "1\n")], "");
    s.p.put("toolbox.txt", &line);
    let far = s.p.base.join("far");
    std::fs::create_dir(&far).unwrap();
    symlink(&far, s.p.root.join("lib")).unwrap();
    let (code, out) = s.cli(&["install", "--yes"]);
    assert!(code == 2 && out.contains("lib is a link") && std::fs::read_dir(&far).unwrap().next().is_none(), "{out}");
    assert_eq!(s.cli(&["remove", "a", "--yes"]).0, 2);
    std::fs::remove_file(s.p.root.join("lib")).unwrap();

    let mine = s.p.base.join("mine.txt");
    std::fs::write(&mine, "mine\n").unwrap();
    std::fs::create_dir(s.p.root.join("lib")).unwrap();
    symlink(&mine, s.p.root.join("lib/.a.toolbox")).unwrap();
    let (code, out) = s.cli(&["install", "--yes"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine\n");
    assert_eq!(s.cli(&[]).0, 0);

    let bad = s.p.base.join("shop/b-1.0");
    std::fs::create_dir_all(&bad).unwrap();
    symlink(".", bad.join("a")).unwrap();
    symlink("a/..", bad.join("out")).unwrap();
    let line = s.pack("lib", "b", "1.0", &[("b.h", "")], "");
    s.p.put("toolbox.txt", &line);
    let (code, out) = s.cli(&["install", "--yes"]);
    assert!(code == 2 && out.contains("leads out of it") && !s.p.root.join("lib/b").exists(), "{out}");
}
