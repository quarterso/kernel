//! From code to the conversation that wrote it, and back: why a line is here, the conversation as a page, and
//! comments on lines that go to the agent together.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, Context, Div, Entity, FontWeight, Role, SharedString, Window, div, prelude::*, px, relative};
use kernel::threads::{self, Step, Threads};
use kernel::why::{self, Story, Who, Why};
use quarter_kit::FollowsFocus;
use quarter_kit::input::{Input, InputEvent};
use quarter_kit::{Kind, button, c, icon, icon_button, message, small_title};
use quarter_shell::theme::Theme;

use crate::diff::{DiffRow, dress, rows_of, short};
use crate::editor::Editor;
use crate::overview::page;
use crate::state::{FileTab, Kernel, Preview, Project, Tab};
use crate::when;
use crate::workspace::Below;

/// What is known about the file in front.
pub struct Known {
    pub path: PathBuf,
    version: u64,
    why: Arc<Why>,
}

/// The changes that made one line, newest first, each with its words.
pub struct LineStory {
    made_by: Vec<u32>,
    parts: Vec<(u64, Who, Story, Vec<DiffRow>)>,
}

/// A comment for the agent on some lines.
#[derive(Clone)]
pub struct Remark {
    pub place: String,
    pub quote: String,
    pub text: String,
}

#[derive(Default)]
pub struct Talk {
    threads: Option<Arc<Threads>>,
    pub known: Option<Known>,
    pub line: Option<LineStory>,
    pub remarks: Vec<Remark>,
    /// The comment that is being written.
    pub draft: Option<(Remark, Entity<Input>)>,
    ticket: u64,
}

/// A conversation in a tab.
pub struct Page {
    pub title: String,
    /// Each request: its first words, when, and how many edits came of it.
    turns: Vec<(String, u64, usize)>,
    at: usize,
    steps: Option<Vec<PageStep>>,
    /// The turn was too long to read whole.
    cut: bool,
    helper: bool,
    ticket: u64,
}

enum PageStep {
    Plain(Step),
    Edited { file: String, rows: Vec<DiffRow> },
}

fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

fn first_words(s: &str, most: usize) -> String {
    let one: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > most { one.chars().take(most - 1).collect::<String>() + "…" } else { one }
}

fn who(w: &Who) -> &'static str {
    match w {
        Who::Edit { thread, .. } if threads::agent_of(thread) == "codex" => "Codex",
        Who::Shell { thread, .. } if threads::agent_of(thread) == "codex" => "Codex, with a command",
        Who::Edit { .. } => "Claude Code",
        Who::Shell { .. } => "Claude Code, with a command",
        Who::Command { .. } => "Changed in an agent's turn",
        Who::Person { .. } => "Not the agent",
    }
}

/// A comment that was being written when another began: kept with its words, or dropped when it has none.
pub fn keep_unsent(remarks: &mut Vec<Remark>, mut old: Remark, typed: &str) {
    old.text = typed.trim().to_string();
    if !old.text.is_empty() {
        remarks.push(old);
    }
}

/// The comments as one message.
pub fn letter(remarks: &[Remark]) -> String {
    let mut s = String::from("Please look at my comments on these lines:\n");
    for (i, r) in remarks.iter().enumerate() {
        s += &format!("\n{}. {}\n", i + 1, r.place);
        s.extend(r.quote.lines().take(8).map(|l| format!("> {l}\n")));
        s += &format!("{}\n", r.text);
    }
    s
}

impl Kernel {
    /// Finds out why each line of the file in front is there. The first time in a project it reads its
    /// conversations; after that, only what came since.
    pub fn read_why(&mut self, cx: &mut Context<Self>) {
        let Some(e) = self.editor().cloned() else { return };
        let Some(home) = home() else { return };
        let Some(data) = kernel::api::data_dir() else { return };
        if !quarter_kit::prefs(cx).on("agent.why") {
            return;
        }
        let Some(p) = &mut self.project else { return };
        let (path, version, text) = (e.read(cx).path.clone(), e.read(cx).buffer.version(), e.read(cx).buffer.text());
        let Some(rel) = p.relative(&path) else { return };
        p.talk.ticket += 1;
        let (root, sessions, ticket) = (p.root.clone(), p.raw.clone(), p.talk.ticket);
        let work = move || {
            let all = Threads::read(&home, &data, &root);
            let w = why::why(&root, &rel, &text, &all, sessions.as_ref());
            // The note at a line's end: who, when, and what was asked.
            let notes: Vec<Option<SharedString>> = {
                let mut short: Vec<Option<Option<SharedString>>> = vec![None; w.changes.len()];
                w.lines
                    .iter()
                    .map(|l| {
                        let n = *l.first()? as usize;
                        short[n]
                            .get_or_insert_with(|| {
                                let x = &w.changes[n];
                                let asked = why::story(&all, x).asked?;
                                Some(format!("{}, {}  ·  {}", who(&x.who), when::ago_ms(x.time), first_words(&asked, 80)).into())
                            })
                            .clone()
                    })
                    .collect()
            };
            (Arc::new(all), Arc::new(w), notes)
        };
        self.ask(cx, work, move |k, (all, w, notes), cx| {
            let Some(p) = k.project.as_mut().filter(|p| p.talk.ticket == ticket) else { return };
            p.talk.threads = Some(all);
            p.talk.known = Some(Known { path, version, why: w });
            p.talk.line = None;
            e.update(cx, |e, cx| {
                if e.buffer.version() == version {
                    e.origin = notes;
                    cx.notify();
                }
            });
            k.read_line(cx);
        });
    }

    /// The story of the line the cursor is on, while the panel is open.
    pub fn read_line(&mut self, cx: &mut Context<Self>) {
        if self.below != Some(Below::Why) {
            return;
        }
        let Some(e) = self.editor() else { return };
        let (at, version, path) = (e.read(cx).cursor().line, e.read(cx).buffer.version(), e.read(cx).path.clone());
        let Some(p) = &mut self.project else { return };
        let Some(k) = p.talk.known.as_ref().filter(|k| k.path == path) else { return };
        if k.version != version {
            p.talk.line = None; // The lines moved since. Saving looks again.
            return;
        }
        let made_by: Vec<u32> = k.why.lines.get(at).cloned().unwrap_or_default().into_iter().take(12).collect();
        if p.talk.line.as_ref().is_some_and(|l| l.made_by == made_by) {
            return;
        }
        let (Some(all), w) = (p.talk.threads.clone(), k.why.clone()) else { return };
        let same = made_by.clone();
        self.ask(
            cx,
            move || {
                made_by
                    .iter()
                    .map(|n| {
                        let x = &w.changes[*n as usize];
                        let s = why::story(&all, x);
                        let mut rows = rows_of(&s.hunks);
                        dress(&mut rows, &path);
                        (x.time, x.who.clone(), s, rows)
                    })
                    .collect()
            },
            move |k, parts, _| {
                if let Some(p) = &mut k.project {
                    p.talk.line = Some(LineStory { made_by: same, parts });
                }
            },
        );
    }

    /// What the story of the line under the cursor says was asked, one entry for each change that wrote it, newest first.
    #[cfg(test)]
    pub fn why_asked(&self) -> Option<Vec<Option<String>>> {
        self.project.as_ref()?.talk.line.as_ref().map(|l| l.parts.iter().map(|p| p.2.asked.clone()).collect())
    }

    pub fn toggle_why(&mut self, cx: &mut Context<Self>) {
        self.below = if self.below == Some(Below::Why) { None } else { Some(Below::Why) };
        self.read_why(cx);
        self.read_line(cx);
    }

    pub fn why_panel(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let say = |text: &str| div().p_4().text_color(c(t.ink_3)).child(text.to_string()).into_any_element();
        let Some(e) = self.editor() else { return say("Open a file and put the cursor on a line. Here is who wrote it, and what was asked.") };
        if !quarter_kit::prefs(cx).on("agent.why") {
            return say("This is off in Settings, Coding agents.");
        }
        let (at, version) = (e.read(cx).cursor().line, e.read(cx).buffer.version());
        match &p.talk.known {
            None => return say("Reading this project's conversations…"),
            Some(k) if k.path != e.read(cx).path => return say("Reading…"),
            Some(k) if k.version != version => return say("The text changed. Save it, and the lines are looked up again."),
            _ => {}
        }
        let Some(l) = &p.talk.line else { return say("Reading…") };
        if l.parts.is_empty() {
            let by = e.read(cx).blame.get(at).cloned().flatten().map(|a| format!(" Git has it from {}, {}: {}", a.name, when::ago_ms(a.when.max(0) as u64 * 1000), a.subject)).unwrap_or_default();
            return say(&format!("Line {}: no conversation on this computer wrote it.{by}", at + 1));
        }
        div().id("why").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().follows_focus().p_3().gap_3()
            .children(l.parts.iter().enumerate().map(|(i, (time, w, s, rows))| {
                let head = div().flex().flex_none().items_center().gap_2()
                    .child(icon(if matches!(w, Who::Person { .. }) { "file-text" } else { "sparkles" }, 15., c(t.action)))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(if i == 0 { format!("Line {}", at + 1) } else { "Before that".into() }))
                    .child(div().text_color(c(t.ink_3)).text_size(px(12.)).child(format!("{}{}, {}", who(w), if s.helper { " (a helper)" } else { "" }, when::ago_ms(*time))))
                    .child(div().flex_1())
                    .when_some(s.turn.clone(), |d, (path, turn)| d.child(button(t, SharedString::from(format!("why-open-{i}")), "Open the conversation", Some("message-square"), Kind::Quiet, cx.listener(move |k, _, w, cx| k.open_talk(&path, Some(turn), w, cx)))));
                let words = div().flex().flex_col().flex_1().min_w_0().gap_2()
                    .when_some(s.asked.clone(), |d, a| d.child(asked(t, &first_words(&a, 280))))
                    .when_some(s.said.clone(), |d, a| d.child(div().text_color(c(t.ink_2)).line_height(relative(1.5)).child(first_words(&a, 700))))
                    .when(matches!(w, Who::Person { .. }), |d| d.child(div().text_color(c(t.ink_2)).child("It changed between two turns of an agent: by hand, or by another program.")))
                    .when(matches!(w, Who::Command { .. }), |d| d.child(div().text_color(c(t.ink_3)).child("No edit and no command in a conversation has this line. The checkpoint after this turn saw it change.")))
                    .when_some(s.ran.clone().filter(|r| r != "Ran a command"), |d, r| d.child(div().flex().items_center().gap_1p5().text_color(c(t.ink_3)).child(icon("terminal", 13., c(t.ink_3))).child(r)));
                div().flex().flex_col().flex_none().gap_2().when(i > 0, |d| d.pt_3())
                    .child(head)
                    .child(div().flex().items_start().gap_4().child(words).when(!rows.is_empty(), |d| d.child(div().flex_1().min_w_0().rounded_md().overflow_hidden().child(short(t, rows, 14)))))
            }))
            .into_any_element()
    }

    // ---------- the conversation

    /// Opens a conversation in a tab, at one of its requests or at the last one.
    pub fn open_talk(&mut self, path: &Path, turn: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let ix = p.tabs.iter().position(|t| t.path == path).unwrap_or_else(|| {
            p.tabs.push(FileTab {
                markdown: None,
                path: path.to_path_buf(),
                title: "Conversation".into(),
                editor: None,
                viewer: None,
                known: None,
                preview: Preview::Text(vec![]),
                talk: Some(Page { title: "Conversation".into(), turns: vec![], at: 0, steps: None, cut: false, helper: path.components().any(|c| c.as_os_str() == "subagents"), ticket: 0 }),
            });
            p.tabs.len() - 1
        });
        p.tab = Tab::File(ix);
        self.read_talk(path, turn, cx);
        self.focus_middle(window, cx);
        cx.notify();
    }

    fn page_mut(&mut self, path: &Path) -> Option<&mut Page> {
        self.project.as_mut()?.tabs.iter_mut().find(|t| t.path == path)?.talk.as_mut()
    }

    fn read_talk(&mut self, path: &Path, turn: Option<usize>, cx: &mut Context<Self>) {
        let (Some(home), Some(data), Some(root)) = (home(), kernel::api::data_dir(), self.project.as_ref().map(|p| p.root.clone())) else { return };
        let Some(page) = self.page_mut(path) else { return };
        page.ticket += 1;
        page.steps = None;
        if let Some(n) = turn {
            page.at = n;
        }
        let ticket = page.ticket;
        let (file, same) = (path.to_path_buf(), path.to_path_buf());
        let work = move || {
            let all = Threads::read(&home, &data, &root);
            let t = all.all.get(&file)?;
            let at = turn.unwrap_or(t.turns.len().saturating_sub(1)).min(t.turns.len().saturating_sub(1));
            let edits = why::edits_in(t);
            let turns = t.turns.iter().enumerate().map(|(i, x)| (threads::line_at(&file, x.at).and_then(|v| threads::request(&v)).map(|w| first_words(&w, 160)).unwrap_or_default(), x.time, edits.get(&i).copied().unwrap_or(0))).collect::<Vec<_>>();
            let (steps, cut) = threads::turn(&file, t, at);
            let steps = steps
                .into_iter()
                .map(|s| match s {
                    Step::Edited { file, hunks, whole } => {
                        let mut rows = match &whole {
                            Some(text) => text.lines().take(200).enumerate().map(|(i, l)| DiffRow::line('+', None, Some(i as u64 + 1), l)).collect(),
                            None => rows_of(&hunks),
                        };
                        dress(&mut rows, Path::new(&file));
                        PageStep::Edited { file, rows }
                    }
                    s => PageStep::Plain(s),
                })
                .collect::<Vec<_>>();
            Some((if threads::agent_of(&file) == "claude" { kernel::claude::title(&file) } else { turns.first().map(|t| first_words(&t.0, 90)) }, turns, at, steps, cut))
        };
        self.ask(cx, work, move |k, out, _| {
            let Some(p) = &mut k.project else { return };
            let Some(tab) = p.tabs.iter_mut().find(|t| t.path == same) else { return };
            let Some(page) = tab.talk.as_mut().filter(|p| p.ticket == ticket) else { return };
            let Some((title, turns, at, steps, cut)) = out else {
                page.steps = Some(vec![]);
                return;
            };
            if let Some(t) = title {
                tab.title = first_words(&t, 28);
                page.title = t;
            }
            (page.turns, page.at, page.steps, page.cut) = (turns, at, Some(steps), cut);
        });
        cx.notify();
    }

    pub fn talk_page(&self, p: &Project, path: &Path, x: &Page, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let turn = |n: usize| {
            let path = path.to_path_buf();
            cx.listener(move |k, _, _, cx| k.read_talk(&path, Some(n), cx))
        };
        let list = div().id("turns").flex().flex_col().flex_none().w(px(270.)).min_h_0().overflow_y_scroll().follows_focus().p_1p5()
            .child(div().px_2().py_1().child(small_title(t, "Requests")))
            .children(x.turns.iter().enumerate().rev().map(|(i, (words, time, edits))| {
                let on = i == x.at;
                quarter_kit::reach(t, div().id(("turn", i))).role(Role::ListItem).aria_label(SharedString::from(words.clone())).aria_selected(on).flex().flex_col().flex_none().px_2().py_1p5().rounded_md().cursor_pointer().when(on, |d| d.bg(c(t.surface_selected))).when(!on, |d| d.hover(|h| h.bg(c(t.surface_hover))))
                    .child(div().max_h(px(36.)).overflow_hidden().line_height(px(18.)).child(words.clone()))
                    .child(div().text_size(px(11.)).text_color(c(t.ink_3)).child(format!("{}{}", when::ago_ms(*time), match edits { 0 => String::new(), 1 => ", 1 edit".into(), n => format!(", {n} edits") })))
                    .on_click(turn(i))
            }));
        let body = match &x.steps {
            None => div().p_4().text_color(c(t.ink_3)).child("Reading…").into_any_element(),
            Some(s) if s.is_empty() => message(t, "message-square", "Nothing to show here", &["This conversation has no requests, or its file is gone.".into()], None).into_any_element(),
            Some(s) => div().id(("turn-page", x.at)).flex().flex_col().flex_1().min_w_0().min_h_0().overflow_y_scroll().follows_focus().p_4().gap_3()
                .children(s.iter().enumerate().map(|(i, s)| self.step(p, i, s, cx)))
                .when(x.cut, |d| d.child(div().text_color(c(t.ink_3)).child("This turn is very long, so only its beginning is shown.")))
                .into_any_element(),
        };
        let (program, id) = (threads::agent_of(path), threads::session_id(path).unwrap_or_default());
        let resumable = !x.helper && !id.is_empty() && !self.agent_runs(cx);
        div().flex().flex_col().flex_1().min_h_0()
            .child(
                div().flex().flex_none().items_center().gap_2().px_4().py_2()
                    .child(icon("message-square", 16., c(t.action)))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(x.title.clone()))
                    .when(x.helper, |d| d.child(div().text_size(px(12.)).text_color(c(t.ink_3)).child("A helper that another agent started")))
                    .when(resumable, |d| d.child(button(t, "talk-go-on", "Go on with it", Some("play"), Kind::Quiet, cx.listener(move |k, _, w, cx| k.go_on_with(program, &id, w, cx)))))
                    .child({
                        let path = path.to_path_buf();
                        icon_button(t, "talk-again", "refresh-cw", "Read again", false, cx.listener(move |k, _, _, cx| k.read_talk(&path, None, cx)))
                    }),
            )
            .child(div().flex().flex_1().min_h_0().child(list).child(body))
            .into_any_element()
    }

    fn step(&self, p: &Project, i: usize, s: &PageStep, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let quiet = |name: &str, text: String| div().flex().flex_none().items_center().gap_2().text_size(px(12.5)).text_color(c(t.ink_3)).child(icon(name, 14., c(t.ink_3))).child(div().min_w_0().truncate().child(text));
        match s {
            PageStep::Plain(Step::Asked(a)) => asked(t, a),
            PageStep::Plain(Step::Said(a)) => div().flex().flex_col().flex_none().gap_2().children(kernel::overview::blocks(a).iter().map(|b| page(t, b))),
            PageStep::Plain(Step::Looked(n)) => quiet("search", if *n == 1 { "Looked at one thing".into() } else { format!("Looked at {n} things") }),
            PageStep::Plain(Step::Ran { what, line }) => div().flex().flex_col().flex_none().gap_1().child(quiet("terminal", what.clone())).when(!line.is_empty(), |d| d.child(div().ml(px(22.)).px_2().py_1().rounded_md().bg(c(t.surface_sunken)).font_family(t.font_mono).text_size(px(12.)).text_color(c(t.ink_2)).children(line.lines().take(4).map(|l| div().truncate().child(l.to_string()))).when(line.lines().count() > 4, |d| d.child(div().text_color(c(t.ink_3)).child(format!("{} more lines", line.lines().count() - 4)))))),
            PageStep::Plain(Step::Edited { .. }) => div(),
            PageStep::Edited { file, rows } => {
                let full = PathBuf::from(file);
                let name = p.relative(&full).unwrap_or_else(|| file.clone());
                let here = full.is_file();
                div().flex().flex_col().flex_none().rounded_lg().overflow_hidden()
                    .child(
                        div().flex().flex_none().items_center().gap_2().h(px(32.)).px_3().bg(c(t.surface_sunken))
                            .child(div().flex_1().min_w_0().truncate().font_family(t.font_mono).text_size(px(12.)).child(name))
                            .when(here, |d| {
                                let line = rows.iter().find_map(|r| if let DiffRow::Line(l) = r { l.new.filter(|_| l.op == '+') } else { None }).map(|n| n as usize);
                                d.child(button(t, ("step-open", i), "Open it as it is now", None, Kind::Quiet, cx.listener(move |k, _, w, cx| k.open_file_at(&full, line, 1, w, cx))))
                            }),
                    )
                    .child(short(t, rows, 60))
            }
        }
    }

    fn agent_runs(&self, cx: &Context<Self>) -> bool {
        self.project.as_ref().and_then(|p| p.agent.as_ref()).is_some_and(|a| a.read(cx).is_running())
    }

    // ---------- comments

    /// Begins a comment on the picked lines of the file in front.
    pub fn comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.editor().cloned() else {
            self.tell("Open a file and pick the lines first.", None);
            return cx.notify();
        };
        let Some(r) = self.project.as_ref().and_then(|p| Some(picked(e.read(cx), &p.relative(&e.read(cx).path)?))) else { return };
        self.write_remark(r, window, cx);
    }

    pub fn write_remark(&mut self, r: Remark, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| Input::new("What should change here, or what do you want to know?", self.theme.clone(), cx));
        cx.subscribe_in(&input, window, |k, _, e, window, cx| match e {
            InputEvent::Enter { .. } => k.keep_remark(window, cx),
            InputEvent::Escape => {
                let typed = k.project.as_ref().and_then(|p| p.talk.draft.as_ref()).is_some_and(|d| !d.1.read(cx).text().trim().is_empty());
                if typed && !k.sure.sure("comment") {
                    k.note("This comment is not kept yet.", Some("Press Enter to keep it, or Escape again to drop it.".into()), false, None);
                    return cx.notify();
                }
                if let Some(p) = &mut k.project {
                    p.talk.draft = None;
                }
                k.focus_middle(window, cx);
                cx.notify();
            }
            _ => k.sure.clear(),
        })
        .detach();
        window.focus(&input.read(cx).focus.clone(), cx);
        if let Some(p) = &mut self.project {
            // A comment still being written is kept, not written over by the next one.
            if let Some((old, was)) = p.talk.draft.take() {
                keep_unsent(&mut p.talk.remarks, old, was.read(cx).text());
            }
            p.talk.draft = Some((r, input));
        }
        cx.notify();
    }

    fn keep_remark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let Some((mut r, input)) = p.talk.draft.take() else { return };
        r.text = input.read(cx).text().trim().to_string();
        if !r.text.is_empty() {
            p.talk.remarks.push(r);
        }
        self.focus_middle(window, cx);
        cx.notify();
    }

    /// Puts the comments in the agent's box. The person reads them there and presses Enter.
    pub fn send_remarks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        let text = letter(&p.talk.remarks);
        let n = p.talk.remarks.len();
        let name = self.agent(cx).name;
        // The comments are dropped only when the agent has them. Without the program, or before the folder is trusted, they stay.
        if !self.give_agent(&text, window, cx) {
            self.say(format!("The {n} {} stay here: {name} did not take {}. Start it, then give them again.", if n == 1 { "comment" } else { "comments" }, if n == 1 { "it" } else { "them" }), false);
            return cx.notify();
        }
        if let Some(p) = &mut self.project {
            p.talk.remarks.clear();
        }
        self.say(format!("{n} {} given to {name}. If they are in its box, press Enter there.", if n == 1 { "comment was" } else { "comments were" }), true);
        cx.notify();
    }

    /// The comments that wait, and the one being written, under the code.
    pub fn remark_bar(&self, p: &Project, cx: &Context<Self>) -> Option<Div> {
        let t = &self.theme;
        if p.talk.draft.is_none() && p.talk.remarks.is_empty() {
            return None;
        }
        let place = |s: &str| div().flex_none().max_w(px(260.)).truncate().font_family(t.font_mono).text_size(px(12.)).text_color(c(t.ink_3)).child(s.to_string());
        Some(
            div().flex().flex_col().flex_none().p_2().gap_1()
                .children(p.talk.remarks.iter().enumerate().map(|(i, r)| {
                    div().flex().flex_none().items_center().gap_2().px_2().min_h(px(28.)).rounded_md().hover(|h| h.bg(c(t.surface_hover)))
                        .child(icon("message-square", 14., c(t.action)))
                        .child(place(&r.place))
                        .child(div().flex_1().min_w_0().truncate().child(r.text.clone()))
                        .child(icon_button(t, ("remark-x", i), "x", "Take it away", false, cx.listener(move |k, _, _, cx| {
                            if let Some(p) = &mut k.project {
                                p.talk.remarks.remove(i);
                            }
                            cx.notify();
                        })).debug_selector(move || format!("remark-x {i}")))
                }))
                .when_some(p.talk.draft.as_ref(), |d, (r, input)| {
                    d.child(
                        div().flex().flex_none().items_center().gap_2().px_2()
                            .child(place(&r.place))
                            .child(div().flex_1().min_w_0().h(px(30.)).px_2().flex().items_center().rounded_full().bg(c(t.action_soft)).child(input.clone()))
                            .child(button(t, "remark-keep", "Add", Some("plus"), Kind::Quiet, cx.listener(|k, _, w, cx| k.keep_remark(w, cx))).debug_selector(|| "remark-keep".into())),
                    )
                })
                .when(p.talk.draft.is_none(), |d| {
                    let n = p.talk.remarks.len();
                    d.child(div().flex().flex_none().items_center().justify_end().gap_2().child(div().text_size(px(12.)).text_color(c(t.ink_3)).child("They go into the agent's box. You press Enter there.")).child(button(t, "remark-send", if n == 1 { format!("Give it to {}", self.agent(cx).name) } else { format!("Give all {n} to {}", self.agent(cx).name) }, Some("sparkles"), Kind::Primary, cx.listener(|k, _, w, cx| k.send_remarks(w, cx))).debug_selector(|| "remark-send".into())))
                }),
        )
    }
}

/// The picked lines of an editor, or the one the cursor is on.
fn picked(e: &Editor, rel: &str) -> Remark {
    let s = e.buffer.primary();
    let (a, mut z) = (s.start().line, s.end().line);
    if z > a && s.end().col == 0 {
        z -= 1; // The end is at the start of a line that is not in it.
    }
    let quote = (a..=z.min(a + 20)).map(|l| e.buffer.line(l).trim_end().to_string()).collect::<Vec<_>>().join("\n");
    Remark { place: if a == z { format!("{rel}:{}", a + 1) } else { format!("{rel}:{}-{}", a + 1, z + 1) }, quote, text: String::new() }
}

/// What a person asked, set apart from all that came of it.
fn asked(t: &Theme, text: &str) -> Div {
    div().flex_none().px_3().py_2().rounded_lg().bg(c(t.action_soft)).line_height(relative(1.5)).children(text.lines().map(|l| div().min_h(px(8.)).child(l.to_string())))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_comment_being_written_is_kept_when_another_begins() {
        let r = |t: &str| super::Remark { place: "a.c:3".into(), quote: String::new(), text: t.into() };
        let mut all = vec![];
        super::keep_unsent(&mut all, r(""), "  ");
        assert!(all.is_empty(), "nothing typed, nothing to keep");
        super::keep_unsent(&mut all, r(""), " why this pin? ");
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].text, "why this pin?");
    }

    use super::*;

    #[test]
    fn comments_become_one_message_with_their_lines() {
        let r = |place: &str, quote: &str, text: &str| Remark { place: place.into(), quote: quote.into(), text: text.into() };
        let s = letter(&[r("a.c:3", "int n = 0;", "Start at ten"), r("b.c:1-2", "x\ny", "Why two?")]);
        assert_eq!(s, "Please look at my comments on these lines:\n\n1. a.c:3\n> int n = 0;\nStart at ten\n\n2. b.c:1-2\n> x\n> y\nWhy two?\n");
        assert_eq!(first_words("a\n  b c", 10), "a b c");
        assert_eq!(first_words("abcdefgh", 5), "abcd…");
    }
}
