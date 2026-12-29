//! `kernel-cli cubemx [PROJECT]`: makes a CubeMX project (`.ioc` and the code CubeMX generated beside it) a CMake project.
//! It writes `CMakeLists.txt` and `arm-none-eabi.cmake`, and never overwrites a file that says something else.

use std::path::{Path, PathBuf};

use crate::field;

pub const USAGE: &str = "kernel-cli cubemx [PROJECT] [--define STM32F401xE] [--linker FILE.ld] [--float soft] [--print]\n\nExit 0 written (or printed), 5 something was left out and is said, 2 bad input or nothing was written.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// family -> (cpu, fpu)
fn core(family: &str, mcu: &str) -> Option<(&'static str, Option<&'static str>)> {
    Some(match family {
        "STM32F0" => ("cortex-m0", None),
        "STM32F1" | "STM32F2" | "STM32L1" => ("cortex-m3", None),
        "STM32F3" | "STM32F4" | "STM32L4" | "STM32G4" => ("cortex-m4", Some("fpv4-sp-d16")),
        "STM32F7" if mcu.starts_with("STM32F76") || mcu.starts_with("STM32F77") => ("cortex-m7", Some("fpv5-d16")),
        "STM32F7" => ("cortex-m7", Some("fpv5-sp-d16")),
        "STM32G0" | "STM32L0" => ("cortex-m0plus", None),
        _ => return None,
    })
}

/// CubeMX names the startup file after the part class: `startup_stm32f401xe.s` is built with `STM32F401xE`.
fn define_of(startup: &str) -> Option<String> {
    let s = startup.strip_prefix("startup_stm32")?.rsplit_once('.')?.0;
    let b = s.as_bytes();
    if s.len() < 4 || !b.iter().all(u8::is_ascii_alphanumeric) {
        return None;
    }
    if let Some(head) = s.strip_suffix("xx") {
        return Some(format!("STM32{}xx", head.to_ascii_uppercase()));
    }
    (b[b.len() - 2] == b'x').then(|| format!("STM32{}x{}", s[..s.len() - 2].to_ascii_uppercase(), s[s.len() - 1..].to_ascii_uppercase()))
}

/// Names that CMake reads as they are written. Anything else could be read as CMake's own language.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./+-".contains(&b))
}

fn walk(top: &Path, dir: &Path, out: &mut Vec<String>, left: &mut Vec<String>, depth: u8) {
    if depth > 16 {
        left.push(format!("{}: nested too deep", dir.display()));
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<_> = rd.flatten().collect();
    all.sort_by_key(std::fs::DirEntry::file_name);
    for e in all {
        let rel = e.path().strip_prefix(top).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_symlink() {
            left.push(format!("{rel} is a link and is left out"));
        } else if kind.is_dir() {
            if !matches!(e.file_name().to_string_lossy().as_ref(), "Templates" | "Examples" | "build" | ".git") {
                walk(top, &e.path(), out, left, depth + 1);
            }
        } else {
            out.push(rel);
        }
    }
}

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["define", "linker", "float"], &["print"], USAGE)?;
    let top = match o.pos.as_slice() {
        [] => PathBuf::from("."),
        [p] => PathBuf::from(p),
        _ => return Err(format!("one project folder\n\n{USAGE}")),
    };
    let mut iocs: Vec<PathBuf> = std::fs::read_dir(&top).map_err(|e| format!("{}: {e}", top.display()))?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "ioc")).collect();
    iocs.sort();
    let [ioc] = iocs.as_slice() else { return Err(format!("{} .ioc files in {}: one is needed", iocs.len(), top.display())) };
    let text = field::read_text(&ioc.display().to_string())?;
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(|v| v.trim().replace('\\', ""));
    let family = get("Mcu.Family").ok_or("the .ioc names no Mcu.Family: is it cut?")?;
    let mcu = get("Mcu.CPN").or_else(|| get("Mcu.UserName")).ok_or("the .ioc names no part (Mcu.CPN): is it cut?")?;
    let name = get("ProjectManager.ProjectName").or_else(|| ioc.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or_default();
    if !plain(&name) || name.contains('/') {
        return Err(format!("the project name \"{name}\" has signs CMake would read"));
    }
    let (cpu, fpu) = core(&family, &mcu).ok_or_else(|| format!("{family} ({mcu}) is not in the table of cores: nothing is guessed (two-core and newer parts are not done)"))?;

    let (mut files, mut left) = (vec![], vec![]);
    for d in ["Core", "Drivers", "Middlewares", "USB_DEVICE", "USB_HOST", "FATFS", "Src", "Inc", "Startup"] {
        let dir = top.join(d);
        if dir.is_symlink() {
            left.push(format!("{d} is a link and is left out"));
        } else if dir.is_dir() {
            walk(&top, &dir, &mut files, &mut left, 0);
        }
    }
    for e in std::fs::read_dir(&top).map_err(|e| e.to_string())?.flatten() {
        if e.file_type().is_ok_and(|t| t.is_file()) {
            files.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    files.sort();
    let ends = |f: &str, x: &str| Path::new(f).extension().is_some_and(|e| e == x);
    let file_name = |f: &str| f.rsplit('/').next().unwrap_or(f).to_string();
    // A Makefile project keeps its startup file at the top. CMSIS brings sources of its own that are not the project's,
    // and the drivers' `_template.c` files define the same names as the project's.
    let sources: Vec<&String> = files
        .iter()
        .filter(|f| (f.contains('/') || f.starts_with("startup_stm32")) && ["c", "s", "S", "cpp"].iter().any(|x| ends(f, x)))
        .filter(|f| !f.starts_with("Drivers/CMSIS/") && !f.ends_with("_template.c"))
        .collect();
    let startups: Vec<&&String> = sources.iter().filter(|f| file_name(f).starts_with("startup_stm32")).collect();
    let [startup] = startups.as_slice() else { return Err(format!("{} startup files were found (startup_stm32....s): one is needed", startups.len())) };
    let define = match o.one("define")? {
        Some(d) => d.to_string(),
        None => define_of(&file_name(startup)).ok_or_else(|| format!("{} does not name the part class: give --define", file_name(startup)))?,
    };
    if !define.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!("--define {define} is not a name"));
    }
    let linker = match o.one("linker")? {
        Some(l) => l.to_string(),
        None => {
            let found: Vec<&String> = files.iter().filter(|f| !f.contains('/') && f.ends_with("_FLASH.ld")).collect();
            let [one] = found.as_slice() else { return Err(format!("{} linker scripts *_FLASH.ld were found: give --linker", found.len())) };
            one.to_string()
        }
    };
    if !top.join(&linker).is_file() {
        return Err(format!("{linker} is not in the project"));
    }
    let mut includes: Vec<String> = files.iter().filter(|f| ends(f, "h") && f.contains('/')).filter_map(|f| f.rsplit_once('/').map(|x| x.0.to_string())).filter(|d| d.ends_with("Inc") || d.ends_with("Include") || d.contains("/Inc/") || d.ends_with("include") || d.starts_with("Middlewares") || d.ends_with("Legacy") || d.ends_with("/App") || d.ends_with("/Target")).collect();
    // A header of a folder below Include belongs to Include: it is written as "dir/x.h".
    includes.retain(|d| !d.contains("/Include/") && !d.contains("/Inc/") || d.ends_with("Legacy"));
    includes.sort();
    includes.dedup();
    for f in sources.iter().map(|s| s.as_str()).chain(includes.iter().map(String::as_str)).chain([linker.as_str()]) {
        if !plain(f) {
            return Err(format!("\"{f}\" has a space or a sign CMake would read: rename it first"));
        }
    }
    let float = match (fpu, o.one("float")?) {
        (_, Some("soft")) | (None, None) => "-mfloat-abi=soft".to_string(),
        (Some(f), None) => format!("-mfpu={f} -mfloat-abi=hard"),
        (_, Some(x)) => return Err(format!("--float {x}: only soft can be asked for")),
    };
    let hal = files.iter().any(|f| f.starts_with("Drivers/STM32") && f.contains("_HAL_Driver/"));
    let list = |v: &mut dyn Iterator<Item = &String>| v.map(|s| format!("    {s}\n")).collect::<String>();
    let cmake = format!(
        "# Made by kernel-cli cubemx from {ioc}. Part {mcu}.\ncmake_minimum_required(VERSION 3.20)\nproject({name} C ASM)\nset(CMAKE_C_STANDARD 11)\nset(CMAKE_EXPORT_COMPILE_COMMANDS ON)\n\nadd_executable({name}.elf\n{src})\ntarget_include_directories({name}.elf PRIVATE\n{inc})\ntarget_compile_definitions({name}.elf PRIVATE\n    {define}\n{usehal})\ntarget_compile_options({name}.elf PRIVATE -Wall -ffunction-sections -fdata-sections)\ntarget_link_options({name}.elf PRIVATE\n    -T${{CMAKE_SOURCE_DIR}}/{linker}\n    --specs=nano.specs --specs=nosys.specs\n    -Wl,--gc-sections -Wl,-Map={name}.map)\n",
        ioc = ioc.file_name().map(|n| n.to_string_lossy().replace('\n', " ")).unwrap_or_default(),
        src = list(&mut sources.iter().copied()),
        inc = list(&mut includes.iter()),
        usehal = if hal { "    USE_HAL_DRIVER\n" } else { "" },
    );
    let toolchain = format!(
        "# Made by kernel-cli cubemx. Use: cmake -B build -DCMAKE_TOOLCHAIN_FILE=arm-none-eabi.cmake\nset(CMAKE_SYSTEM_NAME Generic)\nset(CMAKE_SYSTEM_PROCESSOR arm)\nset(CMAKE_C_COMPILER arm-none-eabi-gcc)\nset(CMAKE_ASM_COMPILER arm-none-eabi-gcc)\nset(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)\nset(CMAKE_C_FLAGS_INIT \"-mcpu={cpu} -mthumb {float}\")\nset(CMAKE_ASM_FLAGS_INIT \"-mcpu={cpu} -mthumb {float}\")\nset(CMAKE_EXE_LINKER_FLAGS_INIT \"-mcpu={cpu} -mthumb {float}\")\n"
    );
    let mut t = format!("{mcu}: {cpu}, {float}, {define}, {} sources, {} include folders, linker script {linker}\n", sources.len(), includes.len());
    for l in &left {
        t += &format!("Not included: {l}\n");
    }
    if o.flag("print") {
        t += &format!("--- CMakeLists.txt\n{cmake}--- arm-none-eabi.cmake\n{toolchain}");
    } else {
        let want = [("CMakeLists.txt", &cmake), ("arm-none-eabi.cmake", &toolchain)];
        for (n, body) in want {
            let at = top.join(n);
            if (at.is_symlink() || at.exists()) && (at.is_symlink() || std::fs::read_to_string(&at).ok().as_ref() != Some(body)) {
                return Err(format!("{n} is there already and says something else: nothing was written (--print shows what would be)"));
            }
        }
        for (n, body) in want {
            std::fs::write(top.join(n), body).map_err(|e| format!("{n}: {e}"))?;
        }
        t += "Written: CMakeLists.txt, arm-none-eabi.cmake\nBuild: cmake -B build -DCMAKE_TOOLCHAIN_FILE=arm-none-eabi.cmake && cmake --build build\n";
    }
    Ok((t, if left.is_empty() { 0 } else { 5 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_startup_file_names_the_part_class() {
        assert_eq!(define_of("startup_stm32f401xe.s").as_deref(), Some("STM32F401xE"));
        assert_eq!(define_of("startup_stm32f103xb.s").as_deref(), Some("STM32F103xB"));
        assert_eq!(define_of("startup_stm32l476xx.s").as_deref(), Some("STM32L476xx"));
        assert_eq!(define_of("startup_stm32.s"), None);
    }
}
