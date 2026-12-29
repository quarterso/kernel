//! The sample project: a small C program, so nobody's first page is empty.

use std::fs;
use std::path::{Path, PathBuf};


const FILES: &[(&str, &str)] = &[
    ("Makefile", include_str!("../sample/Makefile")),
    ("README.md", include_str!("../sample/README.md")),
    (".gitignore", include_str!("../sample/gitignore.txt")),
    ("src/main.c", include_str!("../sample/src/main.c")),
    ("src/table.c", include_str!("../sample/src/table.c")),
    ("src/table.h", include_str!("../sample/src/table.h")),
    ("tests/run.sh", include_str!("../sample/tests/run.sh")),
];

macro_rules! quad {
    ($($name:literal),* $(,)?) => { &[$(($name, include_str!(concat!("../sample-quad/", $name)))),*] };
}

/// The drone as it was committed, and as it is now: what is in `after` was changed since.
const QUAD: &[(&str, &str)] = quad!["README.md", "before/hw/fc.kicad_sch", "before/hw/bom.csv", "before/fw/src/board.h", "before/fw/src/imu.c", "before/fw/src/spi.h", "before/config/quad.params", "before/frame/parts.csv", "before/tests/bench_results.json"];
const QUAD_NOW: &[(&str, &str)] = quad!["after/hw/fc.kicad_sch", "after/hw/bom.csv", "after/fw/src/imu.c", "after/config/quad.params", "after/frame/parts.csv"];

/// The frame arm and two flights, as Statics and Pilot make them: files, so Kernel does not carry those apps. Their
/// own tests hold these to what they make now.
const ARM_BEFORE: &[u8] = include_bytes!("../sample-quad/made/arm-110.stl");
const ARM_NOW: &[u8] = include_bytes!("../sample-quad/made/arm-125.stl");
const FLIGHT_BEFORE: &[u8] = include_bytes!("../sample-quad/made/flight-011.ulg");
const FLIGHT_NOW: &[u8] = include_bytes!("../sample-quad/made/flight-012.ulg");

/// Makes the drone in `parent/quad`: a commit, and changes after it that do not all fit together. `between` runs before
/// the changes are made, to take a checkpoint that each of them can go back to.
pub fn create_quad(parent: &Path, between: impl FnOnce(&Path)) -> Result<PathBuf, String> {
    let root = parent.join("quad");
    // Without its .git the sample was left unfinished (its commit was not made), and it is made again.
    let begun = root.join("hw/fc.kicad_sch").is_file();
    if begun && root.join(".git").exists() {
        return Ok(root);
    }
    if !begun && root.exists() {
        return Err(not_the_sample(&root));
    }
    let place = |name: &str| root.join(name.trim_start_matches("before/").trim_start_matches("after/"));
    // One that was left without its commit can have been worked in since. Files that Kernel did not write stay as they are.
    if begun {
        let texts = QUAD.iter().chain(QUAD_NOW).map(|(name, text)| (*name, text.replace("\r\n", "\n").into_bytes()));
        let made = [("frame/arm.stl", ARM_BEFORE), ("frame/arm.stl", ARM_NOW), ("logs/flight-011.ulg", FLIGHT_BEFORE), ("logs/flight-012.ulg", FLIGHT_NOW)].map(|(name, what)| (name, what.to_vec()));
        let ours: Vec<(PathBuf, Vec<u8>)> = texts.chain(made).map(|(name, what)| (place(name), what)).collect();
        for (path, _) in ours.iter().filter(|o| o.0.exists()) {
            let now = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            if !ours.iter().any(|(p, what)| p == path && *what == now) {
                return Err(not_the_sample(&root));
            }
        }
    }
    need_git(parent)?;
    let write = |name: &str, what: &[u8]| {
        let path = place(name);
        fs::create_dir_all(path.parent().unwrap_or(&root)).and_then(|()| fs::write(&path, what)).map_err(|e| format!("{}: {e}", path.display()))
    };
    for (name, text) in QUAD {
        write(name, text.replace("\r\n", "\n").as_bytes())?;
    }
    write("frame/arm.stl", ARM_BEFORE)?;
    write("logs/flight-011.ulg", FLIGHT_BEFORE)?;
    commit(&root, "Quad: board, firmware, frame and the first flights")?;
    between(&root);
    for (name, text) in QUAD_NOW {
        write(name, text.replace("\r\n", "\n").as_bytes())?;
    }
    write("frame/arm.stl", ARM_NOW)?;
    write("logs/flight-012.ulg", FLIGHT_NOW)?;
    Ok(root)
}

/// Makes the sample in `parent/words`, with one commit. One that is there already is opened as it is,
/// so edits made in it are never lost. One without its commit gets the files it lacks, and the commit.
pub fn create(parent: &Path) -> Result<PathBuf, String> {
    create_then(parent, |_| ())
}

/// As [`create`]. `made` runs once, after the commit of a sample that was made now: to take a checkpoint that a changed
/// file can go back to.
pub fn create_then(parent: &Path, made: impl FnOnce(&Path)) -> Result<PathBuf, String> {
    let root = parent.join("words");
    let begun = root.join("Makefile").is_file();
    if begun && root.join(".git").exists() {
        return Ok(root);
    }
    if !begun && root.exists() {
        return Err(not_the_sample(&root));
    }
    need_git(parent)?;
    let err = |e: std::io::Error| e.to_string();
    for (name, text) in FILES {
        let path = root.join(name);
        // In a folder that was left unfinished, a file that is there stays as it is: it may have been edited since.
        if path.exists() {
            continue;
        }
        fs::create_dir_all(path.parent().unwrap_or(&root)).map_err(err)?;
        fs::write(&path, text.replace("\r\n", "\n")).map_err(err)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join("tests/run.sh"), fs::Permissions::from_mode(0o755)).map_err(err)?;
    }
    commit(&root, "words: count the words of a text")?;
    made(&root);
    Ok(root)
}

/// A folder with the name of a sample that is not left alone as one, and how to get a new sample.
fn not_the_sample(root: &Path) -> String {
    format!("{} is there already, and it is not the sample as Kernel made it. Nothing in it was changed. To get a new sample, rename or delete that folder and press again. To see it as it is, use Open folder.", root.display())
}

/// Asked before a file of a sample is written, so that a computer without Git is not left with half a sample.
fn need_git(parent: &Path) -> Result<(), String> {
    quarter_engine::git::works(parent).bytes(&["--version"]).map(|_| ()).map_err(|e| {
        format!("{e} The sample needs Git. Get it from https://git-scm.com/downloads, then open Kernel again and press the sample again. The worked example on the start page works without Git.")
    })
}

/// Everything in the folder as its first commit.
fn commit(root: &Path, what: &str) -> Result<(), String> {
    let git = quarter_engine::git::works(root);
    // The sample has its own name and address, so a person's Git settings are neither needed nor used.
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &["-c", "user.name=Kernel sample", "-c", "user.email=sample@localhost", "-c", "commit.gpgsign=false", "commit", "-q", "-m", what],
    ] {
        if let Err(e) = git.bytes(args) {
            // A .git without its commit would pass for a finished sample at the next press.
            let _ = fs::remove_dir_all(root.join(".git"));
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drone_shows_four_things_that_do_not_fit() {
        use crate::{git, machine, told::Since};
        let d = std::env::temp_dir().join(format!("kernel-quad-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let root = create_quad(&d, |_| ()).unwrap();
        let m = machine::review(&root, &machine::since_commit(&git::status(&root).unwrap()), &Since::Commit, None);
        let names: Vec<&str> = m.findings.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(names, ["ICM-20602 is still named in 1 other file", "IMU_CS is still named in 2 other files", "2 settings in the flight differ from config/quad.params", "No new test result with this change"], "{:#?}", m.findings);
        assert_eq!(m.parts.iter().map(|p| p.name).collect::<std::collections::BTreeSet<_>>().len(), 4);
        assert!(m.parts.iter().flat_map(|p| &p.pieces).all(|p| p.told.as_ref().is_none_or(|t| t.refused.is_none())), "{:#?}", m.parts);
        assert_eq!(create_quad(&d, |_| ()).unwrap(), root);
        // Left without its commit: the next press makes it again.
        fs::remove_dir_all(root.join(".git")).unwrap();
        assert_eq!(create_quad(&d, |_| ()).unwrap(), root);
        assert!(root.join(".git").is_dir());
        // Worked in since: every file was written over.
        fs::remove_dir_all(root.join(".git")).unwrap();
        fs::write(root.join("fw/src/imu.c"), "an hour of work").unwrap();
        assert!(create_quad(&d, |_| ()).unwrap_err().contains("Nothing in it was changed"));
        assert_eq!(fs::read_to_string(root.join("fw/src/imu.c")).unwrap(), "an hour of work");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_sample_with_a_file_gone_says_how_to_get_a_new_one() {
        let d = std::env::temp_dir().join(format!("kernel-sample-gone-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let root = create(&d).unwrap();
        fs::remove_file(root.join("Makefile")).unwrap();
        let e = create(&d).unwrap_err();
        assert!(e.contains("rename or delete"), "{e}");
        assert!(!root.join("Makefile").exists() && root.join("src/main.c").is_file());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_sample_is_made_once_and_never_written_over() {
        let d = std::env::temp_dir().join(format!("kernel-sample-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let root = create(&d).unwrap();
        assert!(root.join(".git").is_dir());
        // A Makefile's rules need real tabs.
        assert!(fs::read_to_string(root.join("Makefile")).unwrap().contains("\n\t$(CC)"));
        fs::write(root.join("src/main.c"), "mine").unwrap();
        assert_eq!(create(&d).unwrap(), root);
        assert_eq!(fs::read_to_string(root.join("src/main.c")).unwrap(), "mine");
        // Left without its commit: the next press finishes it, and the edit stays.
        fs::remove_dir_all(root.join(".git")).unwrap();
        fs::remove_file(root.join("src/table.c")).unwrap();
        assert_eq!(create(&d).unwrap(), root);
        assert!(root.join(".git").is_dir() && root.join("src/table.c").is_file());
        assert_eq!(fs::read_to_string(root.join("src/main.c")).unwrap(), "mine");
        fs::remove_dir_all(&root).unwrap();
        fs::create_dir_all(&root).unwrap();
        assert!(create(&d).is_err());
        fs::remove_dir_all(d).unwrap();
    }
}

