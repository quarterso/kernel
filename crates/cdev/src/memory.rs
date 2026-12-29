//! Runs a program under valgrind, the sanitizers or Apple's `leaks`, and says in plain words what it did wrong with
//! memory and on which of the person's own lines.

use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use regex::Regex;
use roxmltree::{Document, Node};

use crate::build::{self, BuildRequest};
use crate::proc::{self, Stream};
use crate::source::{tidy, yours};
use crate::wsl::{Place, place_of, quote};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Program {
    pub path: PathBuf,
    pub args: Vec<String>,
    /// What the program reads from standard input. Empty means there is nothing to read.
    pub stdin: String,
    pub cwd: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemTool {
    /// Linux and WSL. Needs no special build, only -g to show lines.
    Valgrind,
    /// Everywhere. The program must be built with [`sanitizer_flags`].
    Sanitizers,
    /// Macs only. Finds leaks and nothing else.
    Leaks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Leak,
    InvalidRead,
    InvalidWrite,
    UseAfterFree,
    DoubleFree,
    Uninitialised,
    /// Past the end or before the start of a block or an array whose size is known.
    Overflow,
    BadFree,
    FdLeak,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub function: String,
    /// Empty when the tool did not know the file.
    pub path: PathBuf,
    pub line: u32,
    /// In the person's own code, not a library's.
    pub yours: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub kind: Kind,
    /// A few words, such as "Read past the end of a block".
    pub title: String,
    /// The size of the access, or what was leaked. 0 when the tool did not say.
    pub bytes: u64,
    /// For leaks: how many blocks.
    pub blocks: u64,
    /// How often this happened at the same place.
    pub count: u64,
    pub plain: String,
    /// The first of the person's own lines.
    pub at: Option<Frame>,
    /// The person's own frames first, then the library's. Each part runs from the innermost call outwards.
    pub stack: Vec<Frame>,
    pub allocated_at: Option<Frame>,
    pub freed_at: Option<Frame>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemReport {
    pub findings: Vec<Finding>,
    /// It ran to its end and nothing was found. With `missed` not empty, only part of the check ran: that is no clean pass.
    pub clean: bool,
    pub summary: String,
    /// False when the check could not run. `summary` says why.
    pub ran: bool,
    /// The program's own exit code. 128 plus the signal after a crash. `None` when the tool hides it.
    pub code: Option<i32>,
    /// Which kinds of fault were not looked for, and why, or in which files. Empty when the whole check ran.
    pub missed: String,
}

/// The flags to add when compiling and when linking, for [`MemTool::Sanitizers`].
pub fn sanitizer_flags() -> &'static [&'static str] {
    if cfg!(windows) {
        // clang on Windows has no finished support for the undefined part.
        &["-g", "-fno-omit-frame-pointer", "-fsanitize=address"]
    } else {
        &[
            "-g",
            "-fno-omit-frame-pointer",
            "-fsanitize=address,undefined",
        ]
    }
}

impl MemTool {
    /// Can this tool run for programs in this folder?
    pub fn available(self, folder: &Path) -> bool {
        match self {
            MemTool::Valgrind => place_of(folder).has("valgrind"),
            MemTool::Sanitizers => true,
            MemTool::Leaks => cfg!(target_os = "macos"),
        }
    }
}

/// Runs the program to its end and reports. `on_line` gets what the program prints, as it prints it.
pub fn check(
    program: &Program,
    tool: MemTool,
    cancel: &AtomicBool,
    mut on_line: impl FnMut(&str),
) -> MemReport {
    let place = place_of(&program.cwd);
    let Some(path) = crate::source::program(&program.path) else {
        return MemReport::not_run(format!(
            "{} is not there. Build the program first.",
            program.path.display()
        ));
    };
    let program = &Program {
        path,
        ..program.clone()
    };
    match tool {
        MemTool::Valgrind => valgrind(program, &place, cancel, &mut on_line),
        MemTool::Sanitizers => sanitizers(program, &place, cancel, &mut on_line),
        MemTool::Leaks => leaks(program, &place, cancel, &mut on_line),
    }
}

/// A second build of a make project with the sanitizers in it. It is made in a folder of its own, which goes away with
/// this, so the project and its programs stay as they are.
struct Second {
    program: PathBuf,
    folder: PathBuf,
    /// The object files and libraries in the copy that this build did not make again: nothing in them is checked.
    left: Vec<String>,
    /// The libraries that the program of this build takes from the project itself, where they have no checks in them.
    loaded: Vec<String>,
}

impl Drop for Second {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Puts a small script before each compiler, which adds the flags. So it does not matter how the Makefile names its
/// own. Lines are told as those of the real project, by `-ffile-prefix-map`.
/// The first line stops it when one of its names is empty: what is left of "$KERNEL_D/bin" then is the system's own.
/// A link that leads out of the project gets a copy of what is there in its place. The compilers, and the usual programs that copy and
/// delete, ask `guard` first: it says no to a place outside the copy that the person can write to, however the build came to name it.
/// A plain `cp` that only reads there is let by, and compiled files that come in that way are named. After a no, and for a link to too
/// much, the second build counts for nothing. The reason is left in a file `why`.
const SECOND: &str = r#": "${KERNEL_D:?}" "${KERNEL_ROOT:?}" "${KERNEL_NAME:?}" || exit 1
mkdir -p "$KERNEL_D/bin" "$KERNEL_D/src" "$KERNEL_D/tmp" || exit 1
[ "$(du -sk . | cut -f1)" -lt 1000000 ] || { echo "error: the project is larger than 1 GB"; exit 1; }
tar -cf - --exclude=./.git . | (cd "$KERNEL_D/src" && tar -xf -) || exit 1
# A link that names a place in the project by its whole path would be written through, into the project itself.
find "$KERNEL_D/src" -type l | while IFS= read -r l; do
    t=$(readlink "$l")
    case $t in
        "$KERNEL_ROOT"|"$KERNEL_ROOT"/*) rm -f "$l" && ln -s "$KERNEL_D/src${t#"$KERNEL_ROOT"}" "$l" || exit 1 ;;
    esac
done || exit 1
# Any other link out of the project gives way to a copy of what is there. One to /usr stays, where that is not ours to write.
# All links are gone through twice. One that names a place in the project, but goes on through such a link, waits for the second time:
# by then it leads to what is made in the copy.
{ find "$KERNEL_D/src" -type l; echo; find "$KERNEL_D/src" -type l; } | { unset CDPATH; here=$(cd "$KERNEL_D/src" && pwd -P) && root=$(cd "$KERNEL_ROOT" && pwd) && size=0 && again= && while IFS= read -r l; do
    [ "$l" ] || { again=yes; continue; }
    case $(readlink -f "$l") in "$here"|"$here"/*) continue ;; esac
    own=$KERNEL_ROOT${l#"$KERNEL_D/src"}
    [ "$again" ] || case $( { cd "${own%/*}" && cd "$(dirname "$(readlink "$own")")" && pwd; } 2> /dev/null )/ in "$root"/*) continue ;; esac
    at=$(readlink -f "$own")
    case $at in /usr/*) [ -w "$at" ] || continue ;; esac
    if [ -d "$at" ] || [ -f "$at" ]; then
        case $here in "${at%/}"/*) false ;; esac && [ $(find -L "$at" 2> /dev/null | head -n 50001 | wc -l) -le 50000 ] && size=$((size + $(du -skL "$at" | cut -f1))) && [ "$size" -le 500000 ] && rm -f "$l" && cp -RL "$at" "$l" && continue
        printf '%s is a link to %s, outside the project. That is too large to copy, or cannot be read whole.' "${l#"$KERNEL_D/src/"}" "$at" > "$KERNEL_D/why"
        exit 1
    fi
    [ -e "$at" ] || rm -f "$l"
done; } || exit 1
# What was built before gets the time of a mark, whatever a clock said. What is made again is newer than the mark.
# What a link out of the project leads to is not ours to touch. When that is newer than the mark by now, it is written down.
: > "$KERNEL_D/mark" && find "$KERNEL_D/src" PARTS -exec touch -c -r "$KERNEL_D/mark" {} + && cd "$KERNEL_D/src" && LINKED > "$KERNEL_D/ahead" || exit 1
cat > "$KERNEL_D/guard" << 'END' || exit 1
outside() {
    at=$(unset CDPATH; cd "$1" 2> /dev/null && pwd -P) || return 1
    case $at/ in "$(cd "$KERNEL_D" && pwd -P)"/*) return 1 ;; esac
}
stays() {
    outside "$1" || return 0
    [ -w "$at" ] || [ -w "$2" ] || return 0
    printf 'this build works in %s, which is not in the copy of the project that a second build is made in. It could go over your own files there.' "$at" > "$KERNEL_D/why"
    exit 1
}
asks() {
    case $1 in /dev/null|/dev/stdout) ;; /*) stays "${1%/*}/" "$1" ;; esac
}
# A compiled file from outside has no checks in it, also when its copy is new. It is written down, but what is in /usr is not.
brought() {
    outside "${1%/*}/" || return 0
    case $at/ in /usr/*) [ -w "$at" ] || return 0 ;; esac
    find -L "$1" PARTS -print 2> /dev/null | sed 's|^|./|' >> "$KERNEL_D/ahead"
}
# What cp only reads outside is let by: a whole path before the last word, with no link in it that the copy would get too. The
# options have to be plain ones and stand before the last word, or else every whole path is asked about.
reads() {
    [ "$plain" ] && [ "$1" != "$last" ] && links=$(find "$1" -type l) && [ -z "$links" ]
}
kind=$1 before= out= plain= last=
shift
if [ "$kind" = cp ]; then
    plain=yes
    for last in "$@"; do
        case $last in -*[!afnpruvR]*) plain= ;; esac
    done
    case $last in -*) plain= ;; esac
fi
for a in "$@"; do
    if [ "$kind" = compiler ]; then
        case $before in -o|--output) out=$a ;; -MF) asks "$a" ;; esac
        case $a in
            -o?*) out=${a#-o} ;;
            --output=*) out=${a#*=} ;;
            -MF/*) asks "${a#-MF}" ;;
            -Wl,*-[Mm]ap[=,]/*|-Map=/*) a=${a#*-[Mm]ap[=,]}; asks "${a%%,*}" ;;
        esac
    else
        case $a in
            /dev/null) ;;
            /*) brought "$a"; reads "$a" || asks "$a" ;;
            -*=/*) asks "${a#*=}" ;;
            -t/*|-[!-]*t/*) asks "/${a#*t/}" ;;
        esac
    fi
    before=$a
done
case $out in /dev/null) ;; */*) stays "${out%/*}/" "$out" ;; *) stays . . ;; esac
END
for c in cp mv rm ln ar install; do
    command -v $c > /dev/null || continue
    printf '#!/bin/sh\nPATH=$KERNEL_PATH\nexport PATH\nsh "$KERNEL_D/guard" %s "$@" && exec %s "$@"\n' $c $c > "$KERNEL_D/bin/$c"
    chmod +x "$KERNEL_D/bin/$c"
done
for c in cc gcc clang c99 g++ c++ clang++; do
    command -v $c > /dev/null || continue
    printf '#!/bin/sh\nPATH=$KERNEL_PATH\nexport PATH\nsh "$KERNEL_D/guard" compiler "$@" && exec %s "$@" FLAGS -Wno-error "-ffile-prefix-map=$KERNEL_D/src=$KERNEL_ROOT"\n' $c > "$KERNEL_D/bin/$c"
    chmod +x "$KERNEL_D/bin/$c"
done
KERNEL_PATH=$PATH; PATH=$KERNEL_D/bin:$PATH; export KERNEL_PATH PATH
# Where mktemp and the compilers put what is only for a while. It goes away with the copy.
TMPDIR=$KERNEL_D/tmp; export TMPDIR
cd "$KERNEL_D/src" && rm -f "$KERNEL_NAME" || exit 1
make -B
[ -f "$KERNEL_NAME" ] || make -B "$KERNEL_NAME"
[ -f "$KERNEL_NAME" ]"#;

/// The lines of [`SECOND`] that build with plain make. The steps of another build stand in their place.
const PLAIN: &str = "make -B\n[ -f \"$KERNEL_NAME\" ] || make -B \"$KERNEL_NAME\"\n";

/// The compilers that [`SECOND`] puts a script before.
const COMPILERS: [&str; 7] = ["cc", "gcc", "clang", "c99", "g++", "c++", "clang++"];

/// For `find`: the compiled files that can become a part of a program. Those in the packages of Node and Python count as the
/// system's own libraries.
const PARTS: &str = r"\( -name node_modules -o -name site-packages \) -prune -o -type f \( -name '*.o' -o -name '*.obj' -o -name '*.a' -o -name '*.so' -o -name '*.so.[0-9]*' -o -name '*.dylib' \)";

/// Lists the [`PARTS`] that links in the copy lead to outside of it, by the names that they have there. What a link leads to in the
/// copy is found without it, and what is in `/usr` is the system's. A folder that cannot be read is named itself.
const LINKED: &str = r#"here=$(pwd -P) && find . \( -name node_modules -o -name site-packages \) -prune -o -type l -print | while IFS= read -r l; do case $(readlink -f "$l") in "$here"/*|/usr/*) ;; *) find -H "$l" PARTS WHEN "$KERNEL_D/mark" -print || echo "$l" ;; esac; done"#;

/// [`LINKED`] for the files that are newer than the mark, or `! -newer`.
fn linked(when: &str) -> String {
    LINKED.replace("WHEN", when).replace("PARTS", PARTS)
}

/// Lists the [`PARTS`] in the copy, and those behind its links, that are not newer than the mark that [`SECOND`] made.
fn list_left() -> String {
    format!("cd \"$KERNEL_D/src\" && find . {PARTS} ! -newer \"$KERNEL_D/mark\" -print && cat \"$KERNEL_D/ahead\" && {}", linked("! -newer"))
}

/// Lists the libraries in the real project that the program of the second build loads. It is asked in the folder that the program
/// will run in, and with the same variables: `./lib` in an rpath or in LD_LIBRARY_PATH leads from there, not from the copy. That is
/// also so where `lib` is a link out of the project: the copy has a library of its own then, and the program does not load it. On a
/// Mac there is no ldd, so what a library loads itself is not seen there.
const LOADED: &str = r#"command -v ldd > /dev/null || command -v otool > /dev/null || exit 1
unset CDPATH
cd "$(pwd -P)" || exit 1
p=$KERNEL_D/src/$KERNEL_NAME
root=$(cd "$KERNEL_ROOT" && pwd -P) || exit 1
named() { otool -l "$p" | sed -n "s/^ *$1 \(.*\) (offset [0-9]*)\$/\1/p"; }
if command -v ldd > /dev/null; then
    ldd "$p" | sed -n -e 's/^[[:space:]]*//' -e 's/^.* => //' -e 's/ (0x[0-9a-f]*)$//p'
else
    named name | while IFS= read -r n; do
        case $n in
            @rpath/*) named path | while IFS= read -r r; do echo "$r/${n#@rpath/}"; done ;;
            *) echo "$n" ;;
        esac
    done
fi | while IFS= read -r l; do
    [ -f "$l" ] || continue
    d=$(dirname "$l")
    for at in "$(cd "$d" && pwd)/${l##*/}" "$(cd "$d" && pwd -P)/${l##*/}"; do
        case $at in
            */node_modules/*|*/site-packages/*) ;;
            "$root"/*) echo "./${at#"$root"/}"; break ;;
            "$KERNEL_ROOT"/*) echo "./${at#"$KERNEL_ROOT"/}"; break ;;
        esac
    done
done"#;

/// Whether a file is text. Compiled code has a zero byte near its start, and text has none. What cannot be read is not called text.
fn is_text(file: &Path) -> bool {
    let mut head = Vec::new();
    std::fs::File::open(file).and_then(|f| f.take(1024).read_to_end(&mut head)).is_ok() && !head.contains(&0)
}

/// The files that [`list_left`] or [`LOADED`] printed, named from the project's folder. A 3D model can also be called `.obj`: that one
/// is text, and no part of the program.
fn read_left(output: &str, copy: &Path) -> Vec<String> {
    let compiled = |l: &&str| !(l.ends_with(".obj") && is_text(&copy.join(l)));
    let mut left: Vec<String> = output.lines().filter_map(|l| l.strip_prefix("./")).filter(compiled).map(String::from).collect();
    left.sort();
    left.dedup();
    left
}

/// How a command can name the project's folder by its whole path, the longest first: `/private/tmp/app` has `/tmp/app` in it.
fn spellings(root: &Path) -> Vec<String> {
    let place = place_of(root);
    let both = [Some(place.path(root)), root.canonicalize().ok().map(|r| place.path(&r))];
    let mut all: Vec<String> = both.into_iter().flatten().map(|r| r.trim_end_matches('/').to_string()).filter(|r| !r.is_empty()).collect();
    all.sort_by_key(|r| std::cmp::Reverse(r.len()));
    all.dedup();
    all
}

/// Whether a path ends here, so that `/work/app` is not found in `/work/app2`.
fn ends(rest: &str) -> bool {
    !rest.starts_with(|c: char| c.is_alphanumeric() || "_-.".contains(c))
}

/// The text with each whole path into the project turned into one into its copy.
fn moved(text: &str, project: &[String], copy: &str) -> String {
    let mut text = text.to_string();
    for from in project {
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(i) = rest.find(from.as_str()) {
            let after = &rest[i + from.len()..];
            out += &rest[..i];
            out += if ends(after) { copy } else { from.as_str() };
            rest = after;
        }
        out += rest;
        text = out;
    }
    text
}

/// Stands for the project's folder in a command that is only read. That folder can have a blank in its name, and `.` is another
/// folder once the command went somewhere.
const HERE: &str = "\u{1}";

/// The option with a folder or a file that a word is, by its short letter, and what is joined to it: `-C/lib`, `-sC` or `-o`.
fn option(word: &str) -> Option<(char, &str)> {
    for (name, letter) in [("--directory", 'C'), ("--build", 'B'), ("--output", 'o')] {
        if let Some(rest) = word.strip_prefix(name)
            && (rest.is_empty() || rest.starts_with('='))
        {
            return Some((letter, rest.trim_start_matches('=')));
        }
    }
    // The options of make without a value can stand before it in the same word.
    let short = word.strip_prefix('-')?.trim_start_matches(|c: char| "bdeiknpqrRstvw".contains(c));
    let letter = short.chars().next().filter(|c| "CBfo".contains(*c))?;
    Some((letter, &short[1..]))
}

/// The folder to go to or the output that a word names, with the letter of its option. The option is in the word or is the one before.
fn named<'a>(before: &str, word: &'a str) -> Option<(char, &'a str)> {
    let joined = option(word).filter(|(_, rest)| !rest.is_empty());
    let apart = || option(before).filter(|(_, rest)| rest.is_empty()).map(|(letter, _)| (letter, word));
    joined.or_else(apart).filter(|(letter, _)| *letter != 'f')
}

/// Where a path of a command leads from the folder that the command is in. [`HERE`] stands for the project's.
fn goes_to(root: &Path, at: &Path, path: &str) -> PathBuf {
    match path.strip_prefix(HERE) {
        Some(rest) => root.join(rest.trim_start_matches('/')),
        None => at.join(path),
    }
}

/// Whether a text names a whole path that is neither in the project nor one of the system's tools. A second build could write
/// there, over what the person's own build made.
fn leads_out(text: &str, project: &[String]) -> bool {
    text.match_indices('/').any(|(i, _)| {
        let joined = || text[..i].rsplit(char::is_whitespace).next().and_then(option).is_some_and(|(_, rest)| rest.is_empty());
        let begins = text[..i].chars().next_back().is_none_or(|c| c.is_whitespace() || "=:,'\"".contains(c)) || joined();
        let path = &text[i..];
        let ours = project.iter().any(|p| path.strip_prefix(p.as_str()).is_some_and(ends));
        begins && !ours && !["/usr/", "/opt/", "/bin/", "/lib/"].iter().any(|s| path.starts_with(s))
    })
}

/// The path of a folder in the project, from the project's own. None for one that is outside, also through a link.
fn inside(root: &Path, folder: &Path) -> Option<String> {
    let real = folder.canonicalize().ok().zip(root.canonicalize().ok());
    if real.as_ref().is_some_and(|(f, r)| !f.starts_with(r)) {
        return None;
    }
    let from_real = || real.as_ref().and_then(|(f, r)| f.strip_prefix(r).ok());
    let rest = folder.strip_prefix(root).ok().or_else(from_real)?;
    let below = rest.components().all(|c| matches!(c, Component::Normal(_)));
    let name = rest.to_string_lossy().replace('\\', "/");
    below.then_some(name)
}

/// A setting before a command or behind `make`, such as `CC=clang`.
fn setting(word: &str) -> Option<(&str, &str)> {
    word.split_once('=').filter(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

/// Words in the name of a target that puts the program somewhere outside the project: on the computer, on a board or on a server.
const AWAY: [&str; 7] = ["install", "uninstall", "flash", "upload", "deploy", "burn", "dfu"];

/// Whether a call of make asks for such a target. The names of folders, files and settings do not count.
fn goes_away(command: &str) -> bool {
    let words: Vec<&str> = command.split_whitespace().collect();
    words.iter().enumerate().any(|(i, w)| {
        let named = !w.starts_with('-') && !w.contains(['=', '.', '/']) && !(i > 0 && ["-C", "-f"].contains(&words[i - 1]));
        named && w.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|part| AWAY.contains(&part))
    })
}

/// The command of a build step with `-B` for each make in it, so that all is built again: `make debug` is `make -B debug`. None
/// when the step is more than calls of make in the project, or when the copy in which the second build runs cannot stand in for a
/// place that it names. Then only the build itself can say what it does, and no second one is made of it.
pub fn make_again(root: &Path, step: &BuildRequest) -> Option<String> {
    inside(root, &step.cwd)?;
    let project = spellings(root);
    let command = step.command.trim();
    // The two that are asked for often and lead nowhere else: how many processors there are, and the folder of the step.
    let bare = command.replace("$(nproc)", "").replace("$PWD", "").replace("&&", "");
    if bare.contains([';', '|', '&', '<', '>', '`', '~', '$', '\\', '\n', '\r']) || leads_out(command, &project) {
        return None;
    }
    // A folder outside the project is not in the copy. Make would fail there, or write into the real one through a link.
    let marked = moved(command, &project, HERE).replace(['"', '\''], "").replace("$PWD", ".");
    for part in marked.split("&&") {
        let mut at = step.cwd.clone();
        let mut before = "";
        for word in part.split_whitespace() {
            if let Some(('C', path)) = named(before, word) {
                at = goes_to(root, &at, path);
                inside(root, &tidy(&at))?;
            }
            before = word;
        }
    }
    // The build with checks in it would go over the program that the person uses, or onto the board.
    if goes_away(command) {
        return None;
    }
    // PATH is only searched. What else is set can be a place to write to.
    let kept = |(name, value): &(String, String)| setting(&format!("{name}=")).is_some() && (name == "PATH" || !(value.contains(['~', '$', '\n']) || leads_out(value, &project)));
    if !step.env.iter().all(kept) {
        return None;
    }
    // A compiler of another name or by its whole path has no script before it. Of a mixed build only a part would then be
    // watched, and look whole.
    let mut set = step.env.iter().map(|(n, v)| (n.as_str(), v.as_str())).chain(command.split_whitespace().filter_map(setting));
    let watched = |value: &str| value.trim_matches(['"', '\'']).split_whitespace().next().is_none_or(|c| COMPILERS.contains(&c));
    if set.any(|(name, value)| ["CC", "CXX"].contains(&name) && !watched(value)) {
        return None;
    }
    let parts: Option<Vec<String>> = command.split("&&").map(again).collect();
    parts.map(|p| p.join(" && "))
}

/// One call of make, with the settings before it, and with `-B`. None for any other program.
fn again(part: &str) -> Option<String> {
    let part = part.trim();
    let mut rest = part;
    loop {
        let (word, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if matches!(word, "make" | "gmake") {
            let before = &part[..part.len() - rest.len()];
            return Some(format!("{before}{word} -B {after}").trim_end().to_string());
        }
        setting(word).filter(|(_, value)| !value.contains(['"', '\'']))?;
        rest = after.trim_start();
    }
}

/// Stands for `&&` where a command is read word by word, as `&` alone is something else.
const AND: &str = "\u{2}";

/// The command without its quotes. A text in quotes that goes to a folder, as behind `sh -c`, gets brackets in their place: what it
/// does ends with it in the same way.
fn unquoted(command: &str) -> String {
    let (mut out, mut rest) = (String::new(), command);
    while let Some(i) = rest.find(['"', '\'']) {
        let mark = &rest[i..i + 1];
        out += &rest[..i];
        rest = &rest[i + 1..];
        let Some(end) = rest.find(mark) else { continue };
        let inner = unquoted(&rest[..end]);
        let goes = inner.split(|c: char| c.is_whitespace() || "();&|`".contains(c)).any(|w| w == "cd" || w == "pushd");
        out += &if goes { format!(" ( {inner} ) ") } else { inner };
        rest = &rest[end + 1..];
    }
    out + rest
}

/// Whether a step calls make, ninja or a compiler, and goes to a folder outside the project or names one. What it leaves there is not
/// in the copy, so nobody finds it. Where a folder to go to, an output or a setting hangs on a variable, it counts as outside. A path
/// in `/usr` or `/opt` does so only as a folder to go to or an output: elsewhere it is a tool or a library of the system. So does a `..`
/// once nobody can say for sure in which folder the step is: this is no shell, and a wrong guess is a wrong green sign.
pub fn builds_outside(root: &Path, step: &BuildRequest) -> bool {
    let project = spellings(root);
    let mut text = unquoted(&moved(&step.command, &project, HERE)).replace("/dev/null", "");
    for (from, to) in [("$(pwd)", "."), ("`pwd`", "."), ("${PWD}", "."), ("$PWD", "."), ("$(nproc)", "1"), ("$?", "0"), ("\\\n", " "), (">&", ">"), ("&>", ">"), ("|| exit", "&& exit")] {
        text = text.replace(from, to);
    }
    // What stands between two commands is a word too.
    let mut spaced = String::new();
    for c in text.replace("&&", AND).chars() {
        match c {
            '(' | ')' | ';' | '&' | '|' | '`' | '\u{2}' => spaced.extend([' ', c, ' ']),
            '\n' => spaced += " ; ",
            '<' | '>' => spaced.push(' '),
            _ => spaced.push(c),
        }
    }
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let builds = words.iter().any(|w| {
        let name = w.rsplit('/').next().unwrap_or(w);
        // gcc-12 is gcc, and clang-format is no compiler.
        let plain = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '-' || c == '.');
        ["make", "gmake", "ninja", "meson", "--build"].contains(&name) || COMPILERS.contains(&name) || COMPILERS.contains(&plain)
    });
    let far = |t: &str| ["~/", "$HOME", "${HOME}", "$(HOME)"].iter().any(|h| t.contains(*h)) || leads_out(t, &project);
    let away = |folder: &Path| inside(root, &tidy(folder)).is_none();
    let climbs = |path: &str| path.split('/').any(|p| p == "..");
    let climbs_out = |value: &str| moved(value, &project, HERE).split_whitespace().any(|v| climbs(v) && away(&goes_to(root, &step.cwd, v)));
    let mut out = away(&step.cwd) || far(&text) || step.env.iter().any(|(name, value)| name != "PATH" && (far(value) || climbs_out(value)));
    // The folder that the step is in by now, and whether that is sure. It is not once brackets, a pipe, a branch or a loop end behind a
    // cd, or a `;` behind one that had an `&&` before it: the cd may not have been done, or it counts no more.
    let mut at = step.cwd.clone();
    // Where the `-C` of the call that is read have led: each goes on from the one before.
    let mut call: Option<PathBuf> = None;
    let mut before = "";
    let (mut sure, mut gone, mut maybe) = (true, false, false);
    let (mut then, mut either) = (false, false);
    for &w in &words {
        match w {
            AND => (then, either) = (true, false),
            "|" => {
                sure &= !gone;
                either = true;
            }
            ";" if before != AND && before != "|" => {
                sure &= !maybe;
                (then, either) = (false, false);
            }
            ")" | "`" | "&" | "}" | "else" | "elif" | "fi" | "done" | "esac" | "popd" => sure &= !gone,
            "do" => sure = false,
            _ => {}
        }
        let goes = before == "cd" || before == "pushd";
        if goes && w == "-" {
            // Back to a folder that was looked at, unless the step has not been in any other.
            out |= !(sure && gone);
            sure = false;
            before = w;
            continue;
        }
        // An option of cd, such as -P. The folder comes behind it.
        if goes && w.starts_with('-') {
            continue;
        }
        // A cd with nothing behind it goes home.
        out |= goes && (w == AND || "();&|`".contains(w));
        let option = named(before, w);
        let folder = if goes { Some(w) } else { option.map(|(_, path)| path) };
        if [AND, ";", "|", "&", "(", ")", "`"].contains(&w) {
            call = None;
        }
        let path = folder.unwrap_or_else(|| w.rsplit('=').next().unwrap_or(w));
        // `$CFLAGS` and `-I$SDK/include` are no place to write to. `O=$OUT` and `$OUT/libx.a` can be one.
        let hidden = path.contains('$') && (w.contains('=') || (path.contains('/') && !w.starts_with('-')));
        if folder.is_some() || hidden || climbs(path) {
            let from = call.as_ref().filter(|_| !goes && option.is_some_and(|(letter, _)| letter == 'C')).unwrap_or(&at);
            let to = goes_to(root, from, path);
            if !goes && option.is_some_and(|(letter, _)| letter == 'C') {
                call = Some(tidy(&to));
            }
            out |= path.contains('$') || path.starts_with('~') || away(&to);
            // Not sure: it can be back where it began, which counts for a link there.
            out |= !sure && (climbs(path) || away(&goes_to(root, &step.cwd, path)));
            if goes {
                at = to;
                gone = true;
                sure &= !either;
                maybe |= then;
            }
        }
        before = w;
    }
    builds && out
}

/// The script of the second build. `copy` is where the copy of the project is. With no `steps` it is plain make.
fn script(root: &Path, steps: &[BuildRequest], copy: &str) -> Result<String, String> {
    let all = SECOND.replace("FLAGS", &sanitizer_flags().join(" ")).replace("LINKED", &linked("-newer")).replace("PARTS", PARTS);
    if steps.is_empty() {
        return Ok(all);
    }
    let project = spellings(root);
    let mut lines = String::new();
    for s in steps {
        let (Some(at), Some(command)) = (inside(root, &s.cwd), make_again(root, s)) else {
            return Err(format!("a copy of the project cannot be built by {}.", s.command.trim()));
        };
        lines += &format!("(cd \"$KERNEL_D/src\"/{} || exit 1\n", quote(&at));
        for (name, value) in &s.env {
            lines += &format!("export {name}={}\n", quote(&moved(value, &project, copy)));
            if name == "PATH" {
                lines += "KERNEL_PATH=$PATH; PATH=$KERNEL_D/bin:$PATH; export KERNEL_PATH PATH\n";
            }
        }
        // A step that fails may leave a library of the first build in place, without the checks in it.
        lines += &format!("{}\n) || exit 1\n", moved(&command, &project, copy));
    }
    lines += "[ -f \"$KERNEL_NAME\" ] || echo \"kernel: error: this build does not make $KERNEL_NAME\"\n";
    Ok(all.replace(PLAIN, &lines))
}

fn second_build(root: &Path, steps: &[BuildRequest], program: &Program, cancel: &AtomicBool) -> Result<Second, String> {
    let place = place_of(root);
    if cfg!(windows) && place == Place::Here {
        return Err("it needs Linux.".into());
    }
    let name = program
        .path
        .strip_prefix(root)
        .map_err(|_| "the program is not in the project's folder.".to_string())?;
    let (theirs, folder) = place.temp("second");
    let mut second = Second {
        program: folder.join("src").join(name),
        folder,
        left: vec![],
        loaded: vec![],
    };
    let command = script(root, steps, &format!("{theirs}/src"))?;
    let env = [
        ("KERNEL_D", theirs),
        ("KERNEL_ROOT", place.path(root)),
        ("KERNEL_NAME", name.to_string_lossy().replace('\\', "/")),
    ]
    .map(|(k, v)| (k.to_string(), v))
    .to_vec();
    let run = |command: String, cwd: &Path| {
        let request = BuildRequest {
            command,
            cwd: cwd.to_path_buf(),
            env: env.clone(),
        };
        build::run(&request, cancel, |_| {})
    };
    let built = run(command, root);
    // It counts also when the build went on after it.
    if let Ok(why) = std::fs::read(second.folder.join("why")) {
        return Err(String::from_utf8_lossy(&why).into_owned());
    }
    if built.ok {
        let list = run(list_left(), root);
        if !list.ok {
            return Err("what the build with checks did not make again could not be listed.".into());
        }
        let loaded = run(LOADED.to_string(), &program.cwd);
        if !loaded.ok {
            return Err("which libraries the program with checks loads could not be read.".into());
        }
        let copy = second.folder.join("src");
        second.left = read_left(&list.output, &copy);
        second.loaded = read_left(&loaded.output, &copy);
        second.loaded.retain(|l| !second.left.contains(l));
        return Ok(second);
    }
    let first = built
        .diagnostics
        .iter()
        .find(|d| d.severity == build::Severity::Error);
    Err(match first {
        Some(d) => format!("the build with checks failed: {}", d.message),
        None => "the build with checks failed.".to_string(),
    })
}

/// Checks a program of a make project in two ways, and puts what they found together. Valgrind, or `leaks` on a Mac,
/// watches the program as it is. It does not see a write past an array that is no block of its own, so a second build
/// with the sanitizers runs after it. The program runs twice, with the same arguments and the same input.
pub fn check_project(
    root: &Path,
    program: &Program,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> MemReport {
    check_build(root, &[], &[], program, cancel, on_line)
}

/// [`check_project`] for a project that is built by more than plain `make`. The second build does the same `steps` in their
/// order, each in its own folder and with its own variables. When [`make_again`] has no answer for one of them, no second build
/// is made, and the report says what was not looked for. `skipped` names the steps that the caller left out for that reason. The
/// copy has what they left. When that is compiled code, or any other that this build did not make again, `missed` names it.
pub fn check_build(
    root: &Path,
    steps: &[BuildRequest],
    skipped: &[String],
    program: &Program,
    cancel: &AtomicBool,
    on_line: impl FnMut(&str),
) -> MemReport {
    let tool = if cfg!(target_os = "macos") {
        MemTool::Leaks
    } else {
        MemTool::Valgrind
    };
    let first = check(program, tool, cancel, on_line);
    if cancel.load(Ordering::Relaxed) {
        return stopped(first);
    }
    let mut left = String::new();
    let second = match second_build(root, steps, program, cancel) {
        Err(why) => MemReport::not_run(why),
        Ok(s) => {
            let program = Program {
                path: s.program.clone(),
                ..program.clone()
            };
            let r = check(&program, MemTool::Sanitizers, cancel, |_| {});
            if r.ran {
                left = format!("{} {}", not_again(&s.left, skipped), not_own(&s.loaded)).trim().to_string();
            }
            r
        }
    };
    both(first, second, cancel.load(Ordering::Relaxed), left)
}

/// What only the second build looks for.
fn only_second() -> &'static str {
    if cfg!(target_os = "macos") { "Bad reads and writes" } else { "Writes past the end of an array" }
}

/// The first three names, and how many more there are.
fn few(files: &[String]) -> String {
    let named = files.iter().take(3).map(String::as_str).collect::<Vec<_>>().join(", ");
    if files.len() > 3 { format!("{named} and {} more", files.len() - 3) } else { named }
}

/// What is said of the libraries that the checked program took from the project itself. Nothing when there are none.
fn not_own(files: &[String]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let them = if files.len() == 1 { "it" } else { "them" };
    format!("{} were not looked for in {}: the program with checks loads {them} from the project itself, as your own build made {them}, without the checks.", only_second(), few(files))
}

/// What is said of compiled files that the second build did not make again. Nothing when there are none.
fn not_again(files: &[String], skipped: &[String]) -> String {
    if files.is_empty() {
        return String::new();
    }
    let what = only_second();
    let named = few(files);
    let them = if files.len() == 1 { "it" } else { "them" };
    let steps = match skipped {
        [] => String::new(),
        [one] => format!(" This step cannot be repeated with the checks: {one}."),
        all => format!(" These steps cannot be repeated with the checks: {}.", all.join(", ")),
    };
    format!("{what} were not looked for in {named}: the build with checks did not make {them} again.{steps} What is left from another build does not count once you clean that build and check again.")
}

/// The check was stopped between its two parts: what the first found is not all of it.
fn stopped(mut first: MemReport) -> MemReport {
    if first.ran {
        first.missed = "It was stopped before the second check.".into();
        first.summary = format!("{} {}", first.summary, first.missed);
    }
    first
}

/// `left` is what [`not_again`] and [`not_own`] say.
fn both(first: MemReport, second: MemReport, cancelled: bool, left: String) -> MemReport {
    if !first.ran && !second.ran {
        return MemReport::not_run(format!(
            "{} The second check did not run either: {}",
            first.summary, second.summary
        ));
    }
    // `leaks` finds lost blocks and nothing else. Valgrind sees every block from malloc, and no write past an array that
    // is none. The sanitizers do not see a value that was never set.
    let mac = cfg!(target_os = "macos");
    let (code, missed) = match (first.ran, second.ran) {
        (true, true) => (first.code, String::new()),
        (true, false) => {
            let what = if mac {
                "Only leaks were looked for. Bad reads, bad writes and double frees were not looked for"
            } else {
                "Writes past the end of an array were not looked for"
            };
            (first.code, format!("{what}: {}", second.summary))
        }
        _ => {
            let what = if mac { "Leaks" } else { "Values that were never set" };
            (second.code, format!("{what} were not looked for. {}", first.summary))
        }
    };
    let missed = [left, missed].into_iter().filter(|m| !m.is_empty()).collect::<Vec<_>>().join(" ");
    let lost = |f: &Finding| matches!(f.kind, Kind::Leak | Kind::FdLeak);
    let mut findings = first.findings;
    for f in second.findings {
        let known = |g: &Finding| {
            lost(g) == lost(&f)
                && match (&g.at, &f.at) {
                    (Some(a), Some(b)) => (&a.path, a.line) == (&b.path, b.line),
                    _ => g.title == f.title,
                }
        };
        if !findings.iter().any(known) {
            findings.push(f);
        }
    }
    // A leak does no harm to this run. The others do, so they come first.
    findings.sort_by_key(lost);
    let mut out = report(findings, code, cancelled);
    if !missed.is_empty() {
        out.summary = format!("{} {missed}", out.summary);
        out.missed = missed;
    }
    out
}

fn valgrind(
    program: &Program,
    place: &Place,
    cancel: &AtomicBool,
    on_line: &mut dyn FnMut(&str),
) -> MemReport {
    if !place.has("valgrind") {
        return MemReport::not_run(if cfg!(target_os = "macos") {
            "Valgrind does not run on this Mac. Use the sanitizers, or leaks.".into()
        } else if matches!(place, Place::Here) && cfg!(windows) {
            "Valgrind runs on Linux only. Pick WSL for this folder, or use the sanitizers.".into()
        } else {
            "Valgrind is not installed. On Ubuntu and in WSL: sudo apt install valgrind".into()
        });
    }
    let (theirs, ours) = place.temp("xml");
    let mut args: Vec<String> = [
        "--xml=yes",
        "--leak-check=full",
        "--show-leak-kinds=all",
        "--track-origins=yes",
        "--track-fds=yes",
        "--num-callers=30",
        "--child-silent-after-fork=yes",
    ]
    .map(String::from)
    .to_vec();
    args.push(format!("--xml-file={theirs}"));
    args.push(place.path(&program.path));
    args.extend(program.args.iter().cloned());
    // Without this valgrind may go to the network for debug files, and a small check takes a minute.
    let env = [("DEBUGINFOD_URLS".to_string(), String::new())];
    let ready = place.command("valgrind", &args, &program.cwd, &env);
    let mut lacks = None;
    let ended = proc::run(ready, &program.stdin, true, cancel, &mut |_, line| {
        on_line(line);
        lacks = lacks.take().or_else(|| lacks_library(line));
    });
    let xml = std::fs::read(&ours)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let _ = std::fs::remove_file(&ours);
    match ended {
        Err(error) => MemReport::not_run(format!("Valgrind could not start: {error}")),
        Ok(end) if end.code == 127 && lacks.is_some() => did_not_start(&lacks.unwrap_or_default()),
        Ok(_) if xml.is_empty() => {
            MemReport::not_run("Valgrind gave no report. Is the program a Linux program?".into())
        }
        Ok(end) => report(
            read_valgrind(&xml, &program.cwd),
            Some(end.code),
            end.cancelled,
        ),
    }
}

fn sanitizers(
    program: &Program,
    place: &Place,
    cancel: &AtomicBool,
    on_line: &mut dyn FnMut(&str),
) -> MemReport {
    // A plain build would run and report nothing, which looks like good news and is not.
    let bytes = std::fs::read(&program.path).unwrap_or_default();
    let has = |name: &[u8]| bytes.windows(name.len()).any(|w| w == name);
    if !has(b"__asan_") && !has(b"__ubsan_") && !has(b"__msan_") && !has(b"__lsan_") {
        return MemReport::not_run(format!(
            "This program was built without the sanitizers. Build it again with {}",
            sanitizer_flags().join(" ")
        ));
    }
    let linux = matches!(place, Place::Wsl(_)) || cfg!(target_os = "linux");
    let leaks = if linux { ":detect_leaks=1" } else { "" };
    let env = [
        (
            "ASAN_OPTIONS".to_string(),
            format!("color=never:detect_stack_use_after_return=1{leaks}"),
        ),
        (
            "UBSAN_OPTIONS".to_string(),
            "color=never:print_stacktrace=1".to_string(),
        ),
        ("DEBUGINFOD_URLS".to_string(), String::new()),
    ];
    let mut text = proc::Kept::default();
    let ready = place.command(
        &place.path(&program.path),
        &program.args,
        &program.cwd,
        &env,
    );
    let ended = proc::run(ready, &program.stdin, false, cancel, &mut |stream, line| {
        on_line(line);
        if stream == Stream::Err {
            text.push(line);
        }
    });
    let lacks = text.text.lines().find_map(lacks_library);
    match ended {
        Err(error) => MemReport::not_run(format!("The program could not start: {error}")),
        Ok(end) if end.code == 127 && lacks.is_some() => did_not_start(&lacks.unwrap_or_default()),
        Ok(end) => {
            let name =
                |module: &str, offsets: &[String]| addr2line(place, &program.cwd, module, offsets);
            report(
                Text::read(&text.text, &program.cwd, &name),
                Some(end.code),
                end.cancelled,
            )
        }
    }
}

fn leaks(
    program: &Program,
    place: &Place,
    cancel: &AtomicBool,
    on_line: &mut dyn FnMut(&str),
) -> MemReport {
    if !cfg!(target_os = "macos") {
        return MemReport::not_run(
            "leaks is a Mac tool. Use valgrind or the sanitizers here.".into(),
        );
    }
    let mut args = vec![
        "--atExit".to_string(),
        "--".to_string(),
        program.path.to_string_lossy().into_owned(),
    ];
    args.extend(program.args.iter().cloned());
    let env = [("MallocStackLogging".to_string(), "1".to_string())];
    let (mut text, mut theirs) = (proc::Kept::default(), true);
    let ended = proc::run(
        place.command("leaks", &args, &program.cwd, &env),
        &program.stdin,
        false,
        cancel,
        &mut |stream, line| {
            // The program prints first, then the report starts with this line.
            theirs &= !(line.starts_with("Process ") || line.starts_with("leaks("));
            if theirs && stream == Stream::Out {
                on_line(line);
            }
            text.push(line);
        },
    );
    match ended {
        Err(error) => MemReport::not_run(format!("leaks could not start: {error}")),
        Ok(end) if !end.cancelled && !text.text.contains("total leaked bytes") => {
            MemReport::not_run(
                "leaks gave no report. The program may have crashed before its end.".into(),
            )
        }
        Ok(end) => report(read_leaks(&text.text, &program.cwd), None, end.cancelled),
    }
}

impl MemReport {
    /// Says that these steps may have compiled code outside the project, see [`builds_outside`]. Then the check is no whole one.
    pub fn leave_outside(&mut self, steps: &[String]) {
        if steps.is_empty() {
            return;
        }
        let why = format!("{} were not looked for in what this may compile outside the project: {}.", only_second(), steps.join(", "));
        self.summary = format!("{} {why}", self.summary);
        self.missed = if self.missed.is_empty() { why } else { format!("{} {why}", self.missed) };
    }

    fn not_run(summary: String) -> MemReport {
        MemReport {
            findings: vec![],
            clean: false,
            summary,
            ran: false,
            code: None,
            missed: String::new(),
        }
    }
}

/// What Linux writes when a program does not run because a library of its is missing or is another one. The program then ends with
/// 127 and did nothing, which would look like a run without a fault.
fn lacks_library(line: &str) -> Option<String> {
    ["error while loading shared libraries: ", "symbol lookup error: "].iter().find_map(|w| line.split_once(w)).map(|(_, why)| why.trim().to_string())
}

fn did_not_start(why: &str) -> MemReport {
    MemReport::not_run(format!("The program did not run, because one of its libraries is missing or is not the right one: {why}"))
}

/// Whether a program with this exit code was ended by a crash. On Linux and a Mac that is 128 plus a signal's number:
/// signals go up to 64, so 255 from `return -1` is a plain exit code. On Windows it is one of the system's errors, such
/// as 0xC0000005 for a bad memory access, and no program of the other systems ends with such a number. Four of them do not
/// begin with 0xC: data at an odd address, a breakpoint that nobody waits for, an abort, and a C++ exception nobody caught.
fn is_crash(code: i32) -> bool {
    let word: u32 = code.cast_unsigned();
    (129..=192).contains(&code) || word >> 28 == 0xC || matches!(word, 0x8000_0002 | 0x8000_0003 | 0x4000_0015 | 0xE06D_7363)
}

fn report(findings: Vec<Finding>, code: Option<i32>, cancelled: bool) -> MemReport {
    let crashed = code.is_some_and(is_crash) && !cancelled;
    let clean = findings.is_empty() && !cancelled && !crashed;
    let mut summary = match findings.as_slice() {
        [] if cancelled => "Stopped before the end. Nothing was found until then.".to_string(),
        [] if crashed => {
            "The program crashed, but the tool saw no memory error before it.".to_string()
        }
        [] => "No memory problems found.".to_string(),
        [one] => format!("1 problem: {}{}.", one.title, on(one.at.as_ref())),
        [first, ..] => format!(
            "{} problems. The first: {}{}.",
            findings.len(),
            first.title,
            on(first.at.as_ref())
        ),
    };
    if cancelled && !findings.is_empty() {
        summary.push_str(" It was stopped before the end, so there may be more.");
    }
    if !findings.is_empty() && findings.iter().all(|f| f.at.is_none()) {
        summary.push_str(" Build with -g to see the lines.");
    }
    MemReport {
        findings,
        clean,
        summary,
        ran: true,
        code,
        missed: String::new(),
    }
}

/// What was found, before it is put in words.
#[derive(Default)]
struct Facts {
    kind: Option<Kind>,
    write: bool,
    bytes: u64,
    blocks: u64,
    count: u64,
    stack: Vec<Frame>,
    allocated: Vec<Frame>,
    freed: Vec<Frame>,
    /// Where the address was, next to a known block.
    near: Option<Near>,
    address: Option<u64>,
    /// `nums`, declared on that line, when the tool named a variable.
    variable: Option<(String, u32)>,
    leak: LeakKind,
    file: Option<String>,
    /// The tool's own words, for what we have no better ones for.
    said: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    After,
    Before,
    Inside,
}

struct Near {
    distance: u64,
    side: Side,
    size: u64,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum LeakKind {
    #[default]
    Lost,
    Indirect,
    Possible,
    Reachable,
}

fn count_of(n: u64, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

fn first_own(stack: &[Frame]) -> Option<Frame> {
    stack.iter().find(|f| f.yours && f.line > 0).cloned()
}

fn spot(frame: &Frame) -> String {
    let file = frame
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("line {} of {file}", frame.line)
}

fn on(frame: Option<&Frame>) -> String {
    frame.map(|f| format!(", {}", spot(f))).unwrap_or_default()
}

impl Facts {
    fn finish(self) -> Finding {
        let allocated_at = first_own(&self.allocated);
        let freed_at = first_own(&self.freed);
        let at = first_own(&self.stack);
        let kind = self.kind.unwrap_or(Kind::Other);
        let (title, plain) =
            self.words(kind, at.as_ref(), allocated_at.as_ref(), freed_at.as_ref());
        let (mut stack, library): (Vec<Frame>, Vec<Frame>) =
            self.stack.into_iter().partition(|f| f.yours);
        stack.extend(library);
        Finding {
            kind,
            title,
            bytes: self.bytes,
            blocks: self.blocks,
            count: self.count.max(1),
            plain,
            at,
            stack,
            allocated_at,
            freed_at,
        }
    }

    fn words(
        &self,
        kind: Kind,
        at: Option<&Frame>,
        allocated: Option<&Frame>,
        freed: Option<&Frame>,
    ) -> (String, String) {
        let does = if self.write { "writes" } else { "reads" };
        let verb = if self.write { "Write" } else { "Read" };
        let size = if self.bytes > 0 {
            format!(" {}", count_of(self.bytes, "byte"))
        } else {
            String::new()
        };
        let made = allocated
            .map(|f| format!(" The block was allocated at {}.", spot(f)))
            .unwrap_or_default();
        match kind {
            Kind::Overflow => {
                let before = self.near.as_ref().is_some_and(|n| n.side == Side::Before);
                let edge = if before {
                    "before the start"
                } else {
                    "past the end"
                };
                let gap = match &self.near {
                    Some(n) if n.distance > 0 => format!("{} ", count_of(n.distance, "byte")),
                    _ => String::new(),
                };
                let (what, plain) = match (&self.variable, &self.near) {
                    (Some((name, line)), _) => (
                        name.clone(),
                        format!(
                            "This {does}{size} {gap}{edge} of {name}, declared on line {line}."
                        ),
                    ),
                    (None, Some(n)) => (
                        "a block".to_string(),
                        format!(
                            "This {does}{size} {gap}{edge} of a block of {}.{made}",
                            count_of(n.size, "byte")
                        ),
                    ),
                    (None, None) => ("an array".to_string(), format!("{}.", sentence(&self.said))),
                };
                (
                    format!("{verb} {edge} of {what}"),
                    format!("{plain} An array of n elements has indexes 0 to n - 1."),
                )
            }
            Kind::InvalidRead | Kind::InvalidWrite => {
                if self.address.is_some_and(|a| a < 4096) {
                    let plain = format!(
                        "This {does}{size} at address {:#x}. That is what following a NULL pointer gives. Check the pointer before you use it.",
                        self.address.unwrap_or(0)
                    );
                    return (format!("{verb} through a NULL pointer"), plain);
                }
                let plain = format!(
                    "This {does}{size} at an address that is not yours.{made} The pointer may never have been set, or an index is far out of range."
                );
                (format!("{verb} outside your memory"), plain)
            }
            Kind::UseAfterFree => {
                let by = freed
                    .map(|f| format!(" at {}", spot(f)))
                    .unwrap_or_default();
                (
                    format!("{verb} after free"),
                    format!(
                        "This {does}{size} in a block that was already freed{by}.{made} Move the free below the last use."
                    ),
                )
            }
            Kind::DoubleFree => {
                let by = freed
                    .map(|f| format!(" at {}", spot(f)))
                    .unwrap_or_default();
                (
                    "Freed twice".into(),
                    format!(
                        "This block was already freed{by}.{made} Free each block once, and set the pointer to NULL after it."
                    ),
                )
            }
            Kind::BadFree => {
                let plain = match &self.near {
                    Some(n) if n.side == Side::Inside && n.distance > 0 => format!(
                        "This address is {} inside a block, not its start.{made}",
                        count_of(n.distance, "byte")
                    ),
                    _ => "This address did not come from malloc.".to_string(),
                };
                (
                    "Free of a wrong address".into(),
                    format!("{plain} Only free exactly what malloc, calloc or realloc gave you."),
                )
            }
            Kind::Uninitialised => {
                let from = allocated
                    .map(|f| {
                        format!(
                            " The memory comes from {}, and nothing was put in it.",
                            spot(f)
                        )
                    })
                    .unwrap_or_default();
                (
                    "Value never set".into(),
                    format!(
                        "What happens here depends on a value that was never set.{from} malloc does not clear memory. calloc does."
                    ),
                )
            }
            Kind::Leak => {
                let many = self.blocks > 1 || (self.blocks == 0 && self.bytes != 1);
                let (were, them) = if many {
                    ("were", "them")
                } else {
                    ("was", "it")
                };
                let who = match (self.bytes, self.blocks) {
                    (0, b) => count_of(b.max(1), "block"),
                    (n, b) => format!("{} of {}", count_of(b.max(1), "block"), count_of(n, "byte")),
                };
                let from = at
                    .map(|f| format!(" allocated at {}", spot(f)))
                    .unwrap_or_default();
                let more = match self.leak {
                    LeakKind::Lost => format!(
                        "No pointer to {them} is left. Free {them} before the last pointer goes away."
                    ),
                    LeakKind::Indirect => format!(
                        "Only another lost block points to {them}. Free the inner blocks first, then the outer one."
                    ),
                    LeakKind::Possible => format!(
                        "Only a pointer into the middle is left. Keep the address malloc gave and free {them}."
                    ),
                    LeakKind::Reachable => format!(
                        "A pointer still exists at the end, so one free, or fclose for a file, fixes {them}."
                    ),
                };
                let title = if self.leak == LeakKind::Reachable {
                    "Not freed at the end"
                } else {
                    "Leak"
                };
                (
                    title.into(),
                    format!("{who}{from} {were} never freed. {more}"),
                )
            }
            Kind::FdLeak => {
                let name = self
                    .file
                    .as_deref()
                    .map(|f| format!(" {f}"))
                    .unwrap_or_default();
                let from = at.map(|f| format!(" at {}", spot(f))).unwrap_or_default();
                (
                    "File never closed".into(),
                    format!(
                        "The file{name} was opened{from} and never closed. Call fclose, or close, when you are done."
                    ),
                )
            }
            Kind::Other => {
                let said = sentence(&self.said);
                let more = OTHER
                    .iter()
                    .find(|(shape, _)| self.said.contains(shape))
                    .map(|(_, more)| format!(" {more}"))
                    .unwrap_or_default();
                (said.clone(), format!("{said}.{more}"))
            }
        }
    }
}

const OTHER: [(&str, &str); 8] = [
    (
        "signed integer overflow",
        "C gives no promise about what an int does when it gets too big. Use a wider or an unsigned type.",
    ),
    (
        "shift exponent",
        "Shift by less than the number of bits in the type. Write 1u or 1ull for a wider left side.",
    ),
    (
        "left shift of",
        "Shift unsigned values, such as 1u or uint32_t.",
    ),
    ("division by zero", "Test the divisor first."),
    (
        "misaligned",
        "An address for this type must be a multiple of its size. Copy the bytes with memcpy.",
    ),
    (
        "stack-overflow",
        "The stack is full. Look for a call that never ends, or a very big local array.",
    ),
    (
        "overlap",
        "memcpy needs two separate areas. Use memmove when they overlap.",
    ),
    (
        "points to uninitialised byte",
        "Bytes that were never set are handed to the system. Set the whole block first.",
    ),
];

fn sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let mut letters = text.chars();
    letters
        .next()
        .map(|c| c.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

// Valgrind.

/// Reads valgrind's XML. Works on a file that stops in the middle, which is what a stopped run leaves.
pub fn read_valgrind(xml: &str, cwd: &Path) -> Vec<Finding> {
    let place = place_of(cwd);
    let counts = counts(xml);
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<error>") {
        let Some(len) = rest[start..].find("</error>") else {
            break;
        };
        let end = start + len + "</error>".len();
        if let Ok(document) = Document::parse(&rest[start..end]) {
            let error = document.root_element();
            let mut facts = valgrind_error(error, &place, cwd);
            facts.count = text_of(error, "unique")
                .and_then(|id| counts.iter().find(|(u, _)| *u == id))
                .map_or(1, |(_, n)| *n);
            out.push(facts.finish());
        }
        rest = &rest[end..];
    }
    out
}

/// How often each error came, by its id. The last list in the file is the full one.
fn counts(xml: &str) -> Vec<(String, u64)> {
    let Some(start) = xml.rfind("<errorcounts>") else {
        return vec![];
    };
    let Some(len) = xml[start..].find("</errorcounts>") else {
        return vec![];
    };
    let Ok(document) = Document::parse(&xml[start..start + len + "</errorcounts>".len()]) else {
        return vec![];
    };
    let pairs = document
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("pair"));
    pairs
        .filter_map(|p| Some((text_of(p, "unique")?, text_of(p, "count")?.parse().ok()?)))
        .collect()
}

fn text_of(node: Node, name: &str) -> Option<String> {
    node.children()
        .find(|n| n.has_tag_name(name))
        .and_then(|n| n.text())
        .map(String::from)
}

macro_rules! pattern {
    ($name:ident, $text:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($text).expect("a fixed pattern"));
    };
}

pattern!(
    BLOCK,
    r"Address 0x([0-9a-fA-F]+) is ([\d,]+) bytes (after|before|inside) a block of size ([\d,]+) (alloc'd|free'd)"
);
pattern!(ADDRESS, r"Address 0x([0-9a-fA-F]+)");
pattern!(OF_SIZE, r"of size ([\d,]+)");

fn whole(digits: &str) -> u64 {
    digits.replace(',', "").parse().unwrap_or(0)
}

fn valgrind_error(error: Node, place: &Place, cwd: &Path) -> Facts {
    let kind = text_of(error, "kind").unwrap_or_default();
    let what = error.children().find(|n| n.has_tag_name("xwhat"));
    let said = text_of(error, "what")
        .or_else(|| what.and_then(|w| text_of(w, "text")))
        .unwrap_or_default();
    let mut facts = Facts {
        said: said.clone(),
        file: text_of(error, "path"),
        ..Facts::default()
    };
    facts.bytes = OF_SIZE.captures(&said).map_or(0, |c| whole(&c[1]));
    if let Some(what) = what {
        facts.bytes = text_of(what, "leakedbytes").map_or(facts.bytes, |n| whole(&n));
        facts.blocks = text_of(what, "leakedblocks").map_or(0, |n| whole(&n));
    }
    // The order is: what, its stack, then pairs of a remark and the stack it talks about.
    let mut remark: Option<String> = None;
    for child in error.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "auxwhat" | "xauxwhat" => {
                let text = child
                    .text()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(String::from)
                    .or_else(|| text_of(child, "text"))
                    .unwrap_or_default();
                facts.remark(&text);
                remark = Some(text);
            }
            "stack" => {
                let frames = child
                    .children()
                    .filter(|n| n.has_tag_name("frame"))
                    .map(|f| valgrind_frame(f, place, cwd))
                    .collect();
                match remark.take() {
                    None if facts.stack.is_empty() => facts.stack = frames,
                    Some(text)
                        if text.ends_with("free'd") || text.contains("was previously freed") =>
                    {
                        facts.freed = frames
                    }
                    Some(text)
                        if text.ends_with("alloc'd")
                            || text.contains("alloc'd at")
                            || text.contains("was created by") =>
                    {
                        facts.allocated = frames
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let freed = facts.freed_block();
    let near_edge = facts.near.as_ref().is_some_and(|n| n.side != Side::Inside);
    facts.write = kind == "InvalidWrite";
    facts.kind = Some(match kind.as_str() {
        "InvalidRead" | "InvalidWrite" if freed => Kind::UseAfterFree,
        "InvalidRead" | "InvalidWrite" if near_edge => Kind::Overflow,
        "InvalidRead" => Kind::InvalidRead,
        "InvalidWrite" => Kind::InvalidWrite,
        "InvalidFree" if freed => Kind::DoubleFree,
        "InvalidFree" | "MismatchedFree" => Kind::BadFree,
        "UninitCondition" | "UninitValue" => Kind::Uninitialised,
        "SyscallParam" if said.contains("uninitialised") && facts.near.is_none() => {
            Kind::Uninitialised
        }
        "FdNotClosed" => Kind::FdLeak,
        k if k.starts_with("Leak_") => Kind::Leak,
        _ => Kind::Other,
    });
    facts.leak = match kind.as_str() {
        "Leak_IndirectlyLost" => LeakKind::Indirect,
        "Leak_PossiblyLost" => LeakKind::Possible,
        "Leak_StillReachable" => LeakKind::Reachable,
        _ => LeakKind::Lost,
    };
    facts
}

impl Facts {
    fn remark(&mut self, text: &str) {
        if let Some(c) = BLOCK.captures(text) {
            self.address = u64::from_str_radix(&c[1], 16).ok();
            let side = match &c[3] {
                "after" => Side::After,
                "before" => Side::Before,
                _ => Side::Inside,
            };
            self.near = Some(Near {
                distance: whole(&c[2]),
                side,
                size: whole(&c[4]),
            });
        } else if let Some(c) = ADDRESS.captures(text) {
            self.address = u64::from_str_radix(&c[1], 16).ok();
        }
    }

    fn freed_block(&self) -> bool {
        !self.freed.is_empty()
    }
}

fn valgrind_frame(frame: Node, place: &Place, cwd: &Path) -> Frame {
    let file = text_of(frame, "file").unwrap_or_default();
    let path = match text_of(frame, "dir") {
        _ if file.is_empty() => PathBuf::new(),
        Some(dir) => place.back(&format!("{dir}/{file}")),
        None => place.back(&file),
    };
    let line = text_of(frame, "line")
        .and_then(|l| l.parse().ok())
        .unwrap_or(0);
    // Memory tools name a library function as fopen@@GLIBC_2.2.5.
    let function = text_of(frame, "fn").unwrap_or_else(|| "?".into());
    frame_of(function.split("@@").next().unwrap_or("?"), path, line, cwd)
}

fn frame_of(function: &str, path: PathBuf, line: u32, cwd: &Path) -> Frame {
    let path = tidy(&path);
    Frame {
        function: function.to_string(),
        yours: yours(&path, cwd),
        path,
        line,
    }
}

// AddressSanitizer, LeakSanitizer, UndefinedBehaviorSanitizer and MemorySanitizer. They all print plain text.

pattern!(
    HEADER,
    r"^==\d+==\s*(?:ERROR|WARNING): (AddressSanitizer|MemorySanitizer|LeakSanitizer): (.*)$"
);
pattern!(AT, r"(?:address|on|malloc\(\)-ed:) 0x([0-9a-fA-F]+)");
pattern!(ACCESS, r"^(READ|WRITE) of size (\d+)");
pattern!(
    SIGNAL,
    r"The signal is caused by a (READ|WRITE) memory access"
);
pattern!(FRAME, r"^\s+#\d+ 0x[0-9a-fA-F]+\s+(?:in (\S+) ?)?(.*)$");
pattern!(MODULE, r"^\((.+)\+(0x[0-9a-fA-F]+)\)");
pattern!(FILE_LINE, r"^((?:[A-Za-z]:[\\/])?[^:]+):(\d+)(?::\d+)?$");
pattern!(
    REGION,
    r"is located (\d+) bytes (after|before|inside of|to the right of|to the left of) (\d+)-byte region"
);
pattern!(
    GLOBAL,
    r"is located (\d+) bytes (after|before|inside of|to the right of|to the left of) global variable '([^']+)' defined in '[^']*?:(\d+)[^']*'.* of size (\d+)"
);
pattern!(
    VARIABLE,
    r"^\s+\[\d+, \d+\) '([^']+)' \(line (\d+)\) <== Memory access at offset \d+ (\w+)"
);
pattern!(
    LEAK,
    r"^(Direct|Indirect) leak of (\d+) byte\(s\) in (\d+) object\(s\)"
);
pattern!(
    RUNTIME,
    r"^((?:[A-Za-z]:[\\/])?[^:\s][^:]*):(\d+):(\d+): runtime error: (.*)$"
);

/// Finds names and lines for addresses in a program, when the sanitizer could not.
type Namer<'a> = &'a dyn Fn(&str, &[String]) -> Vec<(String, String, u32)>;

/// Reads what the sanitizers printed. Frames with no names stay without, because nothing is run.
pub fn read_sanitizers(text: &str, cwd: &Path) -> Vec<Finding> {
    Text::read(text, cwd, &|_, _| vec![])
}

/// Which list the next frames belong to.
#[derive(Clone, Copy, PartialEq)]
enum Into {
    Stack,
    Allocated,
    Freed,
    Nothing,
}

struct Text<'a> {
    cwd: &'a Path,
    place: Place,
    out: Vec<(Facts, [Vec<Raw>; 3])>,
    into: Into,
}

/// A frame as printed. `module` is set when only the place in the program is known.
struct Raw {
    function: String,
    path: String,
    line: u32,
    module: Option<(String, String)>,
}

impl Text<'_> {
    fn read(text: &str, cwd: &Path, name: Namer) -> Vec<Finding> {
        let mut read = Text {
            cwd,
            place: place_of(cwd),
            out: vec![],
            into: Into::Nothing,
        };
        text.lines().for_each(|line| read.line(line));
        read.finish(name)
    }

    fn start(&mut self, facts: Facts) {
        self.out.push((facts, [vec![], vec![], vec![]]));
        self.into = Into::Stack;
    }

    fn line(&mut self, line: &str) {
        if let Some(c) = HEADER.captures(line) {
            if &c[1] != "LeakSanitizer" {
                self.start(header(&c[2]));
            }
        } else if let Some(c) = LEAK.captures(line) {
            let leak = if &c[1] == "Direct" {
                LeakKind::Lost
            } else {
                LeakKind::Indirect
            };
            self.start(Facts {
                kind: Some(Kind::Leak),
                bytes: whole(&c[2]),
                blocks: whole(&c[3]),
                leak,
                ..Facts::default()
            });
        } else if let Some(c) = RUNTIME.captures(line) {
            let facts = undefined(&c[4]);
            self.start(facts);
            // The message names its own place, even when no stack follows.
            let raw = Raw {
                function: String::new(),
                path: c[1].into(),
                line: c[2].parse().unwrap_or(0),
                module: None,
            };
            self.add(raw);
        } else if let Some(c) = FRAME.captures(line) {
            let function = c.get(1).map_or("", |m| m.as_str()).trim();
            let place = c[2].trim();
            let mut raw = Raw {
                function: function.into(),
                path: String::new(),
                line: 0,
                module: None,
            };
            if let Some(m) = MODULE.captures(place) {
                raw.module = Some((m[1].into(), m[2].into()));
            } else if let Some(m) = FILE_LINE.captures(place) {
                (raw.path, raw.line) = (m[1].into(), m[2].parse().unwrap_or(0));
            }
            self.add(raw);
        } else if line.contains("freed by thread") {
            self.into = Into::Freed;
        } else if line.contains("allocated by thread")
            || line.contains("value was created by")
            || line.contains("value was stored to")
        {
            self.into = Into::Allocated;
        } else if line.contains("is located in stack of") || line.starts_with("SUMMARY:") {
            self.into = Into::Nothing;
        } else if let Some((facts, _)) = self.out.last_mut() {
            facts.detail(line);
        }
    }

    fn add(&mut self, raw: Raw) {
        let list = match self.into {
            Into::Stack => 0,
            Into::Allocated => 1,
            Into::Freed => 2,
            Into::Nothing => return,
        };
        if let Some((_, lists)) = self.out.last_mut() {
            lists[list].push(raw);
        }
    }

    fn finish(mut self, name: Namer) -> Vec<Finding> {
        self.name_frames(name);
        let mut found: Vec<Finding> = Vec::new();
        for (mut facts, [stack, allocated, freed]) in self.out {
            let frames = |raw: Vec<Raw>| -> Vec<Frame> {
                raw.into_iter()
                    .map(|r| {
                        let path = if r.path.is_empty() {
                            PathBuf::new()
                        } else {
                            self.cwd.join(self.place.back(&r.path))
                        };
                        frame_of(
                            if r.function.is_empty() {
                                "?"
                            } else {
                                &r.function
                            },
                            path,
                            r.line,
                            self.cwd,
                        )
                    })
                    .collect()
            };
            (facts.stack, facts.allocated, facts.freed) =
                (frames(stack), frames(allocated), frames(freed));
            // The undefined-behavior line comes first and has no function. The next frame is the same place with one.
            if let [first, second, ..] = facts.stack.as_slice()
                && first.function == "?"
                && (first.line, first.path.file_name()) == (second.line, second.path.file_name())
            {
                facts.stack.remove(0);
            }
            let next = facts.finish();
            // Both sanitizers report the same bad access, one after the other.
            let same = |f: &Finding| {
                let place = |a: &Option<Frame>| a.as_ref().map(|a| (a.path.clone(), a.line));
                let reach =
                    |k: Kind| matches!(k, Kind::InvalidRead | Kind::InvalidWrite | Kind::Overflow);
                next.at.is_some()
                    && place(&f.at) == place(&next.at)
                    && (f.kind == next.kind && f.title == next.title
                        || reach(f.kind) && reach(next.kind))
            };
            match found.iter_mut().find(|f| same(f)) {
                // The later one, from AddressSanitizer, knows the block.
                Some(old) if next.allocated_at.is_some() || next.bytes > 0 && old.bytes == 0 => {
                    *old = next
                }
                Some(old) if old.kind == next.kind => old.count += 1,
                Some(_) => {}
                None => found.push(next),
            }
        }
        found
    }

    /// clang leaves bare addresses when llvm-symbolizer is not installed, which is how Ubuntu ships it.
    fn name_frames(&mut self, name: Namer) {
        let all = || {
            self.out
                .iter()
                .flat_map(|(_, lists)| lists)
                .flatten()
                .filter(|r| r.path.is_empty())
        };
        let mut modules: Vec<(String, Vec<String>)> = Vec::new();
        for (module, offset) in all().filter_map(|r| r.module.as_ref()) {
            // Only programs outside the system folders can be the person's.
            if module.starts_with("/usr/") || module.starts_with("/lib") {
                continue;
            }
            match modules.iter_mut().find(|(m, _)| m == module) {
                Some((_, offsets)) => offsets.push(offset.clone()),
                None => modules.push((module.clone(), vec![offset.clone()])),
            }
        }
        for (module, offsets) in modules {
            let names = name(&module, &offsets);
            let frames = self.out.iter_mut().flat_map(|(_, lists)| lists).flatten();
            let frames = frames.filter(|r| {
                r.path.is_empty() && r.module.as_ref().is_some_and(|(m, _)| *m == module)
            });
            for (raw, (function, path, line)) in frames.zip(names) {
                if !function.starts_with('?') {
                    raw.function = function;
                }
                if line > 0 {
                    (raw.path, raw.line) = (path, line);
                }
            }
        }
    }
}

/// Asks addr2line, which comes with every Linux compiler. One answer for each offset, or none at all.
fn addr2line(
    place: &Place,
    cwd: &Path,
    module: &str,
    offsets: &[String],
) -> Vec<(String, String, u32)> {
    let mut args = vec!["-f".to_string(), "-e".to_string(), module.to_string()];
    args.extend(offsets.iter().take(500).cloned());
    let mut lines = Vec::new();
    let never = AtomicBool::new(false);
    let done = proc::run(
        place.command("addr2line", &args, cwd, &[]),
        "",
        false,
        &never,
        &mut |stream, line| {
            if stream == Stream::Out {
                lines.push(line.to_string());
            }
        },
    );
    if done.is_err() {
        return vec![];
    }
    let pairs = lines.as_chunks::<2>().0.iter();
    pairs
        .map(|[function, at]| {
            // "main.c:7 (discriminator 3)"
            let at = at.split(" (").next().unwrap_or_default();
            let (path, line) = at.rsplit_once(':').unwrap_or((at, "0"));
            (
                function.clone(),
                path.to_string(),
                line.parse().unwrap_or(0),
            )
        })
        .collect()
}

fn header(text: &str) -> Facts {
    let mut facts = Facts {
        said: text.split(" on ").next().unwrap_or(text).to_string(),
        ..Facts::default()
    };
    facts.address = AT
        .captures(text)
        .and_then(|c| u64::from_str_radix(&c[1], 16).ok());
    let is = |name: &str| text.starts_with(name);
    facts.kind = Some(if is("heap-use-after-free") || is("stack-use-after") {
        Kind::UseAfterFree
    } else if text.contains("buffer-overflow")
        || is("stack-buffer-underflow")
        || is("dynamic-stack-buffer-overflow")
        || is("index-out-of-bounds")
    {
        Kind::Overflow
    } else if is("attempting double-free") {
        Kind::DoubleFree
    } else if is("attempting free") || is("alloc-dealloc-mismatch") {
        Kind::BadFree
    } else if is("SEGV") || is("BUS") || is("access-violation") || is("unknown-crash") {
        Kind::InvalidRead
    } else if is("use-of-uninitialized-value") {
        Kind::Uninitialised
    } else {
        Kind::Other
    });
    facts
}

fn undefined(text: &str) -> Facts {
    let mut facts = Facts {
        said: text.to_string(),
        ..Facts::default()
    };
    facts.write = text.starts_with("store to");
    facts.kind = Some(
        if text.contains("null pointer") && !text.contains("offset") {
            facts.address = Some(0);
            if facts.write {
                Kind::InvalidWrite
            } else {
                Kind::InvalidRead
            }
        } else if text.contains("out of bounds for type")
            || text.contains("with insufficient space for an object")
        {
            Kind::Overflow
        } else {
            Kind::Other
        },
    );
    facts
}

impl Facts {
    /// The lines between the header and the next stack.
    fn detail(&mut self, line: &str) {
        let side = |word: &str| match word {
            "after" | "to the right of" => Side::After,
            "before" | "to the left of" => Side::Before,
            _ => Side::Inside,
        };
        if let Some(c) = ACCESS.captures(line) {
            self.write = &c[1] == "WRITE";
            self.bytes = whole(&c[2]);
        } else if let Some(c) = SIGNAL.captures(line) {
            self.write = &c[1] == "WRITE";
            self.kind = Some(if self.write {
                Kind::InvalidWrite
            } else {
                Kind::InvalidRead
            });
        } else if let Some(c) = GLOBAL.captures(line) {
            self.near = Some(Near {
                distance: whole(&c[1]),
                side: side(&c[2]),
                size: whole(&c[5]),
            });
            self.variable = Some((c[3].to_string(), c[4].parse().unwrap_or(0)));
        } else if let Some(c) = REGION.captures(line) {
            self.near = Some(Near {
                distance: whole(&c[1]),
                side: side(&c[2]),
                size: whole(&c[3]),
            });
        } else if let Some(c) = VARIABLE.captures(line) {
            self.variable = Some((c[1].to_string(), c[2].parse().unwrap_or(0)));
            let side = if c[3].starts_with("under") {
                Side::Before
            } else {
                Side::After
            };
            self.near.get_or_insert(Near {
                distance: 0,
                side,
                size: 0,
            });
        }
    }
}

// Apple's leaks.

pattern!(LEAK_STACK, r"^STACK OF (\d+) INSTANCES? OF '(.*)':$");
pattern!(
    LEAK_FRAME,
    r"^\d+\s+\S+\s+0x[0-9a-f]+ (.+?) \+ \d+\s*(?:(\S.*):(\d+))?\s*$"
);
pattern!(
    LEAK_SIZE,
    r"^\s+(\d+) \((\d+) bytes\) (?:ROOT )?(?:LEAK|CYCLE)"
);
pattern!(LEAK_LINE, r"^Leak: 0x[0-9a-f]+\s+size=(\d+)");

/// Reads the report of `leaks --atExit`.
pub fn read_leaks(text: &str, cwd: &Path) -> Vec<Finding> {
    let mut out: Vec<Facts> = Vec::new();
    for line in text.lines() {
        if let Some(c) = LEAK_STACK.captures(line) {
            out.push(Facts {
                kind: Some(Kind::Leak),
                count: whole(&c[1]),
                ..Facts::default()
            });
        } else if let Some(c) = LEAK_LINE.captures(line) {
            out.push(Facts {
                kind: Some(Kind::Leak),
                bytes: whole(&c[1]),
                blocks: 1,
                ..Facts::default()
            });
        } else if let Some(facts) = out.last_mut() {
            if let Some(c) = LEAK_SIZE.captures(line) {
                facts.blocks += whole(&c[1]);
                facts.bytes += whole(&c[2]);
            } else if let Some(c) = LEAK_FRAME.captures(line) {
                // Only the file name is printed, so it is looked for in the person's folder.
                let path = c.get(2).map(|f| cwd.join(f.as_str())).unwrap_or_default();
                let line = c.get(3).and_then(|l| l.as_str().parse().ok()).unwrap_or(0);
                // The list runs from the outermost call to the innermost.
                facts.stack.insert(0, frame_of(&c[1], path, line, cwd));
            }
        }
    }
    out.into_iter().map(Facts::finish).collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{COMPILERS, PARTS, PLAIN, SECOND, linked, make_again, moved, sanitizer_flags, script};
    use crate::build::BuildRequest;

    /// The script writes a compiler of its own to "$KERNEL_D/bin". With an empty name that is the system's folder, so
    /// each name has to be asked for with `:?` in the first line, before anything is made or copied.
    #[test]
    fn the_second_build_stops_at_an_empty_name() {
        let first = SECOND.lines().next().unwrap();
        assert!(first.starts_with(':') && first.ends_with("|| exit 1"), "{first}");
        let names = names_in(SECOND);
        assert!(names.contains(&"KERNEL_D".to_string()) && names.len() >= 3, "{names:?}");
        for name in names.iter().filter(|n| *n != "KERNEL_PATH") {
            assert!(first.contains(&format!("${{{name}:?}}")), "{name} is used, and the first line does not ask for it");
        }
    }

    fn step(command: &str, cwd: &str, env: &[(&str, &str)]) -> BuildRequest {
        BuildRequest { command: command.into(), cwd: cwd.into(), env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
    }

    /// None of these folders is on the disk, so only the names count.
    const ROOT: &str = "/work/app";

    #[test]
    fn the_script_has_the_lines_of_plain_make_and_the_compilers_that_are_named_here() {
        assert_eq!(SECOND.matches(PLAIN).count(), 1);
        assert!(SECOND.contains(&format!("for c in {}; do", COMPILERS.join(" "))));
        assert_eq!(script(Path::new(ROOT), &[], "/tmp/x/src").unwrap(), SECOND.replace("FLAGS", &sanitizer_flags().join(" ")).replace("LINKED", &linked("-newer")).replace("PARTS", PARTS));
    }

    /// What a line of the scripts prints, with this folder as the one of the second build.
    #[cfg(unix)]
    fn listed(folder: &Path, line: &str) -> Vec<String> {
        let out = std::process::Command::new("sh").args(["-c", line]).env("KERNEL_D", folder).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        super::read_left(&String::from_utf8_lossy(&out.stdout), &folder.join("src"))
    }

    /// A library that no step of the second build makes was in its program with no checks, and nobody said so. The clock of the copy
    /// can be behind the one of the project, as in WSL after a sleep, so the time that a file came with does not count.
    #[cfg(unix)]
    #[test]
    fn what_the_second_build_does_not_make_again_is_found() {
        use std::time::{Duration, SystemTime};
        let folder = std::env::temp_dir().join(format!("{} left", crate::wsl::fresh()));
        let src = folder.join("src");
        std::fs::create_dir_all(src.join("my lib")).unwrap();
        std::fs::create_dir_all(src.join("node_modules/x")).unwrap();
        for name in ["main.o", "my lib/libx.a", "my lib/libx.so.1", "my lib/gen.h", "my lib/gen", "node_modules/x/x.a"] {
            std::fs::write(src.join(name), "x").unwrap();
        }
        // A 3D model, and an object file with the same ending.
        std::fs::write(src.join("my lib/teapot.obj"), "# a teapot\nv 0.0 1.5 2.0\nf 1 2 3\n").unwrap();
        std::fs::write(src.join("my lib/old.obj"), b"\x7fELF\x02\x01\x01\0\0\0").unwrap();
        let later = SystemTime::now() + Duration::from_secs(3600);
        std::fs::File::options().write(true).open(src.join("my lib/libx.a")).unwrap().set_modified(later).unwrap();
        let sh = |line: &str| listed(&folder, line);
        let all = script(Path::new(ROOT), &[], "/tmp/x/src").unwrap();
        let mark = all.lines().find(|l| l.starts_with(": > ")).unwrap();
        assert!(sh(mark).is_empty());
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(src.join("main.o"), "made again").unwrap();
        assert_eq!(sh(&super::list_left()), ["my lib/libx.a", "my lib/libx.so.1", "my lib/old.obj"]);
        std::fs::write(src.join("my lib/libx.a"), "made again").unwrap();
        std::fs::remove_file(src.join("my lib/libx.so.1")).unwrap();
        std::fs::remove_file(src.join("my lib/old.obj")).unwrap();
        assert!(sh(&super::list_left()).is_empty(), "a header, a tool and a 3D model are no part of the program");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Runs the whole script of the second build on the project `app` in this folder, into `copy`. `make` is these lines, and `cc` a
    /// script that writes the file behind `-o`. Gives whether it went well, and the reason that it left.
    #[cfg(unix)]
    fn second(folder: &Path, make: &str) -> (bool, String) {
        let (tools, copy, app) = (folder.join("tools"), folder.join("copy"), folder.join("app"));
        let _ = std::fs::remove_dir_all(&copy);
        let cc = r#"mkdir -p "$TOOLS" && printf '%s\n' '#!/bin/sh' 'while [ $# -gt 0 ]; do [ "$1" = -o ] && echo checked > "$2"; shift; done' 'exit 0' > "$TOOLS/cc" && chmod +x "$TOOLS/cc" || exit 1"#;
        let line = format!("{cc}\nPATH=$TOOLS:$PATH\nmake() {{\n{make}\n}}\n{}", script(&app, &[], "/tmp/x/src").unwrap());
        let names = [("KERNEL_D", copy.as_path()), ("KERNEL_ROOT", app.as_path()), ("KERNEL_NAME", Path::new("prog")), ("TOOLS", tools.as_path())];
        let out = std::process::Command::new("sh").args(["-c", &line]).envs(names).current_dir(&app).output().unwrap();
        (out.status.success(), std::fs::read_to_string(copy.join("why")).unwrap_or_default())
    }

    /// `build` is a link to a folder on another disk. The second build wrote the program with checks over the person's own there, and
    /// `rm -rf build/*` deleted what was there.
    #[cfg(unix)]
    #[test]
    fn the_second_build_changes_nothing_behind_a_link_out_of_the_project() {
        use std::os::unix::fs::symlink;
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("{} links", crate::wsl::fresh()));
        let (app, fast) = (folder.join("app"), folder.join("fast"));
        for d in [&app, &fast.join("build"), &fast.join("shared")] {
            std::fs::create_dir_all(d).unwrap();
        }
        let own = [fast.join("build/x.o"), fast.join("build/notes.txt"), fast.join("shared/y.o"), fast.join("one.o")];
        for file in &own {
            std::fs::write(file, "mine").unwrap();
        }
        symlink(fast.join("build"), app.join("build")).unwrap();
        symlink("../fast/shared", app.join("shared")).unwrap();
        symlink(fast.join("one.o"), app.join("one.o")).unwrap();
        // It leads to nothing yet, and a build that writes to it would make the file there.
        symlink(fast.join("new.o"), app.join("new.o")).unwrap();
        let make = "[ -f shared/y.o ] && [ -f build/notes.txt ] || return 1\nrm -rf build/*\nfor o in build/x.o shared/y.o one.o new.o prog; do cc -c x.c -o $o || return 1; done";
        assert_eq!(second(&folder, make), (true, String::new()));
        for file in &own {
            assert_eq!(std::fs::read_to_string(file).unwrap(), "mine", "{file:?}");
        }
        assert!(!fast.join("new.o").exists());
        for file in ["build/x.o", "shared/y.o", "one.o", "new.o", "prog"] {
            assert_eq!(std::fs::read_to_string(folder.join("copy/src").join(file)).unwrap(), "checked\n", "{file}");
        }
        // One that cannot be copied whole: it leads round in a circle to the copy itself.
        symlink(&folder, app.join("all")).unwrap();
        let (ok, why) = second(&folder, "echo x > prog");
        assert!(!ok && why.starts_with("all is a link to ") && why.contains(folder.to_str().unwrap()), "{why}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// `OUT=/opt/me/build` on the line of make, or in the Makefile itself: no link is needed to write over the person's own files.
    #[cfg(unix)]
    #[test]
    fn the_second_build_changes_nothing_in_a_folder_that_the_build_names_outside_the_project() {
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("{} out", crate::wsl::fresh()));
        let (app, out) = (folder.join("app"), folder.join("out"));
        for d in [&app.join("sub"), &out] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(out.join("x.o"), "mine").unwrap();
        let at = out.to_str().unwrap();
        for line in ["cc -c x.c -o 'OUT/x.o'", "cc -c x.c '-oOUT/x.o'", "cd 'OUT' && cc -c x.c", "rm -rf 'OUT'", "rm -f 'OUT/x.o'", "cd 'OUT' && rm -f x.o", "cp prog 'OUT/x.o'", "mv prog 'OUT/x.o'", "cp prog 'OUT'", "cp prog 'OUT/x.o' -f", "cp -t 'OUT' prog", "cp -l 'OUT/x.o' sub/y.o",
            "cp '-tOUT' prog", "cp '-ftOUT' prog", "cp '--target-directory=OUT' prog", "install '-tOUT' prog", "cc -c x.c '--output=OUT/x.o'", "cc -c x.c --output 'OUT/x.o'", "cc -c x.c -MF 'OUT/x.o'",
            "cc -c x.c '-MFOUT/x.o'", "cc x.c '-Wl,-Map=OUT/x.o'", "cc x.c '-Wl,--cref,-Map,OUT/x.o,--gc-sections'", "cc x.c -Xlinker '-Map=OUT/x.o'"] {
            // The build goes on after it, as with `make -k` or `|| true`.
            let (_, why) = second(&folder, &format!("echo x > prog\n({}) || true\necho x > prog", line.replace("OUT", at)));
            assert!(why.starts_with("this build works in ") && why.contains(folder.to_str().unwrap()), "{line}: {why}");
            assert_eq!(std::fs::read_to_string(out.join("x.o")).unwrap(), "mine", "{line}");
        }
        // What stays in the copy is done, also by its whole path, and a probe of the compiler writes nowhere.
        let make = "cc -c x.c -o /dev/null && cc -c x.c -o \"$PWD/sub/x.o\" && (cd sub && cc -c x.c) && cp sub/x.o \"$PWD/prog\" && rm -f sub/x.o";
        assert_eq!(second(&folder, make), (true, String::new()));
        assert_eq!(std::fs::read_to_string(folder.join("copy/src/prog")).unwrap(), "checked\n");
        // A folder outside that is only read, and a new name for one.
        let make = format!("cc -c x.c -o prog -MF /dev/null '-I{at}' '-ffile-prefix-map={at}=/x' \"-Wl,-Map=$PWD/prog.map\"");
        assert_eq!(second(&folder, &make), (true, String::new()));
        // What is only read there is copied, as a header of a different project. With a link in it, the copy would have a way out.
        let make = format!("echo x > prog && cp '{at}/x.o' sub/y.o && cp -r '{at}' sub/all");
        assert_eq!(second(&folder, &make), (true, String::new()));
        for file in ["sub/y.o", "sub/all/x.o"] {
            assert_eq!(std::fs::read_to_string(folder.join("copy/src").join(file)).unwrap(), "mine", "{file}");
        }
        std::os::unix::fs::symlink(&out, out.join("round")).unwrap();
        let (_, why) = second(&folder, &make);
        assert!(why.starts_with("this build works in "), "{why}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// `bin` leads to a folder below `build`, which is a link to another disk. Which of the two was met first hung on the disk, and then
    /// `bin` got a copy of its own, with the old program in it.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_place_in_the_project_follows_what_the_second_build_makes() {
        use std::os::unix::fs::symlink;
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("{} follows", crate::wsl::fresh()));
        let (app, fast) = (folder.join("app"), folder.join("fast"));
        std::fs::create_dir_all(app.join("lib")).unwrap();
        std::fs::create_dir_all(fast.join("build/bin")).unwrap();
        std::fs::write(fast.join("build/bin/app"), "mine").unwrap();
        symlink("../fast/build", app.join("build")).unwrap();
        // With this many, some come before `build` in any order.
        let names: Vec<String> = ('a'..='t').map(String::from).collect();
        for name in &names {
            symlink("build/bin", app.join(name)).unwrap();
        }
        symlink("../build/bin", app.join("lib/bin")).unwrap();
        symlink("a", app.join("same")).unwrap();
        assert_eq!(second(&folder, "cc -c x.c -o build/bin/app && cc -c x.c -o prog"), (true, String::new()));
        for name in names.iter().map(String::as_str).chain(["lib/bin", "same", "build/bin"]) {
            assert_eq!(std::fs::read_to_string(folder.join("copy/src").join(name).join("app")).unwrap(), "checked\n", "{name}");
        }
        assert_eq!(std::fs::read_to_string(fast.join("build/bin/app")).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A Makefile that writes to a temporary file and moves it into place got no second check: /tmp is outside the copy.
    #[cfg(unix)]
    #[test]
    fn a_temporary_file_does_not_stop_the_second_build() {
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("{} tmp", crate::wsl::fresh()));
        std::fs::create_dir_all(folder.join("app")).unwrap();
        let make = "t=$(mktemp \"${TMPDIR:-/tmp}/gen.XXXXXX\") && echo made > \"$t\" && mv \"$t\" prog && cc -c x.c -o \"$t\" && rm -f \"$t\"";
        assert_eq!(second(&folder, make), (true, String::new()));
        assert_eq!(std::fs::read_to_string(folder.join("copy/src/prog")).unwrap(), "made\n");
        // With a folder of its own outside, as `mktemp /tmp/gen.XXXXXX`, it is stopped. The guide says so.
        let make = format!("t=$(mktemp '{}/gen.XXXXXX') && echo made > \"$t\" && mv \"$t\" prog", folder.display());
        let (ok, why) = second(&folder, &make);
        assert!(!ok && why.starts_with("this build works in "), "{why}");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A Makefile that copies a ready made library into the project gave it a new time, and it counted as made with the checks.
    #[cfg(unix)]
    #[test]
    fn a_library_that_the_second_build_copies_in_from_outside_is_named() {
        let folder = std::env::temp_dir().canonicalize().unwrap().join(format!("{} brought", crate::wsl::fresh()));
        let (app, away) = (folder.join("app"), folder.join("my lib"));
        std::fs::create_dir_all(app.join("lib")).unwrap();
        std::fs::create_dir_all(away.join("deep")).unwrap();
        for file in ["libx.a", "x.h", "deep/y.o"] {
            std::fs::write(away.join(file), "x").unwrap();
        }
        let at = away.to_str().unwrap();
        let named = |make: &str| {
            assert_eq!(second(&folder, make), (true, String::new()), "{make}");
            super::read_left(&std::fs::read_to_string(folder.join("copy/ahead")).unwrap(), &folder.join("copy/src"))
        };
        assert_eq!(named(&format!("echo x > prog && cp '{at}/libx.a' lib/")), [format!("{at}/libx.a")]);
        assert_eq!(named(&format!("echo x > prog && cp -r '{at}' lib/")), [format!("{at}/deep/y.o"), format!("{at}/libx.a")]);
        // A header is no compiled code, and what was made in the copy has the checks.
        assert!(named(&format!("cc -c x.c -o x.o && cp '{at}/x.h' lib/ && cp \"$PWD/x.o\" prog")).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The program runs in the real project, where `build` is a link to another disk. Its library there has no checks in it, and is not
    /// the one that the second build made.
    #[cfg(unix)]
    #[test]
    fn a_library_that_the_checked_program_takes_through_a_link_is_found() {
        let folder = std::env::temp_dir().join(format!("{} through", crate::wsl::fresh()));
        let (app, fast) = (folder.join("app"), folder.join("fast"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&fast).unwrap();
        std::fs::write(fast.join("libx.so"), "x").unwrap();
        std::os::unix::fs::symlink(&fast, app.join("build")).unwrap();
        for path in ["./build/libx.so".to_string(), app.join("build/libx.so").to_str().unwrap().to_string()] {
            let line = format!("ldd() {{ echo \"libx.so => $ANSWER (0x00007f01)\"; }}\n{}", super::LOADED.replace("command -v ldd", "true"));
            let names = [("KERNEL_D", folder.as_path()), ("KERNEL_ROOT", app.as_path()), ("KERNEL_NAME", Path::new("prog")), ("ANSWER", Path::new(&path))];
            let out = std::process::Command::new("sh").args(["-c", &line]).envs(names).current_dir(&app).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            assert_eq!(super::read_left(&String::from_utf8_lossy(&out.stdout), &folder.join("src")), ["build/libx.so"], "{path}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// A link to a library somewhere else is no file, so it was never listed. Neither was a library in a folder behind a link. A link to
    /// what was made again is not named, and what is outside the project keeps its time.
    #[cfg(unix)]
    #[test]
    fn a_library_behind_a_link_out_of_the_project_is_found() {
        use std::os::unix::fs::symlink;
        use std::time::{Duration, SystemTime};
        let folder = std::env::temp_dir().join(format!("{} linked", crate::wsl::fresh()));
        let (src, away) = (folder.join("src"), folder.join("away"));
        std::fs::create_dir_all(src.join("lib")).unwrap();
        std::fs::create_dir_all(&away).unwrap();
        for file in [away.join("libx.a"), away.join("old.o"), away.join("new.o"), away.join("notes.txt"), src.join("lib/liby.so.1")] {
            std::fs::write(file, "x").unwrap();
        }
        symlink(away.join("libx.a"), src.join("libx.a")).unwrap();
        symlink(away.join("gone.a"), src.join("gone.a")).unwrap();
        symlink("liby.so.1", src.join("lib/liby.so")).unwrap();
        symlink(&away, src.join("mylib")).unwrap();
        // Its clock is ahead, and nothing may touch it.
        let time = || std::fs::metadata(away.join("libx.a")).unwrap().modified().unwrap();
        std::fs::File::options().write(true).open(away.join("libx.a")).unwrap().set_modified(SystemTime::now() + Duration::from_secs(3600)).unwrap();
        let ahead = time();
        let all = script(Path::new(ROOT), &[], "/tmp/x/src").unwrap();
        assert!(listed(&folder, all.lines().find(|l| l.starts_with(": > ")).unwrap()).is_empty());
        std::thread::sleep(Duration::from_millis(50));
        std::fs::write(src.join("lib/liby.so.1"), "made again").unwrap();
        std::fs::write(away.join("new.o"), "made again").unwrap();
        assert_eq!(listed(&folder, &super::list_left()), ["libx.a", "mylib/libx.a", "mylib/old.o"]);
        assert_eq!(time(), ahead);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The second program runs in the real project, so `./lib` in it is the folder there, and its library has no checks. The answers of
    /// ldd, and of otool on a Mac, are written here.
    #[cfg(unix)]
    #[test]
    fn a_library_that_the_checked_program_takes_from_the_project_is_found() {
        let folder = std::env::temp_dir().join(format!("{} loaded", crate::wsl::fresh()));
        let (copy, root) = (folder.join("copy"), folder.join("my app"));
        for file in ["lib/libx.so", "lib/liby.so", "lib/libz.so", "node_modules/n/n.so"] {
            for project in [&copy.join("src"), &root] {
                std::fs::create_dir_all(project.join(file).parent().unwrap()).unwrap();
                std::fs::write(project.join(file), "x").unwrap();
            }
        }
        let loads = |tool: &str, answer: &str| {
            let answer = answer.replace("COPY", copy.to_str().unwrap()).replace("ROOT", root.to_str().unwrap());
            let here = |name: &str| if name == tool { "true" } else { "false" };
            let asks = super::LOADED.replace("command -v ldd", here("ldd")).replace("command -v otool", here("otool"));
            let line = format!("{tool}() {{ printf '%s\\n' \"$ANSWER\"; }}\n{asks}");
            let names = [("KERNEL_D", copy.as_path()), ("KERNEL_ROOT", root.as_path()), ("KERNEL_NAME", Path::new("prog")), ("ANSWER", Path::new(&answer))];
            let out = std::process::Command::new("sh").args(["-c", &line]).envs(names).current_dir(&root).output().unwrap();
            assert!(out.status.success(), "{out:?}");
            super::read_left(&String::from_utf8_lossy(&out.stdout), &copy.join("src"))
        };
        let ldd = "\tlinux-vdso.so.1 (0x00007ffc)\n\tlibx.so => ./lib/libx.so (0x00007f01)\n\tlib/liby.so (0x00007f02)\n\tlibz.so => COPY/src/lib/libz.so (0x00007f03)\n\tn.so => ROOT/node_modules/n/n.so (0x00007f04)\n\tlibgone.so => not found\n\tlibc.so.6 => /lib/libc.so.6 (0x00007f05)";
        assert_eq!(loads("ldd", ldd), ["lib/libx.so", "lib/liby.so"]);
        assert_eq!(loads("ldd", "\tlibx.so => ROOT/lib/libx.so (0x00007f01)"), ["lib/libx.so"]);
        assert!(loads("ldd", "\tnot a dynamic executable").is_empty());
        let otool = "          cmd LC_LOAD_DYLIB\n      cmdsize 56\n         name lib/libx.so (offset 24)\n         name @rpath/liby.so (offset 24)\n         name @executable_path/lib/libz.so (offset 24)\n         name /usr/lib/libSystem.B.dylib (offset 24)\n          cmd LC_RPATH\n         path @executable_path/lib (offset 12)\n         path ./lib (offset 12)";
        assert_eq!(loads("otool", otool), ["lib/libx.so", "lib/liby.so"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn each_make_of_a_command_builds_all_again() {
        let again = |command: &str| make_again(Path::new(ROOT), &step(command, ROOT, &[]));
        for (command, want) in [
            ("make", "make -B"),
            (" make debug ", "make -B debug"),
            ("make -C sub DEBUG=1 -j$(nproc)", "make -B -C sub DEBUG=1 -j$(nproc)"),
            ("CC=clang V=1 make all", "CC=clang V=1 make -B all"),
            ("make clean && gmake all", "make -B clean && gmake -B all"),
            ("make CFLAGS=\"-O2 -g\"", "make -B CFLAGS=\"-O2 -g\""),
            ("make INC=/work/app/inc -I/usr/include", "make -B INC=/work/app/inc -I/usr/include"),
            ("make -C/work/app/sub", "make -B -C/work/app/sub"),
            ("make -C sub -C ../other OUT=../out", "make -B -C sub -C ../other OUT=../out"),
        ] {
            assert_eq!(again(command).as_deref(), Some(want), "{command}");
        }
        for (command, want) in [("make -C flash all", "make -B -C flash all"), ("make flash.elf", "make -B flash.elf"), ("make MODE=flash", "make -B MODE=flash")] {
            assert_eq!(again(command).as_deref(), Some(want), "{command}");
        }
        // The program with checks in it must not be put over the real one, or onto a board.
        for not in ["make install", "make -j4 all install", "make all && make flash", "make upload_usb", "make Deploy"] {
            assert_eq!(again(not), None, "{not}");
        }
        for not in ["", "cmake --build build", "./build.sh", "make && ./deploy.sh", "make; ./x", "make | tee log", "make > log", "make $(cat x)", "make OUT=$HOME/x", "make O=~/x", "make O=/work/app2/x", "make O=/home/me/x", "make CC=/usr/bin/gcc", "make CXX=arm-none-eabi-g++", "X='a b' make", "makefoo"] {
            assert_eq!(again(not), None, "{not}");
        }
    }

    /// The second build made `/home/me/mylib` again with the checks in it, over the person's own library. One that goes to
    /// `../protocol` failed in the copy, which has no such folder, and then the person's own code was not checked.
    #[test]
    fn a_make_that_goes_to_a_folder_outside_the_project_is_not_built_twice() {
        let again = |command: &str, cwd: &str| make_again(Path::new(ROOT), &step(command, cwd, &[])).is_some();
        for not in ["make -C/home/me/mylib", "make -sC/home/me/mylib", "make -f/home/me/x.mk", "make -C /opt/mylib", "make -C ../protocol", "make -C../protocol", "make -C \"../protocol\"", "make --directory=../protocol", "make --directory ../protocol", "make -C sub -C ../../protocol", "make -C /work/app/../protocol", "make -C $PWD/../protocol", "make && make -C ../protocol"] {
            assert!(!again(not, ROOT), "{not}");
        }
        assert!(again("make -C ../lib", "/work/app/fw") && again("make -C sub && make -C other", ROOT));
    }

    #[test]
    fn a_step_outside_the_project_or_with_a_place_to_write_there_is_not_built_twice() {
        let again = |cwd: &str, env: &[(&str, &str)]| make_again(Path::new(ROOT), &step("make", cwd, env)).is_some();
        assert!(again("/work/app/fw", &[("DEBUG", "1"), ("OUT", "/work/app/out"), ("PATH", "/home/me/bin:/usr/bin"), ("CC", "clang")]));
        assert!(!again("/work/app2", &[]) && !again("/work", &[]) && !again("/work/app/../other", &[]));
        for env in [("OUT", "/home/me/out"), ("OUT", "~/out"), ("OUT", "$(HOME)/out"), ("CC", "/usr/bin/gcc"), ("A B", "1")] {
            assert!(!again(ROOT, &[env]), "{env:?}");
        }
    }

    /// A library that a step compiled outside the project is not in the copy, so no search finds it there.
    #[test]
    fn a_step_that_compiles_outside_the_project_is_told_from_one_that_stays() {
        let outside = |command: &str, cwd: &str, env: &[(&str, &str)]| super::builds_outside(Path::new(ROOT), &step(command, cwd, env));
        for command in ["make -C /home/me/mylib", "cd /home/me/mylib && make", "cd /opt/mylib && make", "cd ../mylib && make", "cmake -C cache.cmake -B ../build && make", "cd lib && make -C ../../mylib", "make -C ~/mylib; true", "cd ~ && make", "cd $LIB && make", "cd \"/home/me/my lib\" && ninja", "cmake --build /home/me/b", "gcc-12 -c x.c -o /home/me/x.o"] {
            assert!(outside(command, ROOT, &[]), "{command}");
        }
        assert!(outside("make", "/work/mylib", &[]) && outside("make lib", ROOT, &[("OUT", "/home/me/out")]));
        for command in ["", "./headers.sh", "python /home/me/tools/gen.py > src/t.h", "cp /home/me/a.h src/a.h", "cd lib && make", "make -C lib CC=\"ccache gcc\" > /dev/null", "make -C $(pwd)/lib; true", "make -C \"$PWD\"/lib; true", "cd /work/app/lib && make", "cd build && cmake .. && make", "cc tools/gen.c -o tools/gen && tools/gen > src/tables.h"] {
            assert!(!outside(command, ROOT, &[]), "{command}");
        }
        assert!(!outside("cd lib && make", ROOT, &[("PATH", "/home/me/bin:/usr/bin"), ("OUT", "/work/app/out")]));
        // A folder that is joined to its option, one behind a variable, and an output where the tools of the system are.
        for command in ["ninja -C/home/me/mylib", "ninja -C../mylib", "make -sC/opt/mylib; true", "make --directory=/opt/mylib; true", "gcc -c lib/x.c -o $OUT/x.o", "gcc -c lib/x.c -o$OUT/x.o", "gcc -shared lib/x.c -o /opt/me/libx.so", "cmake -B/opt/b . && cmake --build /opt/b", "make O=$OUT", "make $OUT/libx.a", "cd /work/app/../mylib && make"] {
            assert!(outside(command, ROOT, &[]), "{command}");
        }
        for command in ["ninja -C/work/app/lib", "gcc $CFLAGS -I$SDK/include -I/opt/sdk/include -shared -nostdlib lib/x.c -o lib/libx.so", "/opt/arm/bin/gcc -c lib/x.c -o lib/x.o", "cmake -Bbuild . && cmake --build build -j$(nproc)", "make -C lib; exit $?"] {
            assert!(!outside(command, ROOT, &[]), "{command}");
        }
        // Each -C of one call goes on from the one before it.
        for command in ["make -C .. -C ..", "make -C .. -C .. lib; true", "make --directory=.. --directory=..", "make -C lib -C ../.. -C .."] {
            assert!(outside(command, "/work/app/fw", &[]), "{command}");
        }
        for command in ["make -C .. -C lib", "make -C lib -C ..", "make -C .. && make -C ..", "make -C ..; make -C .."] {
            assert!(!outside(command, "/work/app/fw", &[]), "{command}");
        }
        // The project's own path is that folder, also for a step that begins in another one.
        assert!(outside("cd /work/app && make -C ../mylib", "/work/app/fw", &[]));
        assert!(!outside("cd /work/app && make -C lib", "/work/app/fw", &[]) && !outside("cd /work/app/lib && make -C ../fw", "/work/app/fw", &[]));
        assert!(outside("make lib; true", ROOT, &[("OUT", "../out")]) && !outside("make lib; true", "/work/app/fw", &[("OUT", "../out")]));
        assert!(!super::builds_outside(Path::new("/work/my app"), &step("cd \"/work/my app/lib\" && make", "/work/my app", &[])));
    }

    /// A cd in brackets ends with them, and `cd -` goes back. The step was read as still being in `lib`, from where `../other` is in the
    /// project.
    #[test]
    fn a_step_whose_folder_nobody_knows_for_sure_counts_as_outside() {
        let outside = |command: &str, cwd: &str| super::builds_outside(Path::new(ROOT), &step(command, cwd, &[]));
        for command in ["(cd lib && make) && cd ../other && make", "(cd lib && make); make -C ../other", "X=`cd lib && ls`; make -C ../other", "cd lib && make && cd - && make -C ../other", "cd - && make", "(cd lib && make); cd - && make", "cd && make", "cd; make", "cd lib | cat; cd ../other && make", "cd lib & cd ../other && make", "cd lib || cd ../other && make", "true || cd lib && make -C ../other", "[ -d lib ] && cd lib; cd ../other && make", "[ -d lib ] &&\ncd lib\ncd ../other && make", "sh -c 'cd lib && make' && cd ../other && make", "bash -c \"cd 'my lib' && make\"; make -C ../other", "if [ -d lib ]; then cd lib; fi; make -C ../other", "pushd lib && popd && make -C ../other", "true && { true; cd lib; }; make -C ../other"] {
            assert!(outside(command, ROOT), "{command}");
        }
        for command in ["cd -P .. && make -C ../other", "for i in 1 2; do cd ..; done; make"] {
            assert!(outside(command, "/work/app/fw"), "{command}");
        }
        for command in ["(cd lib && make) && (cd fw && make)", "mkdir -p build && (cd build && cmake .. && make)", "cd build && cmake .. && make 2>&1 | tee log", "cd lib && make && cd - && make", "cd lib && make; cd ../fw && make", "cd lib || exit 1; make -C ../fw", "sh -c 'cd build && cmake .. && make'", "make > log 2>&1; cd lib && make -C ../fw", "make | tee log && cd build && cmake .. && make", "pushd lib && make && popd && make", "cd lib && \\\n make -C ../fw", "if [ -d build ]; then cd build && cmake .. && make; fi"] {
            assert!(!outside(command, ROOT), "{command}");
        }
    }

    /// The copy is built, and not the project: each whole path into the project leads into the copy.
    #[test]
    fn the_steps_are_done_in_the_copy_with_their_folder_and_variables() {
        let steps = [step("make lib", "/work/app/my lib", &[]), step("make -C /work/app/fw debug", ROOT, &[("OUT", "/work/app/out dir"), ("PATH", "/work/app/bin:/usr/bin")])];
        let s = script(Path::new(ROOT), &steps, "/tmp/x/src").unwrap();
        let want = "(cd \"$KERNEL_D/src\"/'my lib' || exit 1\nmake -B lib\n) || exit 1\n(cd \"$KERNEL_D/src\"/'' || exit 1\nexport OUT='/tmp/x/src/out dir'\nexport PATH=/tmp/x/src/bin:/usr/bin\nKERNEL_PATH=$PATH; PATH=$KERNEL_D/bin:$PATH; export KERNEL_PATH PATH\nmake -B -C /tmp/x/src/fw debug\n) || exit 1\n[ -f \"$KERNEL_NAME\" ] || echo \"kernel: error: this build does not make $KERNEL_NAME\"\n[ -f \"$KERNEL_NAME\" ]";
        assert!(s.ends_with(want), "{s}");
        assert!(!s.contains(PLAIN) && !s.contains(ROOT), "{s}");
        assert!(script(Path::new(ROOT), &[step("./build.sh", ROOT, &[])], "/tmp/x/src").is_err());
        let project = ["/work/app".to_string()];
        assert_eq!(moved("-I/work/app/inc /work/app2 /work/app", &project, "/c"), "-I/c/inc /work/app2 /c");
    }

    /// The names that begin with KERNEL_ and are read in a script.
    fn names_in(script: &str) -> Vec<String> {
        let mut out: Vec<String> = script
            .split('$')
            .skip(1)
            .map(|w| w.trim_start_matches('{').chars().take_while(|c| c.is_ascii_uppercase() || *c == '_').collect())
            .filter(|n: &String| n.starts_with("KERNEL_"))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

#[cfg(test)]
mod stopped_tests {
    use super::*;

    /// A program that Windows ended for a bad memory access was called clean, as its number is none of a signal.
    #[test]
    fn a_crash_is_no_clean_check_on_any_system() {
        // 0xC0000005 a bad access, 0xC0000094 a division by 0, 0xC00000FD a full stack, 0xC0000409 a broken one.
        // Then the four with another beginning: 0x80000002, 0x80000003, 0x40000015 and 0xE06D7363.
        for code in [139, 134, -1_073_741_819, -1_073_741_676, -1_073_741_571, -1_073_740_791, -2_147_483_646, -2_147_483_645, 1_073_741_845, -529_697_949] {
            let r = report(vec![], Some(code), false);
            assert!(!r.clean && r.summary.contains("crashed"), "{code}: {r:?}");
        }
        for code in [0, 1, 3, 128, 255, -1, i32::MAX, i32::MIN] {
            assert!(report(vec![], Some(code), false).clean, "{code}");
        }
    }

    /// Both parts ran and found nothing. A library without the checks in it is named with its step, and the check is not whole.
    #[test]
    fn a_library_without_the_checks_is_named_and_the_check_is_not_whole() {
        let whole = |files: &[&str], steps: &[&str]| {
            let owned = |all: &[&str]| all.iter().map(|x| x.to_string()).collect::<Vec<_>>();
            both(report(vec![], Some(0), false), report(vec![], Some(0), false), false, not_again(&owned(files), &owned(steps)))
        };
        let r = whole(&["lib/libx.a"], &["lib (./build_lib.sh)"]);
        for word in ["lib/libx.a", "lib (./build_lib.sh)", "were not looked for"] {
            assert!(r.missed.contains(word) && r.summary.contains(word), "{word}: {r:?}");
        }
        let r = whole(&["a.o", "b.o", "c.o", "d.o", "e.o"], &[]);
        assert!(r.missed.contains("a.o, b.o, c.o and 2 more") && !r.missed.contains("step"), "{r:?}");
        // The checked program took these from the project itself.
        assert!(not_own(&[]).is_empty());
        let r = both(report(vec![], Some(0), false), report(vec![], Some(0), false), false, not_own(&["lib/libx.so".into()]));
        assert!(r.missed.contains("lib/libx.so") && r.missed.contains("from the project itself") && r.summary.ends_with(&r.missed), "{r:?}");
        // A step that left no compiled code changes nothing.
        let r = whole(&[], &["headers (./headers.sh)"]);
        assert!(r.clean && r.missed.is_empty() && r.summary == "No memory problems found.", "{r:?}");
    }

    /// A first part that found nothing, and then Stop: that is not a clean check.
    #[test]
    fn a_check_stopped_between_its_parts_says_what_it_did_not_look_for() {
        let r = stopped(report(vec![], Some(0), false));
        assert!(!r.missed.is_empty() && r.summary.contains("stopped"), "{r:?}");
    }
}
