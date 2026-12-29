//! Reads a Makefile without running anything, and finds the mistakes people make in their first ones.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub name: String,
    /// What plain `make` builds.
    pub default: bool,
    pub phony: bool,
    /// The first lines of the recipe, with the variables still in them. Empty when there is no recipe.
    pub recipe_preview: String,
    /// From 1.
    pub line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mistake {
    SpacesNotTab,
    NoClean,
    NoMathLibrary,
    LibraryBeforeFiles,
    HeaderNotListed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub mistake: Mistake,
    /// From 1. 0 when it is about the whole file.
    pub line: u32,
    pub message: String,
    pub try_this: String,
}

/// The file make would read in this folder, in make's own order.
pub fn makefile(root: &Path) -> Option<PathBuf> {
    ["GNUmakefile", "makefile", "Makefile"]
        .iter()
        .map(|n| root.join(n))
        .find(|p| p.is_file())
}

/// The targets a person can ask for. Pattern rules like `%.o` and names make keeps for itself are left out.
pub fn targets(root: &Path) -> Vec<Target> {
    let Some(read) = Makefile::open(root) else {
        return Vec::new();
    };
    let first = read.variables.get(".DEFAULT_GOAL").cloned().or_else(|| {
        read.rules
            .iter()
            .flat_map(|r| &r.targets)
            .find(|t| !t.starts_with('.') && !t.contains('%'))
            .cloned()
    });
    let mut out: Vec<Target> = Vec::new();
    for rule in &read.rules {
        for name in &rule.targets {
            if name.contains(['%', '$']) || special(name) {
                continue;
            }
            let preview = rule
                .recipe
                .iter()
                .take(3)
                .map(|(_, l)| l.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(known) = out.iter_mut().find(|t| t.name == *name) {
                // `main.o: list.h` adds a need, and the recipe may stand in the other rule.
                if known.recipe_preview.is_empty() && !preview.is_empty() {
                    (known.recipe_preview, known.line) = (preview, rule.line);
                }
                continue;
            }
            out.push(Target {
                default: first.as_ref() == Some(name),
                phony: read.phony.contains(name),
                name: name.clone(),
                recipe_preview: preview,
                line: rule.line,
            });
        }
    }
    out
}

/// Beginner mistakes, in the order of the file. Empty when there is no Makefile or nothing to say.
pub fn checks(root: &Path) -> Vec<Check> {
    let Some(read) = Makefile::open(root) else {
        return Vec::new();
    };
    let mut out: Vec<Check> = Vec::new();
    for &line in &read.spaces {
        out.push(Check {
            mistake: Mistake::SpacesNotTab,
            line,
            message: "This command starts with spaces. make only accepts a tab.".into(),
            try_this: "Replace the spaces at the start of the line with one tab.".into(),
        });
    }
    let sources = sources(root);
    read.check_headers(&sources, &mut out);
    read.check_math(&sources, &mut out);
    if !read.rules.is_empty()
        && !read
            .rules
            .iter()
            .any(|r| r.targets.iter().any(|t| t == "clean"))
    {
        out.push(Check {
            mistake: Mistake::NoClean,
            line: 0,
            message: "There is no clean target.".into(),
            try_this: "Add one that removes the program and the .o files, so a fresh build is one command away.".into(),
        });
    }
    out.sort_by_key(|c| if c.line == 0 { u32::MAX } else { c.line });
    out
}

fn special(name: &str) -> bool {
    name.starts_with('.') && name.len() > 1 && name[1..].bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
        // Old suffix rules: .c.o
        || name.starts_with('.') && !name.contains('/') && name.matches('.').count() == 2
}

struct Rule {
    targets: Vec<String>,
    needs: Vec<String>,
    recipe: Vec<(u32, String)>,
    line: u32,
}

#[derive(Default)]
struct Makefile {
    rules: Vec<Rule>,
    phony: HashSet<String>,
    variables: HashMap<String, String>,
    /// Lines that look like a recipe but start with spaces.
    spaces: Vec<u32>,
    /// The compiler writes the header list itself.
    tracks_headers: bool,
    has_include: bool,
    root: PathBuf,
}

/// A C file in the folder and what matters about it here.
struct Source {
    name: String,
    headers: BTreeSet<String>,
    /// The first math function it calls, when it includes math.h.
    math: Option<String>,
}

impl Makefile {
    fn open(root: &Path) -> Option<Makefile> {
        let bytes = std::fs::read(makefile(root)?).ok()?;
        Some(Makefile::read(&String::from_utf8_lossy(&bytes), root))
    }

    fn read(text: &str, root: &Path) -> Makefile {
        let mut read = Makefile {
            root: root.to_path_buf(),
            ..Makefile::default()
        };
        read.tracks_headers = ["-MMD", "-MD", "-MM", "-M "]
            .iter()
            .any(|f| text.contains(f));
        let lines: Vec<&str> = text.lines().collect();
        let mut in_rule = false;
        let mut in_define = false;
        let mut i = 0;
        while i < lines.len() {
            let number = u32::try_from(i + 1).unwrap_or(u32::MAX);
            let first = lines[i];
            // A backslash at the end carries on to the next line.
            let mut whole = first.to_string();
            while whole.ends_with('\\') && i + 1 < lines.len() {
                i += 1;
                whole.pop();
                whole.push(' ');
                whole.push_str(lines[i].trim_start());
            }
            i += 1;
            let words = whole.trim();
            if in_define {
                in_define = words != "endef";
                continue;
            }
            if let Some(command) = whole.strip_prefix('\t') {
                if in_rule
                    && !command.trim().is_empty()
                    && !command.trim_start().starts_with('#')
                    && let Some(rule) = read.rules.last_mut()
                {
                    rule.recipe.push((number, command.trim().to_string()));
                }
                continue;
            }
            let words = strip_comment(words);
            if words.is_empty() {
                continue;
            }
            let keyword = words.split_whitespace().next().unwrap_or_default();
            match keyword {
                "define" => {
                    in_define = true;
                    continue;
                }
                // Both sides of a condition are read. Which one holds is only known when make runs.
                "ifeq" | "ifneq" | "ifdef" | "ifndef" | "else" | "endif" | "unexport" | "vpath"
                | "undefine" => continue,
                "include" | "-include" | "sinclude" => {
                    read.has_include = true;
                    continue;
                }
                _ => {}
            }
            let words = words
                .strip_prefix("export ")
                .or_else(|| words.strip_prefix("override "))
                .unwrap_or(words)
                .trim();
            if let Some((name, how, value)) = assignment(words) {
                read.assign(name, how, value);
                continue;
            }
            let spaced = first.starts_with(' ');
            if spaced && in_rule && !looks_like_rule(words) {
                read.spaces.push(number);
                // It was meant as the recipe, so the target still shows what it would do.
                if let Some(rule) = read.rules.last_mut() {
                    rule.recipe.push((number, words.to_string()));
                }
                continue;
            }
            in_rule = read.rule(words, number);
        }
        read
    }

    fn assign(&mut self, name: &str, how: char, value: &str) {
        let name = self.expand(name, 0);
        match how {
            '?' if self.variables.contains_key(&name) => {}
            '+' => {
                let old = self.variables.entry(name).or_default();
                old.push(' ');
                old.push_str(value);
            }
            // `X := $(X) more` would never end if it were kept as written.
            ':' => {
                let value = self.expand(value, 0);
                self.variables.insert(name, value);
            }
            _ => {
                self.variables.insert(name, value.to_string());
            }
        }
    }

    fn rule(&mut self, words: &str, line: u32) -> bool {
        let words = self.expand(words, 0);
        let Some(colon) = rule_colon(&words) else {
            return false;
        };
        let (left, right) = (&words[..colon], words[colon + 1..].trim_start_matches(':'));
        let (needs, inline) = right
            .split_once(';')
            .map_or((right, None), |(n, r)| (n, Some(r.trim())));
        // `main.o util.o: %.o: %.c` names the needs after the second colon.
        let pattern = rule_colon(needs).map(|c| {
            (
                needs[..c].trim().to_string(),
                needs[c + 1..].trim().to_string(),
            )
        });
        let names: Vec<String> = left.split_whitespace().map(String::from).collect();
        if names.iter().any(|n| n == ".PHONY") {
            self.phony
                .extend(needs.split_whitespace().map(String::from));
            return true;
        }
        if names.is_empty() {
            return false;
        }
        let recipe: Vec<(u32, String)> = inline
            .filter(|r| !r.is_empty())
            .map(|r| (line, r.to_string()))
            .into_iter()
            .collect();
        if let Some((target, need)) = pattern {
            for name in names {
                let needs = need
                    .split_whitespace()
                    .map(|n| swap(&name, &target, n).unwrap_or_else(|| n.to_string()))
                    .collect();
                self.rules.push(Rule {
                    targets: vec![name],
                    needs,
                    recipe: recipe.clone(),
                    line,
                });
            }
        } else {
            let needs = needs
                .split_whitespace()
                .filter(|n| *n != "|")
                .map(String::from)
                .collect();
            self.rules.push(Rule {
                targets: names,
                needs,
                recipe,
                line,
            });
        }
        true
    }

    /// Puts variables in, and the few functions first Makefiles use. Anything else stays as written.
    fn expand(&self, text: &str, depth: u8) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            out.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            let Some(open) = rest.chars().next() else {
                out.push('$');
                break;
            };
            let close = match open {
                '(' => ')',
                '{' => '}',
                '$' => {
                    out.push('$');
                    rest = &rest[1..];
                    continue;
                }
                // $@ $< $^ and friends.
                _ => {
                    out.push('$');
                    continue;
                }
            };
            let Some(end) = matching(rest, open, close) else {
                out.push('$');
                continue;
            };
            let inside = &rest[1..end];
            let found = if depth > 16 {
                None
            } else {
                self.value(inside, depth + 1)
            };
            match found {
                Some(value) => out.push_str(&value),
                None => {
                    out.push('$');
                    out.push_str(&rest[..=end]);
                }
            }
            rest = &rest[end + 1..];
        }
        out + rest
    }

    fn value(&self, inside: &str, depth: u8) -> Option<String> {
        if let Some((function, args)) = inside.split_once(' ') {
            let args = args.trim();
            return match function {
                "wildcard" => Some(self.wildcard(&self.expand(args, depth))),
                "patsubst" => {
                    let mut parts = args.splitn(3, ',');
                    let (from, to, words) = (parts.next()?, parts.next()?, parts.next()?);
                    Some(replace_all(
                        &self.expand(words, depth),
                        from.trim(),
                        to.trim(),
                    ))
                }
                "addprefix" => {
                    let (prefix, words) = args.split_once(',')?;
                    Some(
                        self.expand(words, depth)
                            .split_whitespace()
                            .map(|w| format!("{prefix}{w}"))
                            .collect::<Vec<_>>()
                            .join(" "),
                    )
                }
                "notdir" => {
                    let words = self.expand(args, depth);
                    Some(
                        words
                            .split_whitespace()
                            .map(|w| w.rsplit('/').next().unwrap_or(w))
                            .collect::<Vec<_>>()
                            .join(" "),
                    )
                }
                _ => None,
            };
        }
        if let Some((name, swap)) = inside.split_once(':') {
            let (from, to) = swap.split_once('=')?;
            let words = self.expand(self.variables.get(name)?, depth);
            return if from.contains('%') {
                Some(replace_all(&words, from, to))
            } else {
                Some(replace_all(&words, &format!("%{from}"), &format!("%{to}")))
            };
        }
        Some(self.expand(self.variables.get(inside)?, depth))
    }

    /// `*.c` and `src/*.c`. Looks at file names and nothing else.
    fn wildcard(&self, patterns: &str) -> String {
        let mut names = BTreeSet::new();
        for pattern in patterns.split_whitespace() {
            let (folder, name) = pattern
                .rsplit_once('/')
                .map_or(("", pattern), |(f, n)| (f, n));
            let Some((before, after)) = name.split_once('*') else {
                if self.root.join(pattern).exists() {
                    names.insert(pattern.to_string());
                }
                continue;
            };
            for entry in std::fs::read_dir(self.root.join(folder))
                .into_iter()
                .flatten()
                .flatten()
                .take(5000)
            {
                let file = entry.file_name().to_string_lossy().into_owned();
                if file.len() >= before.len() + after.len()
                    && file.starts_with(before)
                    && file.ends_with(after)
                    && !file.starts_with('.')
                {
                    names.insert(if folder.is_empty() {
                        file
                    } else {
                        format!("{folder}/{file}")
                    });
                }
            }
        }
        names.into_iter().collect::<Vec<_>>().join(" ")
    }

    fn check_headers(&self, sources: &[Source], out: &mut Vec<Check>) {
        // With -MMD the compiler keeps the list, and an included file may hold it.
        if self.tracks_headers || self.has_include {
            return;
        }
        let mut told = HashSet::new();
        for rule in &self.rules {
            for target in rule.targets.iter().filter(|t| !special(t)) {
                // Everything this target needs, from every rule that names it.
                let same = self.rules.iter().filter(|r| r.targets.contains(target));
                let needs: BTreeSet<&str> =
                    same.flat_map(|r| &r.needs).map(String::as_str).collect();
                let pattern = target.contains('%') && rule.needs.iter().any(|n| n == "%.c");
                let files: Vec<&Source> = if pattern {
                    // This one rule stands for every .c file, unless a .o has a line of its own with its headers.
                    let own = |s: &Source| {
                        let object = s.name.replace(".c", ".o");
                        self.rules.iter().any(|r| {
                            r.targets.contains(&object)
                                && s.headers.iter().all(|h| r.needs.contains(h))
                        })
                    };
                    sources.iter().filter(|s| !own(s)).collect()
                } else {
                    sources
                        .iter()
                        .filter(|s| needs.contains(s.name.as_str()))
                        .collect()
                };
                let missing: BTreeSet<&str> = files
                    .iter()
                    .flat_map(|s| &s.headers)
                    .map(String::as_str)
                    .filter(|h| !needs.contains(h))
                    .collect();
                if missing.is_empty() || !told.insert(target.clone()) {
                    continue;
                }
                let names = missing.into_iter().collect::<Vec<_>>().join(", ");
                out.push(Check {
                    mistake: Mistake::HeaderNotListed,
                    line: rule.line,
                    message: format!(
                        "{target} does not list {names}, so a change there does not rebuild it."
                    ),
                    try_this: format!("Add {names} after the colon."),
                });
            }
        }
    }

    fn check_math(&self, sources: &[Source], out: &mut Vec<Check>) {
        let Some((file, function)) = sources
            .iter()
            .find_map(|s| s.math.as_ref().map(|m| (&s.name, m)))
        else {
            return;
        };
        let mut linked = self
            .variables
            .values()
            .any(|v| v.split_whitespace().any(|w| w == "-lm"));
        for (line, command) in self.rules.iter().flat_map(|r| &r.recipe) {
            let command = self.expand(command, 0);
            let words: Vec<&str> = command.split_whitespace().collect();
            let Some(at) = words.iter().position(|w| *w == "-lm") else {
                continue;
            };
            linked = true;
            // $^ and $< are the files, too.
            let file = |w: &&str| {
                [".c", ".o", "$^", "$<"].iter().any(|e| w.ends_with(e)) || w.contains("OBJ")
            };
            let is_output = |i: usize| i > 0 && words[i - 1] == "-o";
            if words
                .iter()
                .enumerate()
                .skip(at)
                .any(|(i, w)| file(w) && !is_output(i))
            {
                out.push(Check {
                    mistake: Mistake::LibraryBeforeFiles,
                    line: *line,
                    message: "-lm stands before the files that need it. Linux linkers read from left to right and may skip it.".into(),
                    try_this: "Move -lm to the end of the command.".into(),
                });
            }
        }
        if !linked && !self.rules.is_empty() {
            out.push(Check {
                mistake: Mistake::NoMathLibrary,
                line: 0,
                message: format!("{file} calls {function}, but -lm is nowhere in the Makefile."),
                try_this:
                    "Add -lm at the end of the link command. Linux needs it for math functions."
                        .into(),
            });
        }
    }
}

fn strip_comment(line: &str) -> &str {
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match c {
            '#' if !escaped => return line[..i].trim_end(),
            '\\' => escaped = !escaped,
            _ => escaped = false,
        }
    }
    line
}

/// `NAME = value`, `NAME := value`, `NAME ?= value`, `NAME += value`.
fn assignment(line: &str) -> Option<(&str, char, &str)> {
    let at = line.find('=')?;
    let (left, value) = (&line[..at], line[at + 1..].trim());
    let how = left.chars().next_back()?;
    let name = match how {
        ':' => left.trim_end_matches(':'),
        '?' | '+' | '!' => &left[..left.len() - 1],
        _ => left,
    }
    .trim();
    // `test: CFLAGS = -g` is a rule with a variable of its own. Spaces or a colon give it away.
    let one_word = !name.is_empty() && !name.contains([' ', '\t', ':']);
    one_word.then_some((name, how, value))
}

/// The colon that ends the targets, not the one in `C:\x` or `$(X:.c=.o)`.
fn rule_colon(words: &str) -> Option<usize> {
    let bytes = words.as_bytes();
    let mut depth = 0u32;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth = depth.saturating_sub(1),
            b':' if depth == 0 => {
                let drive = i == 1 && matches!(bytes.get(2), Some(b'/' | b'\\'));
                if !drive {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `  clean:` with spaces before it is still a rule. `  echo a: b` is not.
fn looks_like_rule(words: &str) -> bool {
    rule_colon(words).is_some_and(|c| {
        let names = words[..c].trim_end();
        !names.is_empty() && !names.contains([' ', '"', '\'']) && !words[c + 1..].starts_with("//")
    })
}

fn matching(text: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text.char_indices() {
        if c == open {
            depth += 1;
        } else if c == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// `main.o` with `%.o` to `%.c` is `main.c`.
fn swap(word: &str, from: &str, to: &str) -> Option<String> {
    let (before, after) = from.split_once('%')?;
    let stem = word.strip_prefix(before)?.strip_suffix(after)?;
    Some(to.replacen('%', stem, 1))
}

fn replace_all(words: &str, from: &str, to: &str) -> String {
    words
        .split_whitespace()
        .map(|w| swap(w, from, to).unwrap_or_else(|| w.to_string()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The C files in the folder itself, at most 500.
fn sources(root: &Path) -> Vec<Source> {
    let entries = std::fs::read_dir(root).into_iter().flatten().flatten();
    let mut out: Vec<Source> = entries
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".c") || entry.metadata().ok()?.len() > 2_000_000 {
                return None;
            }
            let text = String::from_utf8_lossy(&std::fs::read(entry.path()).ok()?).into_owned();
            let included = |open: char, close: char| {
                let names = text.lines().filter_map(move |l| {
                    let rest = l
                        .trim_start()
                        .strip_prefix('#')?
                        .trim_start()
                        .strip_prefix("include")?
                        .trim_start();
                    rest.strip_prefix(open)?
                        .split_once(close)
                        .map(|(name, _)| name.to_string())
                });
                names.collect::<Vec<_>>()
            };
            let headers = included('"', '"')
                .into_iter()
                .filter(|h| root.join(h).is_file())
                .collect();
            let math = included('<', '>')
                .iter()
                .any(|h| h == "math.h")
                .then(|| math_call(&text))
                .flatten();
            Some(Source {
                name,
                headers,
                math,
            })
        })
        .take(500)
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The first function from the math library that is called. `fabs` is left out, because compilers build it in.
fn math_call(text: &str) -> Option<String> {
    const NEED_LIBRARY: [&str; 20] = [
        "sqrt", "pow", "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "exp", "log", "log2",
        "log10", "floor", "ceil", "round", "fmod", "cbrt", "hypot", "sinh",
    ];
    let code = text
        .lines()
        .map(|l| l.split("//").next().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n");
    NEED_LIBRARY
        .iter()
        .find(|name| {
            code.match_indices(*name).any(|(i, _)| {
                let before = code[..i].chars().next_back();
                let after = code[i + name.len()..].trim_start().starts_with('(');
                after && !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.')
            })
        })
        .map(|n| n.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);
    impl Folder {
        fn new(files: &[(&str, &str)]) -> Folder {
            let root = std::env::temp_dir().join(format!("{}-make", crate::wsl::fresh()));
            std::fs::create_dir_all(&root).unwrap();
            files
                .iter()
                .for_each(|(name, text)| std::fs::write(root.join(name), text).unwrap());
            Folder(root)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const COURSE: &str = "\
# a first Makefile
CC = clang
CFLAGS = -Wall -Wpedantic -Werror -Wextra
SOURCES = main.c list.c
OBJECTS = $(SOURCES:%.c=%.o)

.PHONY: all clean

all: lists

lists: $(OBJECTS)
\t$(CC) $^ -lm -o $@

%.o: %.c list.h
\t$(CC) $(CFLAGS) -c $<

clean:
\trm -f lists *.o

format:
\tclang-format -i *.[ch]
";

    #[test]
    fn the_targets_of_a_course_makefile() {
        let folder = Folder::new(&[
            ("Makefile", COURSE),
            ("main.c", "#include \"list.h\"\n"),
            ("list.c", ""),
            ("list.h", ""),
        ]);
        let found = targets(&folder.0);
        let names: Vec<&str> = found.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["all", "lists", "clean", "format"]);
        assert!(found[0].default && found[0].phony);
        assert_eq!(
            (
                found[1].recipe_preview.as_str(),
                found[1].line,
                found[1].phony
            ),
            ("$(CC) $^ -lm -o $@", 11, false)
        );
        assert_eq!(checks(&folder.0), vec![]);
    }

    #[test]
    fn a_folder_without_one_says_nothing() {
        let folder = Folder::new(&[]);
        assert!(
            targets(&folder.0).is_empty()
                && checks(&folder.0).is_empty()
                && makefile(&folder.0).is_none()
        );
    }

    #[test]
    fn beginner_mistakes_are_found_where_they_are() {
        let folder = Folder::new(&[
            (
                "Makefile",
                "prog: main.o\n    clang main.o -o prog\nmain.o: main.c\n\tclang -c main.c\n",
            ),
            (
                "main.c",
                "#include <math.h>\n#include \"shape.h\"\nint main(void) { return (int)sqrt(shape()); }\n",
            ),
            ("shape.h", "double shape(void);\n"),
        ]);
        let found: Vec<(Mistake, u32)> = checks(&folder.0)
            .iter()
            .map(|c| (c.mistake, c.line))
            .collect();
        assert_eq!(
            found,
            [
                (Mistake::SpacesNotTab, 2),
                (Mistake::HeaderNotListed, 3),
                (Mistake::NoMathLibrary, 0),
                (Mistake::NoClean, 0)
            ]
        );
        assert_eq!(targets(&folder.0)[0].recipe_preview, "clang main.o -o prog");
    }

    #[test]
    fn the_library_goes_last() {
        let folder = Folder::new(&[
            (
                "Makefile",
                "prog: main.c\n\tclang -lm main.c -o prog\nclean:\n\trm -f prog\n",
            ),
            (
                "main.c",
                "#include <math.h>\nint main(void) { return (int)pow(2, 3); }\n",
            ),
        ]);
        assert_eq!(
            checks(&folder.0)
                .iter()
                .map(|c| c.mistake)
                .collect::<Vec<_>>(),
            [Mistake::LibraryBeforeFiles]
        );
    }

    #[test]
    fn one_pattern_rule_and_headers_listed_apart() {
        let files = [("a.c", "#include \"a.h\"\n"), ("a.h", "")];
        let base = "OBJ := $(patsubst %.c,%.o,$(wildcard *.c))\np: $(OBJ)\n\tcc $^ -o $@\n%.o: %.c\n\tcc -c $<\nclean:\n\trm p\n";
        let folder = Folder::new(&[&files[..], &[("Makefile", base)]].concat());
        assert_eq!(
            checks(&folder.0)
                .iter()
                .map(|c| (c.mistake, c.line))
                .collect::<Vec<_>>(),
            [(Mistake::HeaderNotListed, 4)]
        );
        let listed = format!("{base}a.o: a.h\n");
        let folder = Folder::new(&[&files[..], &[("Makefile", &listed)]].concat());
        assert_eq!(checks(&folder.0), vec![]);
        let tracked = base.replace("-c $<", "-MMD -c $<");
        let folder = Folder::new(&[&files[..], &[("Makefile", &tracked)]].concat());
        assert_eq!(checks(&folder.0), vec![]);
    }

    #[test]
    fn odd_text_never_panics() {
        for text in [
            "$",
            "$(",
            ":",
            "a:",
            "=",
            "\\",
            "a: b: c: d",
            "$(X",
            "X = $(X)\na: $(X)",
            "define x\nfoo",
            "é: ü\n\tß$",
            "a:b;c",
            " x",
            "\t",
            "$(call f,a): b",
            "a b: %.o: %.c\n\tx",
        ] {
            let folder = Folder::new(&[("Makefile", text)]);
            let _ = (targets(&folder.0), checks(&folder.0));
        }
    }
}
