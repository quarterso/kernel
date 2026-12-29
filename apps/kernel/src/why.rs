//! Why a line is here. It goes back through every edit an agent made to a file, newest first, and follows each line
//! of the file as it is now to the edit that wrote it, and from there to the request. What a shell command wrote is no
//! edit in the conversation, so for the other lines it looks for their text in the commands, and then at what the
//! checkpoints around each turn saw change.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use similar::{Algorithm, DiffOp, capture_diff_slices};

use crate::threads::{self, Edit, Hunk, Threads, line_at, patch};
use crate::undo::{CheckpointKind, Sessions};

/// Lines further away than this from where an edit was are not taken for its own, when the text around moved.
const NEAR: usize = 400;
/// Files with more lines are left to Git's own blame.
const LONGEST: usize = 40_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    /// An edit in a conversation: the file it is in, and which of its edits.
    Edit { thread: PathBuf, edit: Edit },
    /// A command in a conversation that has the line's own text in it.
    Shell { thread: PathBuf, edit: Edit },
    /// Something in an agent's turn, seen by the checkpoint after it. The request is the last one before that.
    Command { checkpoint: String, thread: Option<(PathBuf, usize)> },
    /// Between two turns, so not the agent: the person, or another program.
    Person { checkpoint: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub who: Who,
    /// Milliseconds since 1970.
    pub time: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Why {
    /// For each line of the file, the changes that wrote it, newest first. The first one wrote it as it is; the
    /// others wrote what was in its place before. Empty when no one knows.
    pub lines: Vec<Vec<u32>>,
    pub changes: Vec<Change>,
}

/// What an edit changed, to follow lines through.
#[derive(Debug, Clone, Default)]
struct Step {
    hunks: Vec<Hunk>,
    whole: Option<String>,
}

/// One line on its way back: its text, and the line it became.
struct Line {
    key: String,
    now: Option<usize>,
}

/// Space at the ends is left out: Claude Code writes tabs as spaces in what it keeps.
fn key(l: &str) -> String {
    l.trim().to_string()
}

/// Goes back through the steps, newest first, and gives each line those that wrote it.
fn follow(now: &str, steps: &[Step]) -> Vec<Vec<u32>> {
    let mut state: Vec<Line> = now.lines().enumerate().map(|(i, l)| Line { key: key(l), now: Some(i) }).collect();
    let mut out = vec![vec![]; state.len()];
    let give = |out: &mut Vec<Vec<u32>>, now: Option<usize>, n: usize| {
        if let Some(v) = now.and_then(|i| out.get_mut(i)).filter(|v| v.last() != Some(&(n as u32))) {
            v.push(n as u32);
        }
    };
    for (n, s) in steps.iter().enumerate() {
        if let Some(text) = &s.whole {
            // The file began here, so nothing older has a part in it.
            let was: Vec<String> = text.lines().map(key).collect();
            let keys: Vec<String> = state.iter().map(|l| l.key.clone()).collect();
            for op in capture_diff_slices(Algorithm::Myers, &was, &keys) {
                if let DiffOp::Equal { new_index, len, .. } = op {
                    for l in &state[new_index..new_index + len] {
                        give(&mut out, l.now, n);
                    }
                }
            }
            break;
        }
        for h in s.hunks.iter().rev() {
            back(&mut state, h, |now| give(&mut out, now, n));
        }
    }
    out
}

/// Takes one part of an edit back: the lines it wrote are given to it, and what it replaced comes in their place.
fn back(state: &mut Vec<Line>, h: &Hunk, mut give: impl FnMut(Option<usize>)) {
    let after: Vec<(bool, String)> = h.lines.iter().filter(|(c, _)| *c != '-').map(|(c, l)| (*c == '+', key(l))).collect();
    let at = h.new_start.saturating_sub(1);
    let fits = |state: &[Line], p: usize| state.len() >= p + after.len() && after.iter().enumerate().all(|(i, (_, k))| state[p + i].key == *k);
    let place = if after.is_empty() { None } else { (0..=state.len().saturating_sub(after.len())).filter(|p| fits(state, *p)).min_by_key(|p| p.abs_diff(at)) };
    if let Some(p) = place {
        let mut old: Vec<Line> = vec![];
        let mut taken = state.splice(p..p + after.len(), []).collect::<Vec<_>>().into_iter();
        // Lines that came in the place of others carry on as those, so an older edit of the same line is found too.
        let (mut gone, mut came): (Vec<String>, Vec<Option<usize>>) = (vec![], vec![]);
        let flush = |gone: &mut Vec<String>, came: &mut Vec<Option<usize>>, old: &mut Vec<Line>| {
            let mut came = came.drain(..);
            old.extend(gone.drain(..).map(|key| Line { key, now: came.next().flatten() }));
        };
        for (c, l) in &h.lines {
            match c {
                '-' => gone.push(key(l)),
                '+' => {
                    let now = taken.next().and_then(|l| l.now);
                    give(now);
                    came.push(now);
                }
                _ => {
                    flush(&mut gone, &mut came, &mut old);
                    old.extend(taken.next());
                }
            }
        }
        flush(&mut gone, &mut came, &mut old);
        state.splice(p..p, old);
        return;
    }
    // The text around it changed since. What is still there of its lines, in order and near, is its own.
    let (from, to) = (at.saturating_sub(NEAR).min(state.len()), (at + after.len() + NEAR).min(state.len()));
    let (keys, want): (Vec<String>, Vec<String>) = (state[from..to].iter().map(|l| l.key.clone()).collect(), after.iter().map(|(_, k)| k.clone()).collect());
    let mut found = vec![];
    for op in capture_diff_slices(Algorithm::Myers, &want, &keys) {
        let DiffOp::Equal { old_index, new_index, len } = op else { continue };
        // A lone bracket is everywhere, so it says nothing about where it came from.
        let telling = |k: &str| k.chars().filter(|c| c.is_alphanumeric()).count() >= 4;
        if want[old_index..old_index + len].iter().any(|k| telling(k)) {
            found.extend((0..len).filter(|i| after[old_index + i].0).map(|i| from + new_index + i));
        }
    }
    for i in found.into_iter().rev() {
        let l = state.remove(i);
        give(l.now);
    }
}

/// A file's text at each of these git refs, read with one call of git.
fn texts(root: &Path, refs: &[String], path: &str) -> Option<Vec<Option<String>>> {
    let all: Vec<String> = refs.iter().map(|r| format!("{r}:{path}")).collect();
    Some(blobs(root, &all)?.into_iter().map(|b| String::from_utf8(b?).ok()).collect())
}

/// The contents of `REF:PATH` for each of these, read with one call of git. None for one that was not there.
pub(crate) fn blobs(root: &Path, all: &[String]) -> Option<Vec<Option<Vec<u8>>>> {
    let ask: String = all.iter().map(|r| format!("{r}\n")).collect();
    let out = quarter_engine::git::reads(root).give(&["cat-file", "--batch"], ask.into_bytes()).ok()?.out;
    let (mut rest, mut v) = (&out[..], vec![]);
    for _ in all {
        let end = rest.iter().position(|b| *b == b'\n')?;
        let head = std::str::from_utf8(&rest[..end]).ok()?;
        rest = &rest[end + 1..];
        let mut part = head.rsplit(' ');
        let size = part.next().and_then(|n| n.parse::<usize>().ok()).filter(|_| part.next() == Some("blob"));
        match size {
            Some(n) => {
                v.push(Some(rest.get(..n)?.to_vec()));
                rest = rest.get(n + 1..)?;
            }
            None => v.push(None), // It was not there then.
        }
    }
    Some(v)
}

fn between(a: &str, b: &str) -> Vec<Hunk> {
    let d = similar::TextDiff::from_lines(a, b);
    d.grouped_ops(3)
        .iter()
        .filter_map(|g| {
            let first = g.first()?;
            let lines = g.iter().flat_map(|op| d.iter_changes(op)).map(|x| {
                let c = match x.tag() {
                    similar::ChangeTag::Equal => ' ',
                    similar::ChangeTag::Delete => '-',
                    similar::ChangeTag::Insert => '+',
                };
                (c, x.value().trim_end_matches(['\r', '\n']).to_string())
            });
            Some(Hunk { old_start: first.old_range().start + 1, new_start: first.new_range().start + 1, lines: lines.collect() })
        })
        .collect()
}

/// Why each line of a file is there. `now` is its text; `path` is from the project's top folder.
pub fn why(root: &Path, path: &str, now: &str, threads: &Threads, sessions: Option<&Sessions>) -> Why {
    let mut out = Why::default();
    if now.lines().count() > LONGEST {
        return out;
    }
    let file = threads::plain(&root.join(path).to_string_lossy());
    let mut edits: Vec<(&PathBuf, &Edit)> = threads.all.iter().flat_map(|(p, t)| t.edits.iter().filter(|e| e.file == file).map(move |e| (p, e))).collect();
    edits.sort_by_key(|(_, e)| std::cmp::Reverse((e.time, e.at)));
    let steps: Vec<Step> = edits.iter().map(|(p, e)| line_at(p, e.at).map(|v| patch(&v, &e.file)).map(|(hunks, whole)| Step { hunks, whole }).unwrap_or_default()).collect();
    out.lines = follow(now, &steps);
    out.changes = edits.into_iter().map(|(p, e)| Change { who: Who::Edit { thread: p.clone(), edit: e.clone() }, time: e.time }).collect();

    written_by_commands(path, now, threads, &mut out);

    // The lines that nothing in a conversation wrote: what the checkpoints saw change.
    if let Some(s) = sessions.filter(|_| out.lines.iter().any(Vec::is_empty)) {
        let mut points: Vec<(u64, String, String, CheckpointKind)> = s.sessions.iter().flat_map(|s| s.checkpoints.iter().map(|c| (crate::when_ms(&c.created).unwrap_or(0), c.name(&s.session), c.git_ref.clone(), c.kind))).collect();
        points.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let refs: Vec<String> = points.iter().map(|p| p.2.clone()).collect();
        let texts = texts(root, &refs, path).unwrap_or_default();
        let (mut steps, mut changes) = (vec![], vec![]);
        for (i, pair) in texts.windows(2).enumerate().rev() {
            let (_, name, _, kind) = &points[i + 1];
            let time = points[i + 1].0;
            let step = match (&pair[0], &pair[1]) {
                (a, b) if a == b => continue,
                (_, None) => continue,
                (None, Some(b)) => Step { hunks: vec![], whole: Some(b.clone()) },
                (Some(a), Some(b)) => Step { hunks: between(a, b), whole: None },
            };
            steps.push(step);
            let who = if *kind == CheckpointKind::Turn {
                Who::Command { checkpoint: name.clone(), thread: threads.asked_before(root, time).map(|(p, i)| (p.to_path_buf(), i)) }
            } else {
                Who::Person { checkpoint: name.clone() }
            };
            changes.push(Change { who, time });
        }
        let first = out.changes.len() as u32;
        for (line, more) in out.lines.iter_mut().zip(follow(now, &steps)) {
            if line.is_empty() {
                line.extend(more.into_iter().map(|n| n + first));
            }
        }
        out.changes.extend(changes);
    }
    out
}

/// Gives lines that no edit wrote to the newest command that names the file and has the line in it, word for word.
/// Only lines with enough in them to be told apart count, and those right beside such a line.
fn written_by_commands(path: &str, now: &str, threads: &Threads, out: &mut Why) {
    let keys: Vec<String> = now.lines().map(key).collect();
    let letters = |k: &str| k.chars().filter(|c| c.is_alphanumeric()).count();
    let telling = |k: &str| letters(k) >= 8;
    // Enough to be sure of it inside a longer line too, as in a script that replaces text.
    let sure: Vec<bool> = keys.iter().map(|k| letters(k) >= 18).collect();
    let mut open = keys.iter().zip(&out.lines).filter(|(k, l)| l.is_empty() && telling(k)).count();
    let name = path.rsplit('/').next().unwrap_or(path);
    let mut all: Vec<(&PathBuf, &Edit)> = threads.all.iter().flat_map(|(p, t)| t.commands.iter().map(move |e| (p, e))).collect();
    all.sort_by_key(|(_, e)| std::cmp::Reverse((e.time, e.at)));
    for (p, e) in all {
        if open == 0 {
            break;
        }
        let Some((_, text)) = line_at(p, e.at).and_then(|v| threads::command(&v)).filter(|(_, c)| c.contains(name)) else { continue };
        let has: std::collections::HashSet<&str> = text.lines().map(str::trim).collect();
        let n = out.changes.len() as u32;
        let mut mine: Vec<bool> = keys.iter().zip(&out.lines).zip(&sure).map(|((k, l), sure)| l.is_empty() && telling(k) && (has.contains(k.as_str()) || (*sure && memchr::memmem::find(text.as_bytes(), k.as_bytes()).is_some()))).collect();
        let found = mine.iter().filter(|m| **m).count();
        if found == 0 {
            continue;
        }
        open -= found;
        // Short lines, such as a bracket, go with the line above them if the command has them too.
        for i in 1..mine.len() {
            mine[i] |= mine[i - 1] && out.lines[i].is_empty() && !telling(&keys[i]) && has.contains(keys[i].as_str());
        }
        for (l, _) in out.lines.iter_mut().zip(&mine).filter(|(_, m)| **m) {
            l.push(n);
        }
        out.changes.push(Change { who: Who::Shell { thread: p.clone(), edit: e.clone() }, time: e.time });
    }
}

/// What led to a change, in the words of the conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Story {
    pub asked: Option<String>,
    /// What the agent said last before it made the change.
    pub said: Option<String>,
    /// What it did to this file. Empty for a command's change.
    pub hunks: Vec<Hunk>,
    /// The agent's own words for the command that did it.
    pub ran: Option<String>,
    /// Where the conversation is, and which of its turns.
    pub turn: Option<(PathBuf, usize)>,
    /// A helper's conversation: its request came from another agent.
    pub helper: bool,
}

pub fn story(threads: &Threads, c: &Change) -> Story {
    let (path, turn, said, hunks) = match &c.who {
        Who::Edit { thread, edit } => (thread.clone(), edit.turn, edit.said, line_at(thread, edit.at).map(|v| patch(&v, &edit.file).0).unwrap_or_default()),
        Who::Shell { thread, edit } => (thread.clone(), edit.turn, edit.said, vec![]),
        Who::Command { thread: Some((p, t)), .. } => (p.clone(), Some(*t), None, vec![]),
        _ => return Story::default(),
    };
    let start = turn.and_then(|t| threads.all.get(&path)?.turns.get(t)).map(|t| t.at);
    Story {
        asked: start.and_then(|at| threads::request(&line_at(&path, at)?)),
        said: said.and_then(|at| threads::words(&line_at(&path, at)?)),
        hunks,
        ran: match &c.who {
            Who::Shell { thread, edit } => line_at(thread, edit.at).and_then(|v| threads::command(&v)).map(|(what, _)| what),
            _ => None,
        },
        helper: path.components().any(|c| c.as_os_str() == "subagents"),
        turn: turn.map(|t| (path, t)),
    }
}

/// The turns of one conversation that changed a file of the project, for a list of them: how many edits each made.
pub fn edits_in(t: &threads::Thread) -> HashMap<usize, usize> {
    let mut m = HashMap::new();
    for e in &t.edits {
        if let Some(n) = e.turn {
            *m.entry(n).or_default() += 1;
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::threads::folder_name;
    use crate::threads::tests::{asked, edited, said, talk, wrote};
    use std::fs;

    fn step(new_start: usize, lines: &[&str]) -> Step {
        Step { hunks: vec![Hunk { old_start: new_start, new_start, lines: lines.iter().map(|l| (l.chars().next().unwrap(), l[1..].to_string())).collect() }], whole: None }
    }

    #[test]
    fn a_line_is_followed_back_through_what_it_was() {
        let made = Step { hunks: vec![], whole: Some("int main() {\n  int a = 1;\n  return a;\n}\n".into()) };
        let first = step(2, &["-  int a = 1;", "+  int a = 2;", "   return a;"]);
        let second = step(1, &["+#include <stdio.h>", "+", " int main() {", "-  int a = 2;", "+  int a = 3;"]);
        let now = "#include <stdio.h>\n\nint main() {\n  int a = 3;\n  return a;\n}\n";
        let got = follow(now, &[second, first, made]);
        assert_eq!(got, [vec![0], vec![0], vec![2], vec![0, 1, 2], vec![2], vec![2]]);
    }

    #[test]
    fn a_line_is_found_after_the_text_around_it_changed_by_hand() {
        let e = step(3, &[" keep one", "+the agent wrote this", "+}", " keep two"]);
        // Somebody put ten lines before it, and changed both of its neighbours.
        let now = format!("{}other\nthe agent wrote this\n}}\nsomething\n}}\n", "x\n".repeat(10));
        let got = follow(&now, &[e]);
        assert_eq!(got.iter().enumerate().filter(|(_, v)| !v.is_empty()).map(|(i, _)| i).collect::<Vec<_>>(), [11, 12], "the bracket at the end is not the agent's");
        // Nothing of a lone bracket can be known.
        assert!(follow("a\n}\n", &[step(1, &["+}", "+gone since"])]).iter().all(Vec::is_empty));
    }

    #[test]
    fn the_story_of_a_line_has_the_request_and_the_agents_words() {
        let home = std::env::temp_dir().join(format!("kernel-why-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let root = home.join("app");
        let dir = home.join(".claude/projects").join(folder_name(&root));
        fs::create_dir_all(&dir).unwrap();
        let file = root.join("a.c");
        fs::write(
            dir.join("s.jsonl"),
            talk(&[
                asked("Write a counter", "2026-12-13T10:00:00.000Z"),
                said("A small one first."),
                wrote(&file, "2026-12-13T10:00:05.000Z", "int n = 0;\nint main() {}\n"),
                asked("Start at ten, the sensor needs it", "2026-12-13T11:00:00.000Z"),
                said("The sensor gives nothing below ten."),
                edited(&file, "2026-12-13T11:00:05.000Z", 1, 1, &["-int n = 0;", "+int n = 10;", " int main() {}"]),
            ]),
        )
        .unwrap();
        let t = Threads::read(&home, &home.join("data"), &root);
        let w = why(&root, "a.c", "int n = 10;\nint main() {}\n// mine\n", &t, None);
        assert_eq!(w.lines, [vec![0, 1], vec![1], vec![]]);
        let s = story(&t, &w.changes[0]);
        assert_eq!(s.asked.as_deref(), Some("Start at ten, the sensor needs it"));
        assert_eq!(s.said.as_deref(), Some("The sensor gives nothing below ten."));
        assert_eq!((s.turn.map(|t| t.1), s.helper, s.hunks.len()), (Some(1), false, 1));
        assert_eq!(story(&t, &w.changes[1]).asked.as_deref(), Some("Write a counter"));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_line_is_found_in_the_command_that_wrote_it() {
        let home = std::env::temp_dir().join(format!("kernel-why-s-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let root = home.join("app");
        let dir = home.join(".claude/projects").join(folder_name(&root));
        fs::create_dir_all(&dir).unwrap();
        let ran = |time: &str, what: &str, line: &str| serde_json::json!({"type": "assistant", "timestamp": time, "message": {"content": [{"type": "tool_use", "name": "Bash", "input": {"description": what, "command": line}}]}});
        let lines = [
            asked("Add the filter", "2026-12-13T10:00:00.000Z"),
            said("A first-order one is enough."),
            ran("2026-12-13T10:00:05.000Z", "Write the filter", "cat > src/filter.c <<'E'\nfloat filter(float x) {\n    return last += (x - last) * 0.1f;\n}\nE"),
            ran("2026-12-13T10:00:07.000Z", "Say what it does", "python3 - <<'E'\np='src/filter.c'; s=s.replace('a','/* Smooths the sensor, one step for each sample. */')\nE"),
            ran("2026-12-13T10:00:09.000Z", "Write something else", "cat > src/other.c <<'E'\nstatic float last_value;\nE"),
        ];
        fs::write(dir.join("s.jsonl"), talk(&lines)).unwrap();
        let t = Threads::read(&home, &home.join("data"), &root);
        let w = why(&root, "src/filter.c", "static float last_value;\nfloat filter(float x) {\n    return last += (x - last) * 0.1f;\n}\n}\n", &t, None);
        assert_eq!(w.lines, [vec![], vec![0], vec![0], vec![0], vec![0]], "a command that does not name the file wrote none of it");
        let s = story(&t, &w.changes[0]);
        let w = why(&root, "src/filter.c", "/* Smooths the sensor, one step for each sample. */\n", &t, None);
        assert_eq!(story(&t, &w.changes[0]).ran.as_deref(), Some("Say what it does"));
        assert_eq!((s.asked.as_deref(), s.ran.as_deref()), (Some("Add the filter"), Some("Write the filter")));
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn what_a_command_changed_is_known_from_the_checkpoints() {
        let home = std::env::temp_dir().join(format!("kernel-why-c-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let root = home.join("app");
        let dir = home.join(".claude/projects").join(folder_name(&root));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let o = std::process::Command::new("git").current_dir(&root).args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"]).args(args).output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        };
        git(&["init", "-q"]);
        let points = [("start", "one\ntwo\n"), ("turn", "one\nTWO by sed\n"), ("between", "one\nTWO by sed\nmine\n")];
        let mut list = vec![];
        for (n, (kind, text)) in points.iter().enumerate() {
            fs::write(root.join("a.txt"), text).unwrap();
            git(&["add", "a.txt"]);
            git(&["commit", "-qm", "x"]);
            git(&["update-ref", &format!("refs/quarter/undo/s1/{n}"), "HEAD"]);
            list.push(format!(r#"{{"n":{n},"ref":"refs/quarter/undo/s1/{n}","kind":"{kind}","created":"2026-12-13T1{n}:00:00Z","head":null,"mode":"full","bytes":0,"files_changed":null}}"#));
        }
        fs::write(dir.join("s.jsonl"), talk(&[asked("Shout the second line", "2026-12-13T10:30:00.000Z")])).unwrap();
        let s: crate::undo::Session = serde_json::from_str(&format!(r#"{{"session":"s1","agent":true,"worktree":null,"started":"","last":"","turns":1,"bytes":0,"files_changed":null,"checkpoints":[{}]}}"#, list.join(","))).unwrap();
        let mut all: Sessions = serde_json::from_str(r#"{"format":1,"root":"","sessions":[],"damaged":[],"unfinished":null}"#).unwrap();
        all.sessions.push(s);
        let t = Threads::read(&home, &home.join("data"), &root);
        let w = why(&root, "a.txt", points[2].1, &t, Some(&all));
        let who = |i: usize| w.lines[i].first().map(|n| &w.changes[*n as usize]);
        assert!(who(0).is_none(), "it was there before the first checkpoint");
        let c = who(1).unwrap();
        assert!(matches!(&c.who, Who::Command { checkpoint, .. } if checkpoint == "s1/1"));
        assert_eq!(story(&t, c).asked.as_deref(), Some("Shout the second line"));
        assert!(matches!(&who(2).unwrap().who, Who::Person { checkpoint } if checkpoint == "s1/2"));
        fs::remove_dir_all(home).unwrap();
    }
}
