//! Row 17 through the program: the environments and presets of a project written here are listed, one is picked, and its
//! build is run by a stand-in for `pio`, only after the folder is trusted.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const INI: &str = "[platformio]\ndefault_envs = uno\n\n[env]\nframework = arduino\n\n[env:uno]\nboard = uno ; the old one\n\n[env:uno_debug]\nextends = env:uno\nbuild_type = debug\n";
const PRESETS: &str = "{\"version\":3,\"configurePresets\":[{\"name\":\"base\",\"hidden\":true,\"binaryDir\":\"${sourceDir}/build/${presetName}\",\"cacheVariables\":{\"BOARD\":\"nucleo\"}},{\"name\":\"release\",\"inherits\":\"base\"}]}";

#[test]
fn row_17_a_board_is_picked_and_built_for() {
    let d = std::env::temp_dir().join(format!("kernel-boards-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    for f in ["p", "bin", "home"] {
        std::fs::create_dir_all(d.join(f)).unwrap();
    }
    let d = d.canonicalize().unwrap();
    let p = d.join("p");
    std::fs::write(p.join("platformio.ini"), INI).unwrap();
    std::fs::write(p.join("CMakePresets.json"), PRESETS).unwrap();
    let pio = d.join("bin/pio");
    std::fs::write(&pio, "#!/bin/sh\necho \"$@\" > \"$0.said\"\ntest \"$3\" = uno\n").unwrap();
    std::fs::set_permissions(&pio, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", d.join("bin").display(), std::env::var("PATH").unwrap());
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).env("XDG_CONFIG_HOME", d.join("home")).env("PATH", &path).arg("boards").arg("--repo").arg(&p).args(args).output().unwrap();
        (o.status.code().unwrap(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    let (code, out) = run(&[]);
    assert_eq!((code, out.as_str()), (0, "uno\tuno\tplatformio.ini, the default\nuno_debug\tuno\tplatformio.ini\nrelease\tnucleo\tCMake presets\n"));
    let (code, out) = run(&["--pick", "release"]);
    assert_eq!((code, out.as_str()), (0, "cmake --preset release\ncmake --build ./build/release\n"));
    assert_eq!(run(&["--pick", "nano"]).0, 2);
    // Not trusted: nothing runs.
    let (code, out) = run(&["--pick", "uno", "--build"]);
    assert_eq!(code, 2, "{out}");
    assert!(!d.join("bin/pio.said").exists());
    let mut store = kernel::trust::Store::default();
    store.trust(kernel::trust::entry(&p, true).unwrap());
    store.write(&d.join("home/Quarter/Kernel")).unwrap();
    let (code, out) = run(&["--pick", "uno", "--build"]);
    assert!(code == 0 && out.contains("uno was built."), "{code}: {out}");
    assert_eq!(std::fs::read_to_string(d.join("bin/pio.said")).unwrap(), "run --environment uno\n");
    // The stand-in fails for every other environment.
    assert_eq!(run(&["--pick", "uno_debug", "--build"]).0, 3);
    let _ = std::fs::remove_dir_all(&d);
}
