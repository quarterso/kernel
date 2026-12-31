//! The first page of a project: what it is, what to run, what is going on, and where to go on working.

use gpui::{AnyElement, App, ClickEvent, Context, Div, FontWeight, Role, SharedString, Stateful, Window, canvas, div, fill, point, prelude::*, px, relative, size};
use kernel::overview::Block;
use quarter_compat::TaskGroup;
use quarter_kit::FollowsFocus;
use quarter_kit::{Kind, button, c, file_icon, icon, small_title};
use quarter_shell::theme::Theme;

use crate::state::{Kernel, Project, Tab};
use crate::told::{app_icon, upper};
use crate::when;
use crate::workspace::Below;

/// Weeks in the picture of commits.
pub const WEEKS: usize = 26;
pub const TINTS: [&str; 8] = quarter_kit::palette::SERIES;

/// The last half year, a square for each day: the more commits, the stronger its blue.
pub fn calendar(t: &Theme, times: &[i64], cell: f32) -> Stateful<Div> {
    let days = when::calendar(times, WEEKS);
    let most = days.iter().flatten().flatten().copied().max().unwrap_or(0).max(1);
    let (on, off) = (c(t.action), c(t.line));
    let step = cell + 2.5;
    div().id("calendar").flex_none().w(px(WEEKS as f32 * step)).h(px(7. * step)).role(Role::Image).aria_label(SharedString::from(format!("{} commits in the last {WEEKS} weeks", times.len()))).child(
        canvas(
            |_, _, _| (),
            move |b, (), w, _| {
                for (x, week) in days.iter().enumerate() {
                    for (y, n) in week.iter().enumerate().filter_map(|(y, n)| Some((y, (*n)?))) {
                        let at = point(b.left() + px(x as f32 * step), b.top() + px(y as f32 * step));
                        let ink = if n == 0 { off } else { on.opacity(0.28 + 0.72 * (f32::from(n) / f32::from(most)).sqrt()) };
                        w.paint_quad(fill(gpui::Bounds::new(at, size(px(cell), px(cell))), ink).corner_radii(px(2.)));
                    }
                }
            },
        )
        .size_full(),
    )
}

/// A box of the page with a title, what stands beside it, and its rows.
fn part(t: &Theme, title: &str, beside: impl Into<SharedString>, rows: Vec<AnyElement>) -> Div {
    div().flex().flex_col().flex_none().rounded_lg().overflow_hidden()
        .child(
            div().flex().items_center().justify_between().gap_2().h(px(30.)).px_3().bg(c(t.surface_sunken))
                .child(div().flex_none().child(small_title(t, title.to_string())))
                .child(div().min_w_0().truncate().text_size(px(11.)).text_color(c(t.ink_3)).child(beside.into())),
        )
        .child(div().flex().flex_col().p_1().children(rows))
}

fn row(t: &Theme, id: (&'static str, usize), name: &str, ink: gpui::Hsla, title: String, beside: String, on: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let hover = c(t.surface_hover);
    quarter_kit::reach(t, div().id(id)).role(Role::Button).aria_label(SharedString::from(title.clone())).flex().flex_none().items_center().gap_2().h(px(26.)).px_2().rounded_md().cursor_pointer().hover(move |h| h.bg(hover))
        .child(icon(name, 14., ink))
        .child(div().flex_1().min_w_0().truncate().child(title))
        .child(div().flex_none().max_w(px(130.)).truncate().text_size(px(11.)).text_color(c(t.ink_3)).child(beside))
        .on_click(on)
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Kernel {
    pub fn overview(&self, p: &Project, window: &Window, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let look = self.glances.get(&p.root);
        let o = p.overview.as_deref();
        let wide = f32::from(window.viewport_size().width) > 1180.;
        let main = self.main_task().and_then(|ix| Some((ix, self.tasks().get(ix)?.name.clone())));

        let head = div().flex().flex_none().items_center().gap_4()
            .child(
                div().flex().flex_col().flex_1().min_w_0().gap_1()
                    .child(div().text_size(px(22.)).line_height(relative(1.15)).font_weight(FontWeight::SEMIBOLD).truncate().child(p.name.clone()))
                    .child(div().truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(p.root.display().to_string()))
                    .children(look.filter(|g| !g.languages.is_empty()).map(|g| {
                        div().flex().items_center().gap_3().text_size(px(11.5)).text_color(c(t.ink_2))
                            .child(div().flex().flex_none().w(px(150.)).h(px(6.)).rounded_full().overflow_hidden().bg(c(t.line)).children(g.languages.iter().zip(TINTS).map(|((_, n), x)| div().h_full().w(relative(f32::from(*n) / 100.)).bg(c(x)))))
                            .children(g.languages.iter().zip(TINTS).map(|((n, share), x)| div().flex().flex_none().items_center().gap_1().child(div().size(px(7.)).rounded_full().bg(c(x))).child(format!("{n} {share}%"))))
                    })),
            )
            .when(wide, |d| d.children(look.map(|g| calendar(t, &g.pulse, 7.5))));

        // A board's project has one main button: upload and watch. Its other tasks stay a press away, quietly.
        let board = self.can_upload();
        // Firmware for a chip can also run in QEMU. Any project has it in the Run menu.
        let chip = board || p.size.presets.as_ref().is_some_and(|l| l.elf.is_some() && l.presets.iter().any(|x| x.cross));
        let does = div().flex().flex_none().flex_wrap().gap_2()
            .when(board, |d| d.child(button(t, "ov-upload", if self.uploading() { "Uploading…" } else { "Upload and watch" }, Some("arrow-up-from-dot"), Kind::Primary, cx.listener(|k, _, _, cx| k.upload_and_watch(cx)))))
            .when(chip, |d| d.child(button(t, "ov-emulate", "Run with no board", Some("cpu"), Kind::Quiet, cx.listener(|k, _, _, cx| k.ask_emulator(cx)))))
            .children(main.map(|(ix, name)| button(t, "ov-run", name, Some("play"), if board { Kind::Quiet } else { Kind::Primary }, cx.listener(move |k, _, w, cx| k.start_task(ix, w, cx)))))
            .child(button(t, "ov-agent", self.agent(cx).name, Some("sparkles"), Kind::Quiet, cx.listener(|k, _, w, cx| k.start_agent(w, cx))))
            .when(o.is_some_and(|o| !o.iocs.is_empty()), |d| d.child(button(t, "ov-pins", "Pins and clocks", Some("sliders"), Kind::Quiet, cx.listener(|k, _, _, cx| k.open_pins(None, cx))).debug_selector(|| "ov-pins".into())))
            .child(button(t, "ov-review", "Review two versions…", Some("columns-2"), Kind::Quiet, cx.listener(|k, _, _, cx| k.open_release(None, cx))))
            .child(button(t, "ov-take", "Take checkpoint", Some("checkpoint"), Kind::Quiet, cx.listener(|k, _, _, cx| k.take_checkpoint(cx))))
            .child(button(t, "ov-term", "Terminal", Some("terminal"), Kind::Quiet, cx.listener(|k, _, w, cx| k.new_terminal(w, cx))))
            .when(self.is_c(), |d| d.child(button(t, "ov-memory", "Check memory", Some("shield-check"), Kind::Quiet, cx.listener(|k, _, _, cx| k.check_memory(cx)))));

        // Four numbers that say how things stand, each a way to the place it is about.
        let g = p.around.git.as_ref();
        let changed = g.map_or(0, |g| g.files.len());
        let (added, removed) = g.map_or((0, 0), |g| g.files.iter().fold((0, 0), |(a, r), f| (a + f.added as usize, r + f.removed as usize)));
        let points: usize = p.raw.as_ref().map_or(0, |r| r.sessions.iter().map(|s| s.checkpoints.len()).sum());
        let (errors, warnings) = (p.servers.count(quarter_lsp::Severity::Error), p.servers.count(quarter_lsp::Severity::Warning));
        let week = look.map_or(0, |g| when::within(&g.pulse, 7));
        let tile = |id: &'static str, n: String, name: &'static str, more: String, ink: &'static str, command: &'static str| {
            quarter_kit::reach(t, div().id(id)).role(Role::Button).aria_label(SharedString::from(format!("{name}: {n}"))).flex().flex_col().flex_1().min_w_0().px_3().py_2().rounded_lg().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                .child(div().flex().items_baseline().gap_1p5().child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(c(ink)).child(n)).child(div().min_w_0().truncate().text_color(c(t.ink_2)).child(name)))
                .child(div().truncate().text_size(px(11.5)).text_color(c(t.ink_3)).child(more))
                .on_click(cx.listener(move |k, _, w, cx| k.run_command(command, w, cx)))
        };
        let tiles = div().flex().flex_none().gap_2()
            .child(tile("ov-changed", changed.to_string(), if changed == 1 { "changed file" } else { "changed files" }, if changed == 0 { "Same as the last commit".into() } else { format!("+{added}  -{removed} since the last commit") }, if changed > 0 { t.changed_ink } else { t.ink }, "view.git"))
            .child(tile("ov-points", points.to_string(), if points == 1 { "checkpoint" } else { "checkpoints" }, if p.connected { "One after every Claude Code turn".into() } else { "Go back to any of them".into() }, t.ink, "view.changes"))
            .child(tile("ov-problems", (errors + warnings).to_string(), if errors + warnings == 1 { "problem" } else { "problems" }, if errors + warnings > 0 { format!("{}, {}", count(errors, "error", "errors"), count(warnings, "warning", "warnings")) } else if p.servers.names().is_empty() { "Open a file to look for some".into() } else { format!("{} sees none", p.servers.names().join(", ")) }, if errors > 0 { t.removed_ink } else { t.ink }, "view.problems"))
            .child(tile("ov-week", week.to_string(), if week == 1 { "commit this week" } else { "commits this week" }, g.map(|g| if g.upstream.is_none() { "Only on this computer".to_string() } else if g.ahead + g.behind == 0 { "Same as the remote".into() } else { format!("{} to push, {} to pull", g.ahead, g.behind) }).unwrap_or_default(), t.ink, "view.history"));

        let readme: AnyElement = match o.map(|o| &o.readme) {
            Some(Some((file, blocks))) => {
                let path = p.root.join(file);
                div().flex().flex_col().flex_none().rounded_lg()
                    .child(div().flex().items_center().gap_2().h(px(30.)).px_3().bg(c(t.surface_sunken)).rounded_t_lg().child(icon("book-open", 14., c(t.ink_3))).child(div().flex_1().child(small_title(t, file.clone())))
                        .child(quarter_kit::reach(t, div().id("ov-readme")).role(Role::Button).aria_label("Edit the README").px_1p5().rounded_md().cursor_pointer().text_size(px(12.)).text_color(c(t.action)).hover(|h| h.bg(c(t.surface_hover))).child("Edit").on_click(cx.listener(move |k, _, w, cx| k.open_file(&path, w, cx)))))
                    .child(div().flex().flex_col().gap_2().px_5().py_4().children(blocks.iter().take(160).map(|b| page(t, b))))
                    .into_any_element()
            }
            Some(None) => div().p_3().rounded_lg().text_color(c(t.ink_2)).child("This project has no README yet. Two lines on what it does and how to build it help everyone, agents too.").into_any_element(),
            None => div().p_3().text_color(c(t.ink_3)).child("Reading the project…").into_any_element(),
        };

        let tasks: Vec<AnyElement> = self.tasks().iter().enumerate().take(9).map(|(ix, x)| {
            let (name, word) = match x.group {
                TaskGroup::Build => ("hammer", "build"),
                TaskGroup::Test => ("flask-conical", "test"),
                TaskGroup::Run => ("play", "run"),
                _ => ("terminal", ""),
            };
            row(t, ("ov-task", ix), name, c(t.action), x.name.clone(), word.into(), cx.listener(move |k, _, w, cx| k.run_task(ix, w, cx))).into_any_element()
        }).collect();
        let commits: Vec<AnyElement> = p.around.commits.iter().enumerate().take(7).map(|(i, x)| {
            row(t, ("ov-commit", i), "git-commit-horizontal", c(TINTS[x.lane % TINTS.len()]), x.subject.clone(), when::label(&x.when), cx.listener(|k, _, _, cx| {
                k.below = Some(Below::History);
                cx.notify();
            })).into_any_element()
        }).collect();
        let lately: Vec<AnyElement> = o.into_iter().flat_map(|o| o.lately.iter().enumerate().take(8)).map(|(i, (f, ms))| {
            let (name, ink) = file_icon(t, f);
            let path = p.root.join(f);
            row(t, ("ov-late", i), name, ink, f.clone(), when::ago_ms(*ms), cx.listener(move |k, _, w, cx| k.open_file(&path, w, cx))).into_any_element()
        }).collect();
        let notes: Vec<AnyElement> = o.into_iter().flat_map(|o| o.notes.iter().enumerate().take(8)).map(|(i, n)| {
            let (path, line) = (p.root.join(&n.path), n.line as usize);
            let file = n.path.rsplit('/').next().unwrap_or_default();
            row(t, ("ov-note", i), "list-todo", c(t.changed_ink), n.text.clone(), format!("{file}:{line}"), cx.listener(move |k, _, w, cx| k.open_file_at(&path, Some(line), 1, w, cx))).into_any_element()
        }).collect();
        let known: Vec<AnyElement> = o.into_iter().flat_map(|o| o.known.iter().enumerate().take(8)).map(|(i, (f, kind))| {
            let path = p.root.join(f);
            row(t, ("ov-known", i), app_icon(kind.app()), c(self.app_look(kind.app()).accent), f.clone(), upper(kind.name()), cx.listener(move |k, _, w, cx| k.open_file(&path, w, cx))).into_any_element()
        }).collect();
        let past: Vec<AnyElement> = p.around.past.iter().enumerate().take(5).map(|(i, s)| {
            let path = s.path.clone();
            row(t, ("ov-past", i), "message-square", c(t.action), s.title.clone(), when::ago_ms(s.last), cx.listener(move |k, _, w, cx| k.open_talk(&path, None, w, cx))).into_any_element()
        }).collect();
        let total = |n: usize, shown: usize| if n > shown { format!("{shown} of {n}") } else { String::new() };

        let side = div().flex().flex_col().flex_none().w(relative(0.42)).gap_3()
            .when(!tasks.is_empty(), |d| d.child(part(t, "Run", total(self.tasks().len(), 9), tasks)))
            .when(!lately.is_empty(), |d| d.child(part(t, "Worked on lately", count(o.map_or(0, |o| o.files), "file in all", "files in all"), lately)))
            .when(!known.is_empty(), |d| d.child(part(t, "Files other Quarter apps know", "changes are told in their words", known)))
            .when(!notes.is_empty(), |d| d.child(part(t, "Notes left in the code", total(o.map_or(0, |o| o.notes.len()), 8), notes)))
            .when(!commits.is_empty(), |d| d.child(part(t, "Commits", p.branch.clone().unwrap_or_default(), commits)))
            .when(!past.is_empty(), |d| d.child(part(t, "Earlier sessions with an agent", "", past)));

        div().id("overview").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().follows_focus().p_5().gap_4()
            .child(head)
            .child(does)
            .children(self.env_row(cx))
            .children(self.flash_card(p, cx))
            .children(self.emulator_card(p, cx))
            .children(self.size_card(p, cx))
            .child(tiles)
            .child(div().flex().flex_none().items_start().gap_3().child(div().flex_1().min_w_0().child(readme)).child(side))
            .into_any_element()
    }

    pub fn show_overview(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.project {
            p.tab = Tab::Overview;
        }
        cx.notify();
    }
}

pub fn page(t: &Theme, b: &Block) -> AnyElement {
    match b {
        Block::Title(n, s) => div().when(*n > 1, |d| d.pt_2()).text_size(px(match n { 1 => 19., 2 => 16., _ => 14. })).font_weight(FontWeight::SEMIBOLD).child(s.clone()).into_any_element(),
        Block::Text(s) => div().text_color(c(t.ink_2)).line_height(relative(1.5)).child(s.clone()).into_any_element(),
        Block::Item(sign, s) => div().flex().gap_2().text_color(c(t.ink_2)).line_height(relative(1.45)).child(div().flex_none().w(px(16.)).text_right().text_color(c(t.ink_3)).child(sign.clone())).child(div().flex_1().min_w_0().child(s.clone())).into_any_element(),
        Block::Code(s) => div().px_3().py_2().rounded_md().bg(c(t.surface_sunken)).font_family(t.font_mono).text_size(px(12.)).children(s.lines().take(60).map(|l| div().min_h(px(17.)).truncate().child(l.to_string()))).into_any_element(),
    }
}
