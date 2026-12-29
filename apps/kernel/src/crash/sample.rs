//! A small made-up crash, so that the page can be seen without a file of one's own. `crash-sample/make.sh` builds it.

use std::fs;
use std::path::{Path, PathBuf};

pub const TEXT: &str = include_str!("../../crash-sample/crash.txt");
const SOURCE: &str = include_str!("../../crash-sample/main.c");
const ELF: &[u8] = include_bytes!("../../crash-sample/thermometer.elf");
/// A made-up board and the header that names its pins, so that pins can be checked with no file of one's own.
const BOARD: &str = include_str!("../../crash-sample/thermometer.kicad_pcb");
const PINS: &str = include_str!("../../crash-sample/pins.h");

/// Puts it into `parent/thermometer` and gives the folder. The source comes first: it is older than the program.
pub fn create(parent: &Path) -> Result<PathBuf, String> {
    let root = parent.join("thermometer");
    fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    for (name, bytes) in [("main.c", SOURCE.as_bytes()), ("crash.txt", TEXT.as_bytes()), ("thermometer.elf", ELF), ("thermometer.kicad_pcb", BOARD.as_bytes()), ("pins.h", PINS.as_bytes())] {
        let file = root.join(name);
        // One that somebody has changed stays as it is.
        if !file.exists() {
            fs::write(&file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
        }
    }
    Ok(root)
}

/// What a folder or a file has for this page: the ELF of a 32-bit Arm, and the text of the registers. A folder counts when
/// it has one of each.
pub fn find(at: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    let elf = |p: &Path| {
        let mut head = [0; 20];
        fs::metadata(p).is_ok_and(|m| m.is_file()) && fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_ok() && head.starts_with(b"\x7fELF\x01") && head[18..] == [40, 0]
    };
    if at.is_file() {
        return elf(at).then(|| (at.to_path_buf(), None));
    }
    let mut all: Vec<PathBuf> = fs::read_dir(at).ok()?.flatten().take(500).map(|e| e.path()).collect();
    all.sort();
    let ends = |p: &Path, ext: &[&str]| p.extension().is_some_and(|e| ext.iter().any(|x| e.eq_ignore_ascii_case(x)));
    let texts: Vec<&PathBuf> = all.iter().filter(|p| ends(p, &["txt", "log"]) && p.file_stem().is_some_and(|s| ["crash", "fault"].iter().any(|w| s.to_string_lossy().to_lowercase().contains(w)))).collect();
    let elves: Vec<&PathBuf> = all.iter().filter(|p| ends(p, &["elf", "axf", "out"]) && elf(p)).collect();
    match (&elves[..], &texts[..]) { ([e], [t]) => Some((e.to_path_buf(), Some(t.to_path_buf()))), _ => None }
}
