//! Changes that a tool makes for the person: a new name everywhere, a fix for a problem, and the whole file as its
//! language is written. Each is one step back in every file that it touches.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gpui::{Context, Entity, Window, prelude::*};
use kernel::format::{self, No};
use quarter_code::{Buffer, Pos};
use quarter_kit::input::{Input, InputEvent};
use quarter_lsp::{Action, Encoding, FileEdits, FormatOptions, WorkspaceEdit, apply_edits, offset_at};

use crate::editor::Editor;
use crate::servers::{from_pos, range, same_file};
use crate::state::{Dialog, Kernel};

/// The lines that a formatter changed, as edits of the buffer.
fn lines(b: &Buffer, new: &str) -> Vec<(Range<Pos>, String)> {
    let old = b.text_lf();
    let many = old.split_inclusive('\n').count();
    let at = |l: usize| if l >= many { b.end_pos() } else { Pos { line: l, col: 0 } };
    format::pieces(&old, &new.replace("\r\n", "\n")).into_iter().map(|(a, z, t)| (at(a)..at(z), t)).collect()
}

/// How every file stood when a tool was asked. Its answer is about that text, and about no other.
#[derive(Clone)]
pub struct Asked {
    open: Vec<(PathBuf, u64)>,
    at: SystemTime,
}

/// Edits of one file in one piece: a tool may name a file twice.
fn together(e: WorkspaceEdit) -> Vec<FileEdits> {
    let mut out: Vec<FileEdits> = vec![];
    for f in e.files.into_iter().filter(|f| !f.edits.is_empty()) {
        match out.iter_mut().find(|o| same_file(&o.path, &f.path)) {
            Some(o) => o.edits.extend(f.edits),
            None => out.push(f),
        }
    }
    out
}

impl Kernel {
    /// Formats the file in front. With `save`, it is saved after that, whatever came of the formatting.
    pub fn format_file(&mut self, save: bool, cx: &mut Context<Self>) {
        if let Some(e) = self.editor().cloned() {
            self.format_editor(e, save, cx);
        }
    }

    /// Saves every file with edits, and formats them first when the person wants that at each save.
    pub fn save_all_formatted(&mut self, cx: &mut Context<Self>) {
        if self.format_on_save(cx) {
            for e in self.open_editors().into_iter().filter(|e| e.read(cx).is_dirty()).collect::<Vec<_>>() {
                if !e.read(cx).changed_outside() && format::program(&e.read(cx).path).is_ok() { self.format_editor(e, true, cx) } else { self.save_file(&e, cx) }
            }
        } else {
            self.save_all(cx);
        }
        if let Some((names, how)) = crate::workspace::held_words(&self.held_back(cx)) {
            self.tell(&format!("Not saved: {names}."), Some(how));
            cx.notify();
        }
    }

    /// Whether a save formats the file: the setting for every project, or the switch of this project (off until it is turned on).
    pub fn format_on_save(&self, cx: &Context<Self>) -> bool {
        quarter_kit::prefs(cx).on("editor.format")
            || self.project.as_ref().zip(crate::state::config_dir()).is_some_and(|(p, d)| format::on_save(&d, &p.root))
    }

    /// Turns format on save on or off for this project, and says which it is now.
    pub fn toggle_format_on_save(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(dir)) = (self.project.as_ref().map(|p| p.root.clone()), crate::state::config_dir()) else { return };
        let now = !format::on_save(&dir, &root);
        match format::set_on_save(&dir, &root, now) {
            Ok(()) if now => {
                let trusted = kernel::trust::allowed(&root);
                let more = if trusted { "A save formats the file with the program of its language, in this project only." } else { "The formatter is a program of the project, so it waits until you trust this folder. Until then a save keeps the file as you typed it." };
                self.note("Format on save is on for this project.", Some(more.into()), true, None);
            }
            Ok(()) => self.note("Format on save is off for this project.", None, true, None),
            Err(e) => self.tell("The choice was not kept.", Some(e)),
        }
        cx.notify();
    }

    fn open_editors(&self) -> Vec<Entity<Editor>> {
        self.project.iter().flat_map(|p| p.tabs.iter().filter_map(|t| t.editor.clone())).collect()
    }

    fn asked(&self, cx: &Context<Self>) -> Asked {
        Asked { open: self.open_editors().iter().map(|e| { let x = e.read(cx); (x.path.clone(), x.buffer.version()) }).collect(), at: SystemTime::now() }
    }

    pub fn format_editor(&mut self, e: Entity<Editor>, save: bool, cx: &mut Context<Self>) {
        // Format runs the project's own formatter and settings (A34): until the folder is trusted, a save saves as it is.
        if self.project.as_ref().is_some_and(|p| !kernel::trust::allowed(&p.root)) {
            if save {
                self.save_file(&e, cx);
            } else {
                self.ask_trust();
            }
            return cx.notify();
        }
        let (path, text, version) = { let x = e.read(cx); (x.path.clone(), x.buffer.text_lf(), x.buffer.version()) };
        let file = path.clone();
        let work = cx.background_spawn(async move { format::format(&text, &file) });
        cx.spawn(async move |this, cx| {
            let out = work.await;
            this.update(cx, |k, cx| {
                // Somebody typed meanwhile: then what came back is about another text.
                let same = e.read(cx).buffer.version() == version;
                let mut failed = None;
                match out {
                    Ok(new) if same => {
                        let edits = lines(&e.read(cx).buffer, &new);
                        if !edits.is_empty() {
                            e.update(cx, |e, cx| e.change(edits, cx));
                        } else if !save {
                            k.note("Nothing to change: this file is formatted already.", None, true, None);
                        }
                    }
                    Ok(_) => {}
                    // The language's server may know how, when no program does.
                    Err(No::Unknown | No::Missing(..)) if k.format_by_server(&e, save, cx) => return,
                    Err(No::Missing(p, get)) if !save => k.tell(&format!("{p} is not on this computer."), Some(format!("It formats this kind of file. Get it: {get}"))),
                    Err(No::Unknown) if !save => k.tell("Kernel knows no program that formats this kind of file.", None),
                    Err(No::Failed(why)) => failed = Some(why),
                    Err(_) => {}
                }
                if save {
                    k.save_file(&e, cx);
                }
                // After the save, so that the words stay on the screen: the file was kept as it was typed.
                if let Some(why) = failed {
                    k.tell(if save { "Saved as you typed it. It was not formatted." } else { "Not formatted." }, Some(why));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks the language's server to format. False when there is none that can.
    fn format_by_server(&mut self, e: &Entity<Editor>, save: bool, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.tell_now(e, cx).filter(|c| c.capabilities().is_some_and(|x| x.format)) else { return false };
        let (path, version, indent) = { let x = e.read(cx); (x.path.clone(), x.buffer.version(), x.buffer.indent) };
        let (send, recv) = async_channel::bounded(1);
        c.format(&path, FormatOptions { tab_size: indent.width as u32, insert_spaces: !indent.tabs }, move |r| _ = send.try_send(r));
        let (e, encoding) = (e.clone(), c.encoding());
        cx.spawn(async move |this, cx| {
            let out = recv.recv().await;
            this.update(cx, |k, cx| {
                if let Ok(Ok(all)) = out
                    && e.read(cx).buffer.version() == version
                    && !all.is_empty()
                {
                    e.update(cx, |e, cx| {
                        let edits = all.iter().map(|x| (range(&e.buffer, encoding, &x.range), x.text.clone())).collect();
                        e.change(edits, cx);
                    });
                }
                if save {
                    k.save_file(&e, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        true
    }

    // ---------- a new name

    /// Asks for the new name of what is under the cursor.
    pub fn ask_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.editor().cloned() else { return };
        let Some(c) = self.tell_now(&e, cx) else {
            self.tell("Not renamed: Kernel cannot tell where the name is used.", Some(crate::servers::NO_SERVER.into()));
            return cx.notify();
        };
        let (path, at) = (e.read(cx).path.clone(), e.read(cx).cursor());
        let line = e.read(cx).buffer.line(at.line).into_owned();
        let part = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$';
        let from = line[..at.col].char_indices().rev().take_while(|x| part(x.1)).last().map_or(at.col, |x| x.0);
        let to = line[at.col..].char_indices().find(|x| !part(x.1)).map_or(line.len(), |x| at.col + x.0);
        let old = line[from..to].to_string();
        if old.is_empty() {
            self.tell("Put the cursor on a name first.", None);
            return cx.notify();
        }
        let input = cx.new(|cx| { let mut i = Input::new("New name", self.theme.clone(), cx); i.set(&old, cx); i });
        cx.subscribe_in(&input, window, |k, _, e, _, cx| match e {
            InputEvent::Enter { .. } => k.rename_now(cx),
            InputEvent::Escape => k.dismiss(cx),
            _ => cx.notify(),
        })
        .detach();
        window.focus(&input.read(cx).focus.clone(), cx);
        let pos = from_pos(&e.read(cx).buffer, c.encoding(), at);
        self.dialog = Some(Dialog::Rename { input, old, path, pos, client: c, running: false, asked: self.asked(cx) });
        cx.notify();
    }

    pub fn rename_now(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Rename { input, old, path, pos, client, running, asked }) = &mut self.dialog else { return };
        let new = input.read(cx).text().trim().to_string();
        if *running || new.is_empty() || new == *old {
            return;
        }
        // While clangd still builds its index of the project its rename knows only the files it has read, and would miss the
        // rest. `indexing` says so only for clangd: other servers work a rename out when asked.
        if let Some(work) = client.indexing() {
            let id = client.spec().id.clone();
            self.dialog = None;
            self.tell("Nothing was renamed yet.", Some(format!("{id} is still reading the project ({work}). Files it has not read would keep the old name. Rename again when it is done.")));
            cx.notify();
            return;
        }
        *running = true;
        let (send, recv) = async_channel::bounded(1);
        client.rename(path, *pos, &new, move |r| _ = send.try_send(r));
        let (old, encoding, asked) = (old.clone(), client.encoding(), asked.clone());
        cx.spawn(async move |this, cx| {
            let out = recv.recv().await;
            this.update(cx, |k, cx| {
                k.dialog = None;
                match out {
                    Ok(Ok(e)) if e.files.iter().all(|f| f.edits.is_empty()) => k.tell("Nothing here can be renamed.", None),
                    Ok(Ok(e)) => k.apply_all(e, encoding, &asked, &format!("{old} is {new} now"), cx),
                    Ok(Err(why)) => k.tell("It was not renamed.", Some(why)),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // ---------- fixes

    /// Asks what can be done about the place under the cursor, or about what is picked.
    pub fn ask_fixes(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor().cloned() else { return };
        let Some(c) = self.tell_now(&e, cx) else {
            self.tell("No fixes for this place.", Some(crate::servers::NO_SERVER.into()));
            return cx.notify();
        };
        let (path, encoding, text) = (e.read(cx).path.clone(), c.encoding(), e.read(cx).buffer.text_lf());
        let r = { let b = &e.read(cx).buffer; let s = b.selections().last().copied().unwrap_or_default(); from_pos(b, encoding, s.start())..from_pos(b, encoding, s.end()) };
        let (send, recv) = async_channel::bounded(1);
        c.code_actions(&path, r, move |r| _ = send.try_send(r));
        let asked = self.asked(cx);
        cx.spawn(async move |this, cx| {
            let out = recv.recv().await;
            this.update(cx, |k, cx| {
                match out {
                    Ok(Ok(mut all)) => {
                        all.retain(|a| a.disabled.is_none());
                        all.iter_mut().for_each(|a| plain_title(a, &path, &text, encoding));
                        // Fixes before other changes, and the one that the server would take first of all.
                        all.sort_by_key(|a| (!a.preferred, !a.kind.as_deref().is_some_and(|k| k.starts_with("quickfix")), a.title.clone()));
                        if all.is_empty() {
                            k.note("There is nothing to fix or to change here.", None, true, None);
                        } else if k.dialog.is_none() {
                            k.dialog = Some(Dialog::Fixes { all, client: c, running: false, asked });
                        }
                    }
                    Ok(Err(why)) => k.tell("No fixes for this place.", Some(why)),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn fix_now(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(Dialog::Fixes { all, client, running, asked }) = &mut self.dialog else { return };
        let asked = asked.clone();
        let Some(a) = all.get(i).cloned().filter(|_| !*running) else { return };
        *running = true;
        let (send, recv) = async_channel::bounded(1);
        client.apply(&a, move |r| _ = send.try_send(r));
        let encoding = client.encoding();
        cx.spawn(async move |this, cx| {
            let out = recv.recv().await;
            this.update(cx, |k, cx| {
                k.dialog = None;
                match out {
                    Ok(Ok(e)) if e.files.iter().all(|f| f.edits.is_empty()) => k.note("That changed nothing.", None, true, None),
                    Ok(Ok(e)) => k.apply_all(e, encoding, &asked, &a.title, cx),
                    Ok(Err(why)) => k.tell("It was not done.", Some(why)),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Makes changes in many files. Those that are open change in their editor, so undo takes them back there; the
    /// others on the disk. First all of them are tried, so a mistake in one leaves every file as it was.
    fn apply_all(&mut self, e: WorkspaceEdit, encoding: Encoding, asked: &Asked, what: &str, cx: &mut Context<Self>) {
        let open = self.open_editors();
        let name = |p: &Path| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let (mut here, mut there): (Vec<(Entity<Editor>, Vec<(Range<Pos>, String)>)>, Vec<(PathBuf, String)>) = (vec![], vec![]);
        let mut places = 0;
        for f in together(e) {
            places += f.edits.len();
            let old = || Some(format!("{} changed since the question was asked. Ask again.", name(&f.path)));
            if let Some(x) = open.iter().find(|x| same_file(&x.read(cx).path, &f.path)) {
                let ed = x.read(cx);
                let b = &ed.buffer;
                // One that was opened only now has no version from before, and then its file has to be older.
                let same = match asked.open.iter().find(|o| same_file(&o.0, &f.path)) { Some(o) => o.1 == b.version(), None => !ed.is_dirty() && unchanged(&f.path, asked.at) };
                if !same {
                    return self.tell("Nothing was changed.", old());
                }
                // An open file is saved again after the change, so one that cannot be written refuses it here.
                if ed.read_only || !can_write(&f.path) {
                    return self.tell("Nothing was changed.", Some(format!("{} can only be read.", name(&f.path))));
                }
                if let Err(why) = apply_edits(&b.text_lf(), &f.edits, encoding) {
                    return self.tell("Nothing was changed.", Some(format!("{}: {why}", f.path.display())));
                }
                here.push((x.clone(), f.edits.iter().map(|y| (range(b, encoding, &y.range), y.text.clone())).collect()));
                continue;
            }
            if !unchanged(&f.path, asked.at) {
                return self.tell("Nothing was changed.", old());
            }
            if !can_write(&f.path) {
                return self.tell("Nothing was changed.", Some(format!("{} can only be read.", name(&f.path))));
            }
            match std::fs::read_to_string(&f.path).map_err(|e| e.to_string()).and_then(|t| apply_edits(&t, &f.edits, encoding)) {
                Ok(t) => there.push((f.path.clone(), t)),
                Err(why) => return self.tell("Nothing was changed.", Some(format!("{}: {why}", f.path.display()))),
            }
        }
        let files = here.len() + there.len();
        // The editors first: they can still say no, and then no file on the disk was touched.
        let mut done: Vec<(Entity<Editor>, bool)> = vec![];
        for (x, edits) in here {
            let clean = !x.read(cx).is_dirty();
            if !x.update(cx, |x, cx| x.change(edits, cx)) {
                let bad = name(&x.read(cx).path);
                done.iter().for_each(|(x, _)| _ = x.update(cx, |x, cx| x.take_back(cx)));
                return self.tell("Nothing was changed.", Some(format!("The edits of {bad} do not fit together.")));
            }
            done.push((x, clean));
        }
        for (path, text) in there {
            // As the editor saves: a link stays a link, and the file it points at is written.
            if let Err(why) = quarter_link::whole(&path, &text) {
                return self.tell("Only a part was changed.", Some(format!("{}: {why}", path.display())));
            }
        }
        // A file that was saved before is saved again: else the project would not build until somebody saves it.
        done.into_iter().filter(|x| x.1).for_each(|(x, _)| self.save_file(&x, cx));
        self.say(format!("{what}: {places} {} in {files} {}.", if places == 1 { "place" } else { "places" }, if files == 1 { "file" } else { "files" }), true);
    }
}

/// clang gives some fixes the words of its note, such as "'gpio_put' declared here", which says nothing of what the fix does.
/// Such a fix is named by its one edit: "Change gpio_putt to gpio_put".
fn plain_title(a: &mut Action, path: &Path, text: &str, encoding: Encoding) {
    if !a.title.ends_with(" declared here") {
        return;
    }
    let plain = |t: &str| !t.is_empty() && !t.contains('\n');
    let Some(edit) = &a.edit else { return };
    let [f] = &edit.files[..] else { return };
    let [x] = &f.edits[..] else { return };
    if !same_file(&f.path, path) || !plain(&x.text) {
        return;
    }
    let (from, to) = (offset_at(text, x.range.start, encoding), offset_at(text, x.range.end, encoding));
    if let Some(old) = text.get(from..to).filter(|old| plain(old)) {
        a.title = format!("Change {old} to {}", x.text);
    }
}

/// Whether a file is still the one from before a moment. File systems round their times, so a second is let pass.
fn unchanged(path: &Path, at: SystemTime) -> bool {
    std::fs::metadata(path).and_then(|m| m.modified()).is_ok_and(|t| t <= at + std::time::Duration::from_secs(1))
}

/// Whether a file can be written, asked without changing it. A disk that is read only, a file without the right to write, and a
/// folder where the new copy cannot be made all say no. Without this a file that can only be read was replaced all the same,
/// because a new copy may take the place of one that cannot be written. The folder is asked by making the copy's empty file
/// there and taking it away: the rights of a folder alone do not say it, on Unix for this person, nor on Windows, where the
/// read-only mark of a folder stops no new file.
fn can_write(path: &Path) -> bool {
    if std::fs::OpenOptions::new().write(true).open(path).is_err() {
        return false;
    }
    let half = half_of(path);
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&half) {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&half);
            true
        }
        Err(_) => false,
    }
}

/// A name beside a file, for the empty file that asks whether its folder takes a new one.
fn half_of(path: &Path) -> PathBuf {
    path.with_extension(format!("{}.tmp", std::process::id()))
}

/// The word for the kind of a change, for the list.
pub fn kind(a: &Action) -> &'static str {
    match a.kind.as_deref().unwrap_or("") {
        k if k.starts_with("quickfix") => "fix",
        k if k.starts_with("refactor.extract") => "take out",
        k if k.starts_with("refactor.inline") => "put in",
        k if k.starts_with("refactor") => "rebuild",
        k if k.starts_with("source") => "file",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quarter_lsp::{LspPos, TextEdit};

    #[test]
    fn a_file_that_is_named_twice_is_changed_once() {
        let at = |l: u32, t: &str| TextEdit { range: LspPos { line: l, character: 0 }..LspPos { line: l, character: 3 }, text: t.into() };
        let f = |p: &str, v: Vec<TextEdit>| FileEdits { path: p.into(), version: None, edits: v };
        let all = together(WorkspaceEdit { files: vec![f("/a.rs", vec![at(2, "new")]), f("/b.rs", vec![]), f("/a.rs", vec![at(0, "new")])] });
        assert_eq!((all.len(), all[0].edits.len()), (1, 2));
        assert_eq!(apply_edits("old\nx\nold\n", &all[0].edits, Encoding::Utf16).unwrap(), "new\nx\nnew\n");
        let twice = together(WorkspaceEdit { files: vec![f("/a.rs", vec![at(0, "one")]), f("/a.rs", vec![at(0, "two")])] });
        assert!(apply_edits("old\n", &twice[0].edits, Encoding::Utf16).is_err(), "two edits of one place are refused");
    }

    /// Worked by hand: columns 4 to 13 of the line are `gpio_putt`, and the edit puts `gpio_put` there.
    #[test]
    fn a_fix_with_the_words_of_a_note_is_named_by_what_it_changes() {
        let text = "    gpio_putt(PICO_DEFAULT_LED_PIN, led_on);\n";
        let edit = |t: &str| Some(WorkspaceEdit { files: vec![FileEdits { path: "/w/broken.c".into(), version: None, edits: vec![TextEdit { range: LspPos { line: 0, character: 4 }..LspPos { line: 0, character: 13 }, text: t.into() }] }] });
        let action = |title: &str, edit: Option<WorkspaceEdit>| Action { title: title.into(), kind: Some("quickfix".into()), preferred: false, disabled: None, edit, raw: serde_json::Value::Null };
        let mut a = action("'gpio_put' declared here", edit("gpio_put"));
        plain_title(&mut a, Path::new("/w/broken.c"), text, Encoding::Utf16);
        assert_eq!(a.title, "Change gpio_putt to gpio_put");
        // Titles that say what they do, notes with no edit or with more than a word, and an edit of another file stay as written.
        for (title, e, file) in [
            ("change 'gpio_putt' to 'gpio_put'", edit("gpio_put"), "/w/broken.c"),
            ("'gpio_put' declared here", None, "/w/broken.c"),
            ("'gpio_put' declared here", edit("a\nb"), "/w/broken.c"),
            ("'gpio_put' declared here", edit(""), "/w/broken.c"),
            ("'gpio_put' declared here", edit("gpio_put"), "/w/other.c"),
        ] {
            let mut a = action(title, e);
            plain_title(&mut a, Path::new(file), text, Encoding::Utf16);
            assert_eq!(a.title, title);
        }
        // An edit past the end of the text, as from a server that has an older version, is left alone.
        let mut a = action("'x' declared here", Some(WorkspaceEdit { files: vec![FileEdits { path: "/w/broken.c".into(), version: None, edits: vec![TextEdit { range: LspPos { line: 9, character: 0 }..LspPos { line: 9, character: 3 }, text: "x".into() }] }] }));
        plain_title(&mut a, Path::new("/w/broken.c"), text, Encoding::Utf16);
        assert_eq!(a.title, "'x' declared here");
    }

    /// A rename or a fix that reaches a file that can only be read changes nothing at all, and says which file. A tree on a
    /// disk that is read only, such as a vendor's SDK, is the real case; a file without the right to write stands in for it.
    /// Worked by hand: `int count;` with columns 4 to 9 made `total` is `int total;`.
    #[cfg(unix)]
    #[gpui::test]
    fn a_change_that_reaches_a_file_that_can_only_be_read_changes_nothing(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        use std::os::unix::fs::PermissionsExt;
        let dir = project("mend-read-only");
        let (a, b) = (dir.join("a.c"), dir.join("b.c"));
        std::fs::write(&a, "int count;\n").unwrap();
        std::fs::write(&b, "int count;\n").unwrap();
        let (k, cx) = open(cx, &dir);
        click(cx, "file a.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("a.c is open"));
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        mode(&b, 0o444);
        if std::fs::OpenOptions::new().write(true).open(&b).is_ok() {
            crate::rows4::aloud("SKIPPED: the files of this test can be written whatever their rights say (root), so a file that can only be read cannot be made here");
            return;
        }
        let edit = |names: &[&str]| WorkspaceEdit {
            files: names.iter().map(|n| FileEdits { path: dir.join(n), version: None, edits: vec![TextEdit { range: LspPos { line: 0, character: 4 }..LspPos { line: 0, character: 9 }, text: "total".into() }] }).collect(),
        };
        let change = |cx: &mut gpui::VisualTestContext, names: &[&str]| {
            k.update(cx, |k, cx| {
                let asked = k.asked(cx);
                k.apply_all(edit(names), Encoding::Utf16, &asked, "count is total now", cx);
            });
            cx.run_until_parked();
            k.read_with(cx, |k, _| k.notice.as_ref().map(|n| (n.text.clone(), n.detail.clone().unwrap_or_default())).unwrap_or_default())
        };
        let text = |cx: &mut gpui::VisualTestContext| e.read_with(cx, |e, _| e.buffer.text());

        // b.c is not open and can only be read: a.c, which is open, stays as it was too.
        let said = change(cx, &["a.c", "b.c"]);
        assert_eq!(said.0, "Nothing was changed.", "{said:?}");
        assert!(said.1.contains("b.c can only be read"), "{said:?}");
        assert_eq!(text(cx), "int count;\n", "the open file was changed");
        assert!(!e.read_with(cx, |e, _| e.is_dirty()));
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "int count;\n", "the file that can only be read was written");

        // The open file itself can only be read.
        mode(&b, 0o644);
        mode(&a, 0o444);
        let said = change(cx, &["a.c", "b.c"]);
        assert!(said.0 == "Nothing was changed." && said.1.contains("a.c can only be read"), "{said:?}");
        assert_eq!(text(cx), "int count;\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "int count;\n", "b.c was written while a.c refused");

        // Both can be written: both change, so the refusals above are not a test that always refuses.
        mode(&a, 0o644);
        change(cx, &["a.c", "b.c"]);
        assert_eq!(text(cx), "int total;\n");
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "int total;\n", "the open file that was saved before is saved again");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "int total;\n");
        // Anywhere in the log: a language server of the computer may say that it started after the change.
        let said = k.read_with(cx, |k, _| k.log.iter().map(|l| l.text.clone()).collect::<Vec<_>>());
        assert!(said.iter().any(|l| l == "count is total now: 2 places in 2 files."), "{said:?}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// include/board.h is a link to ../shared/board.h and is not open. A new name in it is written to the file that the link
    /// points at, and the link stays a link. Worked by hand: columns 8 to 15 of `#define LED_PIN 25` are `LED_PIN`.
    #[cfg(unix)]
    #[gpui::test]
    fn a_new_name_in_a_linked_header_goes_to_the_file_and_keeps_the_link(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("mend-linked-header");
        std::fs::create_dir_all(dir.join("include")).unwrap();
        std::fs::create_dir_all(dir.join("shared")).unwrap();
        let (link, real) = (dir.join("include/board.h"), dir.join("shared/board.h"));
        std::fs::write(&real, "#define LED_PIN 25\n").unwrap();
        std::os::unix::fs::symlink("../shared/board.h", &link).unwrap();
        let (k, cx) = open(cx, &dir);
        let edit = WorkspaceEdit { files: vec![FileEdits { path: link.clone(), version: None, edits: vec![TextEdit { range: LspPos { line: 0, character: 8 }..LspPos { line: 0, character: 15 }, text: "USER_LED".into() }] }] };
        k.update(cx, |k, cx| {
            let asked = k.asked(cx);
            k.apply_all(edit, Encoding::Utf16, &asked, "LED_PIN is USER_LED now", cx);
        });
        cx.run_until_parked();
        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink(), "the link was replaced by a plain file");
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "#define USER_LED 25\n", "the file the link points at kept the old name");
        assert_eq!(std::fs::read_dir(dir.join("include")).unwrap().count(), 1, "a half-made file was left");
        assert_eq!(std::fs::read_dir(dir.join("shared")).unwrap().count(), 1, "a half-made file was left");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A folder that this person may not write, though another may, refuses as well: the new copy of a file is made in its
    /// folder. Before, only a folder that nobody at all could write said no. So vendor/b.c passed, the open a.c was changed,
    /// and then b.c's copy could not be made: "Only a part was changed." On Windows the read-only mark of a folder stops no
    /// new file, and asking by making the copy says yes there, where the mark alone said no.
    #[cfg(unix)]
    #[gpui::test]
    fn a_change_that_reaches_a_folder_that_cannot_be_written_changes_nothing(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        use std::os::unix::fs::PermissionsExt;
        let dir = project("mend-locked-folder");
        let vendor = dir.join("vendor");
        std::fs::create_dir_all(&vendor).unwrap();
        let (a, b) = (dir.join("a.c"), vendor.join("b.c"));
        std::fs::write(&a, "int count;\n").unwrap();
        std::fs::write(&b, "int count;\n").unwrap();
        let mode = |p: &Path, m: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        mode(&b, 0o666);
        // The owner may not write the folder, its group may: so the system does not call it read only, but it is for this person.
        mode(&vendor, 0o575);
        if std::fs::write(vendor.join("probe"), "").is_ok() {
            mode(&vendor, 0o755);
            crate::rows4::aloud("SKIPPED: a folder of this test can be written whatever its rights say (root), so one that cannot be written cannot be made here");
            return;
        }
        let (k, cx) = open(cx, &dir);
        click(cx, "file a.c");
        let e = k.read_with(cx, |k, _| k.editor().cloned().expect("a.c is open"));
        let edit = WorkspaceEdit {
            files: [&a, &b].iter().map(|p| FileEdits { path: p.to_path_buf(), version: None, edits: vec![TextEdit { range: LspPos { line: 0, character: 4 }..LspPos { line: 0, character: 9 }, text: "total".into() }] }).collect(),
        };
        k.update(cx, |k, cx| {
            let asked = k.asked(cx);
            k.apply_all(edit, Encoding::Utf16, &asked, "count is total now", cx);
        });
        cx.run_until_parked();
        let said = k.read_with(cx, |k, _| k.notice.as_ref().map(|n| (n.text.clone(), n.detail.clone().unwrap_or_default())).unwrap_or_default());
        let text = e.read_with(cx, |e, _| e.buffer.text());
        mode(&vendor, 0o755);
        assert_eq!(said.0, "Nothing was changed.", "{said:?}");
        assert!(said.1.contains("b.c can only be read"), "{said:?}");
        assert_eq!(text, "int count;\n", "the open file was changed");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "int count;\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
