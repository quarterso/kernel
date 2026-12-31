//! How the window looks: a tool strip, a side panel, tabs, the changes view, activity and a status bar.

use std::ops::Range;

use gpui::{
    AnyElement, Context, Div, FontWeight, ListHorizontalSizingBehavior, MouseButton, MouseMoveEvent, Role,
    SharedString, Stateful, Window, div, prelude::*, px, relative, uniform_list,
};
use kernel::fileops::{self, Job};
use kernel::sessions::{FileRow, FileState, PlanStepRow, PutBackPlanView};
use kernel::undo::{CheckpointKind, Session};
use kernel::vault::{Change, Difference};
use quarter_compat::TaskGroup;
use quarter_lsp::Severity;
use quarter_shell::theme::Theme;

use quarter_kit::FollowsFocus;
use quarter_kit::dock::{self, GRIP, Place};
use quarter_kit::everywhere::{self, Item, Kind as What};
use quarter_kit::pieces::Event;
use quarter_kit::tabs;
use quarter_kit::{
    Kind, Tip, appear, busy, button, pop, c, control, file_icon, icon, icon_button, message, scale, scrollbar, small_title, title_bar,
};

use crate::diff::{NUMBER, diff_row};
use crate::state::{Dialog, FileView, Kernel, Pick, Preview, Problem, Project, Side, Span, Tab, checkpoint_title};
use crate::panels::{mark_color, mark_icon};
use crate::workspace::{Below, Edge, Found};
use crate::{Run, when};

const ROW: f32 = scale::ROW;
/// Under this width the title bar has the search box as a sign only.
const WIDE: f32 = 1100.;

/// Where the cursor is and how the file is written, for the status bar. The encoding is the one that a save writes.
fn place_words(e: &crate::editor::Editor) -> String {
    let (at, i) = (e.cursor(), e.buffer.indent);
    let col = e.buffer.line(at.line)[..at.col].chars().count() + 1;
    format!("Line {}, column {col}     {}     {}     {}     {}", at.line + 1, if i.tabs { "Tabs".to_string() } else { format!("{} spaces", i.width) }, e.encoding.name(), if e.buffer.is_crlf() { "CRLF" } else { "LF" }, e.language.name())
}

/// Whether a note is the one about trust, which is drawn as a bar.
fn waits_for_trust(n: &crate::state::Notice) -> bool {
    n.back.is_none() && n.get.is_none() && n.text.starts_with(kernel::trust::ASK)
}

/// The mark, its colours and what it means, for a file's state.
fn mark(t: &Theme, s: &FileState) -> (&'static str, &'static str, &'static str) {
    match s {
        FileState::Added => ("plus", t.added_ink, t.added_bg),
        FileState::Deleted => ("minus", t.removed_ink, t.removed_bg),
        FileState::Modified | FileState::TypeChanged | FileState::Other => ("dot", t.changed_ink, t.changed_bg),
        FileState::Permissions | FileState::Ignored { .. } | FileState::NotCovered { .. } => ("lock", t.refused_ink, t.refused_bg),
    }
}

fn badge(name: &'static str, ink: &str, bg: &str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(18.))
        .rounded(px(5.))
        .bg(c(bg))
        .child(icon(name, 12., c(ink)))
}

fn split(path: &str) -> (String, String) {
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some((d, n)) => (n.to_string(), d.to_string()),
        None => (path.to_string(), String::new()),
    }
}

impl Kernel {
    /// "Files  Ctrl+Shift+E": a tip with the key this person has for the command.
    fn tip(&self, text: &str, id: &str) -> String {
        match self.key_for(id) {
            k if k.is_empty() => text.to_string(),
            k => format!("{text}   {k}"),
        }
    }

    fn strip(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let go = |id: &'static str, name: &'static str, text: &str, on: bool| icon_button(t, id, name, self.tip(text, id), on, cx.listener(move |k, _, w, cx| k.run_command(id, w, cx))).debug_selector(move || id.to_string());
        let changes = self.project.as_ref().is_some_and(|p| p.tab == Tab::Changes);
        // Tools that open at the left are at the top; the ones that open below are at the bottom.
        let (top, bottom) = match self.project.is_some() {
            true => (
                vec![
                    go("view.files", "folder", "Files", self.side == Some(Side::Files)),
                    go("search.files", "search", "Search in all files", self.side == Some(Side::Search)),
                    go("view.git", "git-branch", "Git", self.side == Some(Side::Git)),
                    go("view.changes", "history", "What the agent changed", changes),
                ],
                vec![
                    go("view.terminal", "terminal", "Terminal", matches!(self.below, Some(Below::Term(_)))),
                    go("view.tests", "flask-conical", "Tests", self.below == Some(Below::Tests)),
                    go("view.problems", "circle-x", "Problems", self.below == Some(Below::Problems)),
                    // The debugger, the commit graph and the containers are one press away in the list of commands.
                    icon_button(t, "more-tools", "ellipsis", "More tools: Debugger, Commit graph, Containers", matches!(self.below, Some(Below::Debug | Below::History | Below::Services)), cx.listener(|k, _, w, cx| k.open_finder(">", w, cx))),
                    // Settings at the foot of the rail, once, as in every app. Not in the title bar.
                    icon_button(t, "rail-settings", "settings", self.tip("Settings", "app.settings"), false, cx.listener(|k, _, _, cx| k.open_settings("look", cx))),
                ],
            ),
            false => (vec![], vec![]),
        };
        dock::strip(t, Place::Left, top.into_iter().map(IntoElement::into_any_element), bottom.into_iter().map(IntoElement::into_any_element))
    }

    /// What the Kernel mark at the top left does: it goes back to Start.
    fn home(&self, cx: &Context<Self>) -> Box<dyn Fn(&mut Window, &mut gpui::App)> {
        let me = cx.entity().downgrade();
        Box::new(move |_, cx| _ = me.update(cx, |k, cx| k.go_start(cx)))
    }

    /// The title bar of an open project. In a narrow window the search box is only its sign and the branch is left
    /// out, so nothing lies over the menus.
    fn top_bar(&self, p: &Project, room: f32, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let task = self.main_task().and_then(|ix| self.tasks().get(ix).map(|x| (ix, x.name.clone())));
        let part = |d: Stateful<Div>| quarter_kit::reach(t, d).flex().flex_none().items_center().h_full().gap_1p5().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)));
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(quarter_kit::titlebar::lead_home(t, "kernel", p.name.clone(), self.menus.clone(), Some(self.home(cx))))
                    .when_some(p.branch.clone().filter(|_| room >= WIDE), |d, b| d.child(div().flex().min_w_0().items_center().gap_1().text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(icon("git-branch", 14., c(t.ink_3))).child(div().truncate().child(b)))),
            )
            .child(div().flex_1().min_w_0())
            .child(
                control(div(), cx)
                    .id("find-anything")
                    .role(Role::Button)
                    .aria_label("Search everywhere")
                    .flex()
                    .min_w(px(scale::FORM_ROW))
                    .items_center()
                    .gap_2()
                    .when(room >= WIDE, |d| d.w(px(320.)).px_3())
                    .when(room < WIDE, |d| d.w(px(scale::FORM_ROW)).justify_center())
                    .h(px(scale::FORM_ROW))
                    .rounded_full()
                    .bg(c(quarter_kit::tokens::colour(t, "fill")))
                    .cursor_pointer()
                    .hover(|h| h.bg(c(quarter_kit::tokens::colour(t, "fill_hover"))))
                    .text_color(c(t.ink_3))
                    .child(icon("search", 15., c(t.ink_3)))
                    .when(room >= WIDE, |d| d.child(div().flex_1().truncate().child("Search everywhere")).child(div().flex_none().px(px(6.)).rounded(px(6.)).bg(c(quarter_kit::tokens::colour(t, "pill"))).text_size(px(scale::NOTE)).child("Shift Shift")))
                    .on_click(cx.listener(|k, _, w, cx| k.open_finder("", w, cx))),
            )
            .child(div().flex_1().min_w_0())
            .child(
                div().flex().flex_none().items_center().justify_end().gap_2()
                    .when_some(task, |d, (ix, name)| {
                        d.child(
                            control(div(), cx).flex().flex_none().h(px(32.)).rounded_full().bg(c(quarter_kit::tokens::colour(t, "fill"))).overflow_hidden()
                                .child(part(div().id("run")).role(Role::Button).aria_label("Run").px_2p5().child(icon("play", 14., c(t.added_edge))).child(div().max_w(px(150.)).truncate().font_weight(FontWeight::MEDIUM).text_size(px(scale::BODY)).child(name)).on_click(cx.listener(move |k, _, w, cx| k.start_task(ix, w, cx))))
                                .child(part(div().id("run-more")).role(Role::Button).aria_label("All tasks").px_1p5().child(icon("chevron-down", 14., c(t.ink_3))).on_click(cx.listener(|k, _, _, cx| {
                                    k.menu = if k.menu.is_some() { None } else { Some(()) };
                                    cx.notify();
                                }))),
                        )
                    })
                    .child(control(icon_button(t, "view.agent", "sparkles", self.tip(self.agent(cx).name, "view.agent"), self.right_open, cx.listener(|k, _, w, cx| k.toggle_agent(w, cx))), cx))
                    .child(div().w(px(6.))),
            )
    }

    fn task_menu(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        self.menu?;
        let t = &self.theme;
        let mut rows = vec![];
        for (group, title) in [(TaskGroup::Run, "Run"), (TaskGroup::Build, "Build"), (TaskGroup::Test, "Test"), (TaskGroup::Other, "Other")] {
            let of: Vec<_> = self.tasks().iter().enumerate().filter(|(_, x)| x.group == group).collect();
            if !of.is_empty() {
                rows.push(div().px_2().pt_2().pb_1().child(small_title(t, title)).into_any_element());
            }
            rows.extend(of.into_iter().map(|(ix, x)| {
                quarter_kit::reach(t, div()
                    .id(("task", ix)))
                    .role(Role::Button)
                    .aria_label(SharedString::from(x.name.clone()))
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(32.))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|h| h.bg(c(t.surface_hover)))
                    .child(div().flex_none().max_w(px(180.)).truncate().child(x.name.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_right().font_family(t.font_mono).text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child(x.command.clone()))
                    .on_click(cx.listener(move |k, _, w, cx| k.run_task(ix, w, cx)))
                    .into_any_element()
            }));
        }
        Some(
            div().id("menu-back").when(self.dialog.is_none(), |d| d.track_focus(&self.over_focus)).absolute().inset_0().occlude().on_click(cx.listener(|k, _, _, cx| k.dismiss(cx))).child(
                div().id("menu").absolute().top(px(46.)).right(px(56.)).w(px(400.)).max_h(px(460.)).overflow_y_scroll().follows_focus().p_2().rounded_xl().shadow(quarter_kit::look::float_shadow(t)).bg(c(t.surface_overlay)).children(rows),
            ),
        )
    }

    // ---------- side panel

    fn side_panel(&self, p: &Project, side: Side, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let head = match side {
            Side::Files => dock::head(t, "Files", [
                icon_button(t, "new-file", "plus", "New file", false, cx.listener(|k, _, w, cx| if let Some(f) = k.here_folder() { k.ask_file_job(Job::NewFile(f), w, cx) })).debug_selector(|| "new-file".into()).into_any_element(),
                icon_button(t, "new-folder", "folder-plus", "New folder", false, cx.listener(|k, _, w, cx| if let Some(f) = k.here_folder() { k.ask_file_job(Job::NewFolder(f), w, cx) })).debug_selector(|| "new-folder".into()).into_any_element(),
                icon_button(t, "refresh", "refresh-cw", self.tip("Refresh", "view.refresh"), false, cx.listener(|k, _, _, cx| {
                    k.refresh(cx);
                    k.read_git(true, cx);
                })).into_any_element(),
            ]),
            Side::Search => div().flex().flex_col().flex_none().child(dock::head(t, "Search", [])).child(self.search_head(cx)),
            Side::Git => dock::head(t, "Git", [icon_button(t, "git-refresh", "refresh-cw", "Ask again", false, cx.listener(|k, _, _, cx| {
                k.read_git(true, cx);
                k.read_online(cx);
                k.read_jira(cx);
            })).into_any_element()]),
        };
        dock::panel(t).rounded(px(quarter_kit::tokens::tokens().radius_tile + 2.)).flex_none().w(px(self.sizes.left)).h_full().child(head).child(match side {
            Side::Files => self.files(p, cx),
            Side::Search => self.hits(cx),
            Side::Git => self.git_panel(p, cx),
        })
        .when(side == Side::Files && self.editor().is_some(), |d| d.child(self.grip(Edge::Outline, cx)).children(self.outline(cx)))
    }

    fn search_head(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let Some(s) = &self.search else { return div() };
        let flag = |id: &'static str, text: &'static str, tip: &'static str, on: bool| {
            quarter_kit::reach(t, div().id(id)).role(Role::Button).aria_label(tip).flex().flex_none().items_center().justify_center().min_w(px(24.)).h(px(24.)).px_1().rounded_full().cursor_pointer().font_family(t.font_mono).text_size(px(scale::LABEL)).text_color(c(if on { t.action } else { t.ink_3 })).when(on, |d| d.bg(c(t.surface_selected))).hover(|h| h.bg(c(t.surface_hover))).child(text)
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_1p5()
            .p_2()
            .child(
                quarter_kit::pieces::search_pill(t, div().flex().items_center().gap_1().w_full().child(div().flex_1().min_w_0().child(s.input.clone()))
                    .child(flag("search-case", "Aa", "Match case", s.case).on_click(cx.listener(|k, _, _, cx| {
                        if let Some(s) = &mut k.search {
                            s.case = !s.case;
                        }
                        k.search_now(cx);
                    })))
                    .child(flag("search-regex", ".*", "Pattern", s.regex).on_click(cx.listener(|k, _, _, cx| {
                        if let Some(s) = &mut k.search {
                            s.regex = !s.regex;
                        }
                        k.search_now(cx);
                    })))
                    .child(flag("search-repos", "All", "Search every repository in the folder around this one", s.wide).on_click(cx.listener(|k, _, _, cx| k.search_wide(cx))))),
            )
            .child(div().px_1().text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child(s.state.clone()))
    }

    fn hits(&self, cx: &Context<Self>) -> AnyElement {
        let n = self.search.as_ref().map(|s| s.hits.len()).unwrap_or(0);
        uniform_list(
            "hits",
            n,
            cx.processor(|k, range: Range<usize>, _, cx| {
                let t = k.theme.clone();
                let Some(s) = &k.search else { return vec![] };
                range
                    .filter_map(|ix| {
                        let h = s.hits.get(ix)?;
                        let (name, _) = split(&h.path);
                        // A hit in another repository says which, from the folder around this project.
                        let far = std::path::Path::new(&h.path).is_absolute();
                        let name = match (far, k.project.as_ref().and_then(|p| p.root.parent())) {
                            (true, Some(folder)) => std::path::Path::new(&h.path).strip_prefix(folder).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or(name),
                            _ => name,
                        };
                        let (path, line, col, hover) = (h.path.clone(), h.line, h.col, c(t.surface_hover));
                        let new_file = ix == 0 || s.hits[ix - 1].path != h.path;
                        let shown = format!("hit {path}:{line}");
                        Some(
                            div().px_2().w_full().child(
                                quarter_kit::reach(&t, div()
                                    .id(ix))
                                    .debug_selector(move || shown.clone())
                                    .role(Role::ListItem)
                                    .aria_label(SharedString::from(format!("{path} line {line}")))
                                    .flex()
                                    .flex_col()
                                    .justify_center()
                                    .h(px(40.))
                                    .px_2()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .hover(move |h| h.bg(hover))
                                    .child(div().truncate().font_family(t.font_mono).text_size(px(scale::LABEL)).child(SharedString::from(h.line_text.trim_start().replace('\t', " "))))
                                    .child(div().truncate().text_size(px(scale::NOTE)).text_color(c(if new_file { t.ink_2 } else { t.ink_3 })).child(format!("{name}:{line}")))
                                    .on_click(cx.listener(move |k, _, w, cx| {
                                        let Some(root) = k.project.as_ref().map(|p| p.root.clone()) else { return };
                                        let full = root.join(&path);
                                        // Another repository opens in a window of its own, at the line.
                                        if far && !full.starts_with(&root) {
                                            k.open_file_in_new_window(&full, line as usize);
                                            return cx.notify();
                                        }
                                        k.open_file_at(&full, Some(line as usize), col, w, cx);
                                    })),
                            ),
                        )
                    })
                    .collect()
            }),
        )
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    // ---------- right side: the agent and its timeline

    fn right_panel(&self, p: &Project, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let live = p.agent.as_ref().filter(|a| a.read(cx).is_running()).is_some();
        let body = match &p.agent {
            Some(a) => a.clone().into_any_element(),
            None => self.agent_home(p, cx),
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(self.sizes.right))
            .h_full()
            .child(
                dock::panel(t)
                    .rounded_xl()
                    .flex_1()
                    .min_h_0()
                    .child(
                        dock::head(
                            t,
                            "Agent",
                            [
                                live.then(|| div().size(px(7.)).mr_1().rounded_full().bg(c(t.added_edge)).into_any_element()),
                                (p.agent.is_some() && !live).then(|| icon_button(t, "agent-again", "refresh-cw", "Start again", false, cx.listener(|k, _, w, cx| k.start_agent(w, cx))).into_any_element()),
                            ]
                            .into_iter()
                            .flatten(),
                        ),
                    )
                    .child(div().flex().flex_1().min_h_0().child(body)),
            )
            .child(self.grip(Edge::Timeline, cx))
            .child(
                dock::panel(t)
                    .rounded_xl()
                    .flex_none()
                    .h(px(self.sizes.timeline))
                    .child(dock::head(
                        t,
                        "Timeline",
                        [
                            (!p.connected && p.problem.is_none()).then(|| icon_button(t, "connect", "link", "Connect Claude Code's turns", false, cx.listener(|k, _, _, cx| k.show_connect(cx))).into_any_element()),
                            p.problem.is_none().then(|| icon_button(t, "take", "checkpoint", self.tip("Take a checkpoint", "checkpoint.take"), false, cx.listener(|k, _, _, cx| k.take_checkpoint(cx))).into_any_element()),
                        ]
                        .into_iter()
                        .flatten(),
                    ))
                    .child(self.sessions(p, cx)),
            )
    }

    // ---------- below

    fn below_panel(&self, p: &Project, which: Below, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let tab = |on: bool| div().flex().flex_none().items_center().gap_1p5().h(px(scale::ROW)).px_2().rounded_sm().cursor_pointer().text_size(px(scale::LABEL)).when(on, |d| d.bg(c(t.surface_selected)).text_color(c(t.action_soft_ink)).font_weight(FontWeight::MEDIUM)).when(!on, |d| d.text_color(c(t.ink_2)).hover(|h| h.bg(c(t.surface_hover))));
        let body = match which {
            Below::Term(ix) => p.terms.get(ix).map(|x| x.view.clone().into_any_element()),
            Below::Build => Some(self.build_panel(p, cx)),
            Below::Tests => Some(self.tests_panel(p, cx)),
            Below::Debug => Some(self.debug_panel(p, cx)),
            Below::Problems => Some(self.problems(p, cx)),
            Below::Why => Some(self.why_panel(p, cx)),
            Below::History => Some(self.history(p, cx)),
            Below::Services => Some(self.services(p, cx)),
            Below::Activity => Some(self.activity().into_any_element()),
        };
        dock::panel(t)
            .rounded_xl()
            .flex_none()
            .h(px(self.sizes.below))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .h(px(scale::TAB))
                    .px_1()
                    // Many terminals scroll in their own room, and do not push the other panels out of the window.
                    .child(div().id("term-tabs").flex().items_center().gap_1().min_w_0().overflow_x_scroll().children(p.terms.iter().enumerate().map(|(ix, x)| {
                        let v = x.view.read(cx);
                        let dot = match v.exited {
                            None => t.action,
                            Some(Some(0)) => t.added_edge,
                            Some(_) => t.removed_edge,
                        };
                        tab(which == Below::Term(ix))
                            .id(("term", ix))
                            .role(Role::Tab)
                            .aria_label(SharedString::from(x.task.clone().unwrap_or_else(|| "Terminal".into())))
                            .child(div().size(px(7.)).rounded_full().bg(c(dot)))
                            .child(div().max_w(px(160.)).truncate().child(x.task.clone().unwrap_or_else(|| "Terminal".into())))
                            .child(quarter_kit::reach(t, div().id(("term-close", ix))).role(Role::Button).aria_label("Close").rounded_sm().p_0p5().hover(|h| h.bg(c(t.surface_hover))).child(icon("x", 12., c(t.ink_3))).on_click(cx.listener(move |k, _, w, cx| {
                                cx.stop_propagation();
                                k.close_terminal(ix, w, cx);
                            })))
                            .on_click(cx.listener(move |k, _, w, cx| k.show_terminal(ix, w, cx)))
                    })))
                    .child(icon_button(t, "term-new", "plus", "New terminal", false, cx.listener(|k, _, w, cx| k.new_terminal(w, cx))))
                    .child(div().flex_1())
                    .when(self.is_c(), |d| d.child(tab(which == Below::Build).id("build-tab").role(Role::Tab).aria_label("Build").child("Build").on_click(cx.listener(|k, _, _, cx| {
                        k.below = Some(Below::Build);
                        cx.notify();
                    }))))
                    .children([(Below::Debug, "Debug", 0), (Below::Tests, "Tests", p.trials.standing_failed()), (Below::Problems, "Problems", p.servers.problems.values().flatten().filter(|d| d.severity != Severity::Hint).count()), (Below::Why, "Why", 0), (Below::History, "History", 0), (Below::Services, "Containers", p.around.containers.iter().flatten().map(|l| l.iter().filter(|x| x.running).count()).sum::<usize>()), (Below::Activity, "Activity", 0)].into_iter().map(|(b, name, n)| {
                        tab(which == b).id(name).role(Role::Tab).aria_label(name).child(name).when(n > 0, |d| d.child(div().px_1().rounded_full().bg(c(t.surface_hover)).text_size(px(scale::NOTE)).child(n.to_string()))).on_click(cx.listener(move |k, _, _, cx| {
                            k.below = Some(b);
                            if b == Below::Why {
                                k.read_line(cx);
                            }
                            cx.notify();
                        }))
                    }))
                    .child(icon_button(t, "below-close", "chevron-down", "Hide", false, cx.listener(|k, _, w, cx| {
                        k.below = None;
                        k.focus_middle(w, cx);
                        cx.notify();
                    }))),
            )
            .children(body)
    }

    fn problems(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let s = &p.servers;
        let mut rows: Vec<AnyElement> = vec![];
        for (path, items) in &s.problems {
            for d in items.iter().filter(|d| d.severity != Severity::Hint).take(300) {
                let (name, ink) = match d.severity {
                    Severity::Error => ("circle-x", t.removed_edge),
                    Severity::Warning => ("alert", t.changed_edge),
                    _ => ("info", t.action),
                };
                let (open, line, col) = (path.clone(), d.range.start.line as usize + 1, d.range.start.character as usize + 1);
                let file = p.relative(path).unwrap_or_else(|| path.display().to_string());
                rows.push(
                    quarter_kit::reach(t, div().id(("problem", rows.len()))).role(Role::ListItem).aria_label(SharedString::from(d.message.clone())).flex().flex_none().items_center().gap_2().min_h(px(28.)).px_2().rounded_md().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                        .child(icon(name, 15., c(ink)))
                        .child(div().flex_1().min_w_0().truncate().child(d.message.lines().next().unwrap_or_default().to_string()))
                        .child(div().flex_none().text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child(format!("{file}:{line}")))
                        .on_click(cx.listener(move |k, _, w, cx| k.open_file_at(&open, Some(line), col, w, cx)))
                        .into_any_element(),
                );
            }
        }
        if rows.is_empty() {
            if !s.failed.is_empty() {
                return div().flex().flex_col().p_2().gap_1p5().children(s.failed.iter().map(|(name, why)| {
                    div().flex().flex_none().items_center().gap_3().p_3().rounded_lg().bg(c(t.action_soft))
                        .child(icon("alert", 18., c(t.changed_edge)))
                        .child(div().flex().flex_col().flex_1().min_w_0().child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{name} is not running, so its files are not checked"))).child(div().text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(why.clone())))
                        .child(button(t, SharedString::from(format!("again {name}")), "Try again", None, Kind::Quiet, cx.listener(|k, _, _, cx| k.serve_again(cx))))
                })).into_any_element();
            }
            if !s.missing.is_empty() {
                return div().flex().flex_col().p_2().gap_1p5().children(s.missing.iter().map(|(l, (hint, get))| {
                    div().flex().flex_none().items_center().gap_3().p_3().rounded_lg().bg(c(t.action_soft))
                        .child(icon("braces", 18., c(t.action)))
                        .child(div().flex().flex_col().flex_1().min_w_0().child(div().font_weight(FontWeight::SEMIBOLD).child(format!("Errors and completion for {l}"))).child(div().truncate().text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(match get {
                            Some(g) => format!("They come from {}, which is not on this computer. This runs: {}", g.program, g.line),
                            None => format!("They come from a program that is not on this computer. {hint}"),
                        })))
                        .children(get.clone().map(|g| button(t, SharedString::from(format!("get {}", g.program)), "Get it", Some("download"), Kind::Primary, cx.listener(move |k, _, w, cx| k.get_it(&g, w, cx)))))
                })).into_any_element();
            }
            let text: String = if !s.starting().is_empty() {
                format!("{} is starting.", s.starting().join(", "))
            } else if s.names().is_empty() {
                "Open a file and its problems show here as you type.".into()
            } else {
                "No problems found.".into()
            };
            return div().p_4().text_color(c(t.ink_3)).child(text).into_any_element();
        }
        div().id("problems").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().follows_focus().p_1p5().children(rows).into_any_element()
    }

    /// The line between two panels: drag it to resize them.
    fn grip(&self, edge: Edge, cx: &Context<Self>) -> Stateful<Div> {
        let tall = matches!(edge, Edge::Left | Edge::Right | Edge::Changes);
        dock::grip(&self.theme, ("grip", edge as usize), tall, self.drag == Some(edge)).bg(c(self.theme.bg))
            .on_mouse_down(MouseButton::Left, cx.listener(move |k, _, _, cx| {
                k.drag = Some(edge);
                cx.notify();
            }))
    }

    fn drag_to(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edge) = self.drag else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return cx.notify();
        }
        let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
        let (w, h) = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let s = &mut self.sizes;
        match edge {
            Edge::Left => s.left = (x - scale::STRIP).clamp(180., (w * 0.4).max(181.)),
            Edge::Right => s.right = (w - x - GRIP / 2.).clamp(300., (w * 0.6).max(301.)),
            Edge::Bottom => s.below = (h - y - scale::STATUS).clamp(110., (h * 0.7).max(111.)),
            Edge::Changes => s.changes = (x - scale::STRIP - if self.side.is_some() { s.left + GRIP } else { 0. }).clamp(170., (w * 0.45).max(171.)),
            Edge::Outline => s.outline = (h - y - scale::STATUS).clamp(80., (h * 0.7).max(81.)),
            Edge::Timeline => s.timeline = (h - y - scale::STATUS).clamp(110., (h * 0.7).max(111.)),
        }
        cx.notify();
    }

    fn sessions(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let Some(raw) = &p.raw else {
            let text = if p.problem.is_some() { "No sessions to show." } else { "Reading…" };
            return div().p_3().text_color(c(t.ink_3)).child(text).into_any_element();
        };
        // The kit's timeline: newest first, a day head, then each session as an event. The open session shows its
        // checkpoints right under it; pressing any of them picks it.
        let today = chrono::Local::now().date_naive();
        // A session with no checkpoint has nothing to pick, so it has no row.
        let dated: Vec<(&Session, chrono::DateTime<chrono::Local>)> = raw
            .sessions
            .iter()
            .filter(|s| !s.checkpoints.is_empty())
            .map(|s| (s, chrono::DateTime::parse_from_rfc3339(&s.started).map(|x| x.with_timezone(&chrono::Local)).unwrap_or_else(|_| chrono::Local::now())))
            .collect();
        let empty = dated.is_empty();
        let me = cx.entity().downgrade();
        let pick_of = |pick: Pick| -> Option<std::rc::Rc<dyn Fn(&mut Window, &mut gpui::App)>> {
            let me = me.clone();
            Some(std::rc::Rc::new(move |_, cx| _ = me.update(cx, |k, cx| k.pick(pick.clone(), cx))))
        };
        let mut days: Vec<(String, Vec<Event>)> = vec![];
        for (day, list) in quarter_kit::pieces::by_day(dated) {
            let mut events: Vec<Event> = vec![];
            for (s, when) in list {
                let open = p.pick.as_ref().is_some_and(|k| k.session == s.session);
                let first = s.checkpoints.iter().map(|k| k.n).min().unwrap_or(0);
                let mut head = Event::new(if s.agent { "Agent" } else { "By hand" }, session_facts(s), when.format("%H:%M").to_string());
                head.id = Some(SharedString::from(format!("session {}", s.session)));
                head.ink = Some(if open { t.ink } else { t.ink_3 });
                head.pick = pick_of(Pick { session: s.session.clone(), n: first });
                events.push(head);
                if open {
                    let mut points: Vec<_> = s.checkpoints.iter().collect();
                    points.sort_by_key(|k| std::cmp::Reverse(k.n));
                    for k in points {
                        let here = Pick { session: s.session.clone(), n: k.n };
                        let on = p.pick.as_ref() == Some(&here);
                        let files = k.files_changed.filter(|_| k.n != first).map(|n| format!("{n} {}", if n == 1 { "file" } else { "files" }));
                        let mut e = Event::new(checkpoint_title(k, &s.checkpoints), "", files.unwrap_or_else(|| when::label(&k.created).rsplit(' ').next().unwrap_or_default().to_string()));
                        e.id = Some(SharedString::from(format!("point {} {}", s.session, k.n)));
                        e.selected = on;
                        e.ink = Some(if on { t.ink } else if k.kind == CheckpointKind::Backup { t.changed_edge } else { t.ink_3 });
                        e.pick = pick_of(here);
                        events.push(e);
                    }
                }
            }
            days.push((quarter_kit::pieces::day_name(day, today), events));
        }
        div()
            .id("sessions")
            .role(Role::List)
            .aria_label("Agent sessions")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll().follows_focus()
            .px_3()
            .pb_2()
            .when(empty, |d| d.child(div().p_1().text_color(c(t.ink_3)).child("None yet.")))
            .child(quarter_kit::pieces::timeline(t, days))
            .into_any_element()
    }

    fn files(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let list = uniform_list(
            "files",
            p.tree.len(),
            cx.processor(|k, range: Range<usize>, _, cx| {
                let t = k.theme.clone();
                let Some(p) = &k.project else { return vec![] };
                let active = match p.tab {
                    Tab::File(i) => p.tabs.get(i).map(|f| f.path.clone()),
                    Tab::Changes | Tab::Overview | Tab::Pins => None,
                };
                range
                    .filter_map(|ix| {
                        let r = p.tree.get(ix)?.clone();
                        let on = active.as_ref() == Some(&r.path);
                        let hover = c(t.surface_hover);
                        let (pressed, shown) = (r.clone(), p.relative(&r.path).unwrap_or_default());
                        Some(
                            div().px_2().w_full().child(
                                div()
                                    .debug_selector(move || format!("file {shown}"))
                                    .id(ix)
                                    .role(Role::TreeItem)
                                    .aria_label(SharedString::from(r.name.clone()))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .h(px(ROW))
                                    .pl(px(6. + 14. * r.depth as f32))
                                    .pr_2()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .when(on, |d| d.bg(c(t.surface_selected)))
                                    .when(!on, |d| d.hover(move |h| h.bg(hover)))
                                    .child(match r.is_dir {
                                        true => icon(if r.expanded { "chevron-down" } else { "chevron-right" }, 14., c(t.ink_3)).into_any_element(),
                                        false => div().w(px(14.)).flex_none().into_any_element(),
                                    })
                                    .child(if r.is_dir {
                                        icon(if r.expanded { "folder-open" } else { "folder" }, 16., c(t.action))
                                    } else {
                                        let (name, ink) = file_icon(&t, &r.name);
                                        icon(name, 16., ink)
                                    })
                                    .child({
                                        let rel = p.relative(&r.path).unwrap_or_default();
                                        let mark = p.around.mark(&rel).and_then(|f| f.open.or(f.staged));
                                        let touched = r.is_dir && p.around.touched(&rel);
                                        div().flex().flex_1().min_w_0().items_center().gap_1()
                                            .child(div().flex_1().min_w_0().truncate().when_some(mark, |d, m| d.text_color(c(mark_color(&t, m)))).child(r.name.clone()))
                                            .when_some(mark, |d, m| d.child(icon(mark_icon(m), 13., c(mark_color(&t, m)))))
                                            .when(touched, |d| d.child(div().flex_none().size(px(6.)).rounded_full().bg(c(t.changed_edge))))
                                    })
                                    .on_mouse_down(MouseButton::Right, cx.listener(move |k, _, w, cx| k.ask_file_job(Job::Choose(pressed.path.clone()), w, cx)))
                                    .on_click(cx.listener(move |k, _, w, cx| if r.is_dir { k.toggle_dir(&r.path, cx) } else { k.open_file(&r.path, w, cx) })),
                            ),
                        )
                    })
                    .collect()
            }),
        )
        .track_scroll(&p.tree_scroll)
        .size_full();
        div().relative().flex_1().min_h_0().child(list).child(scrollbar(&self.theme, &self.bars[0], p.tree_scroll.0.borrow().base_handle.clone())).into_any_element()
    }

    // ---------- middle

    /// The editor's tabs, drawn by the kit: Overview and Changes first, then each open file.
    fn tab_bar(&self, p: &Project, cx: &Context<Self>) -> quarter_kit::follow::Follow {
        let t = &self.theme;
        tabs::row(t, "tabs", "Open tabs")
            .child(tabs::tab(t, "tab-overview", "Overview", p.tab == Tab::Overview).child(icon("book-open", 15., c(t.ink_3))).child("Overview").on_click(cx.listener(|k, _, _, cx| k.show_overview(cx))))
            .child(
                tabs::tab(t, "tab-changes", "Changes", p.tab == Tab::Changes).child(icon("history", 15., c(t.ink_3))).child("Changes").on_click(cx.listener(|k, _, _, cx| k.show_changes(cx))),
            )
            .children(self.pins_tab(p, cx))
            .children(p.tabs.iter().enumerate().map(|(ix, f)| {
                tabs::tab(t, ("tab", ix), SharedString::from(f.title.clone()), p.tab == Tab::File(ix))
                    .debug_selector(move || format!("tab-{ix}"))
                    .child({
                        let (name, ink) = if f.talk.is_some() { ("message-square", c(t.action)) } else { file_icon(t, &f.title) };
                        icon(name, 15., ink)
                    })
                    .child(f.title.clone())
                    .when(f.editor.as_ref().is_some_and(|e| e.read(cx).is_dirty()), |d| d.child(tabs::unsaved(t)))
                    .child(tabs::close(t, ("tab-close", ix)).on_click(cx.listener(move |k, _, w, cx| {
                        cx.stop_propagation();
                        k.close_tab(ix, w, cx);
                    })))
                    .on_click(cx.listener(move |k, _, w, cx| {
                        if k.project.as_ref().is_some_and(|p| p.tab != Tab::File(ix)) {
                            k.leave(cx);
                        }
                        if let Some(p) = &mut k.project {
                            p.tab = Tab::File(ix);
                        }
                        k.read_lines(cx);
                        k.focus_middle(w, cx);
                        cx.notify();
                    }))
            }))
    }

    fn middle(&self, p: &Project, window: &Window, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        dock::panel(t).rounded_xl().flex_1().min_w_0().min_h_0().child(self.tab_bar(p, cx)).children(self.crumbs(p, cx)).children(if let Tab::File(ix) = p.tab { self.known_strip(p, ix, cx) } else { None }).child(match p.tab {
            Tab::Overview => self.overview(p, window, cx),
            Tab::Changes => self.changes(p, cx),
            Tab::Pins => self.pins_page(p, cx),
            Tab::File(ix) => self.file(p, ix, cx),
        }).children(self.remark_bar(p, cx))
    }

    fn changes(&self, p: &Project, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        if let Some(r) = &p.release {
            return self.release_page(p, r, cx);
        }
        let two = || button(t, "two-versions", "Review two versions…", Some("columns-2"), Kind::Quiet, cx.listener(|k, _, _, cx| k.open_release(None, cx)));
        match &p.problem {
            Some(Problem::NoRepository) => {
                let make = button(t, "git-init", "Create a Git repository here", Some("plus"), Kind::Primary, cx.listener(|k, _, _, cx| k.create_repository(cx)));
                return message(t, "folder", "This folder has no Git repository", &["Kernel keeps checkpoints in Git's own storage, away from your branches. Your files do not change.".into()], Some(div().flex().gap_2().child(make).child(two()).into_any_element())).into_any_element();
            }
            Some(Problem::NoEngine(e)) => {
                // The engine's own words name tools that a person never installs. They are behind Copy details only.
                let raw = e.clone();
                let details = button(t, "engine-details", "Copy details", Some("copy"), Kind::Quiet, cx.listener(move |k, _, _, cx| k.copy(raw.clone(), cx))).debug_selector(|| "engine-details".into());
                let buttons = div().flex().flex_none().gap_2().child(details).child(two());
                // The review against the last commit needs Git and not the engine, so it shows under why checkpoints are off.
                if p.whole.machine.as_ref().is_some_and(|m| !m.parts.is_empty()) {
                    let line = "Checkpoints are off: they need a separate engine that is missing here. This review compares with the last commit.";
                    return div().flex().flex_col().flex_1().min_h_0()
                        .child(div().flex().flex_none().items_center().gap_3().px_4().py_2().child(div().id("engine-off").role(Role::Status).aria_label(line).flex_1().min_w_0().text_color(c(t.ink_2)).child(line)).child(buttons))
                        .child(self.whole_page(p, &self.review_span_text(p), cx))
                        .into_any_element();
                }
                let line = "Checkpoints and put back need a separate Quarter engine that is missing here or did not start. It is not part of the open-source Kernel. Editing, Git and reviews of two versions still work.";
                return div().id("engine-off").role(Role::Status).aria_label(SharedString::from(format!("Checkpoints are off. {line}"))).debug_selector(|| "engine-off-page".into()).flex().flex_col().flex_1().min_h_0()
                    .child(message(t, "alert", "Checkpoints are off", &[line.into()], Some(buttons.into_any_element()))).into_any_element();
            }
            Some(Problem::Other(e)) => return message(t, "alert", "The checkpoints could not be read", std::slice::from_ref(e), Some(button(t, "sessions-again", "Look again", Some("refresh-cw"), Kind::Primary, cx.listener(|k, _, _, cx| k.refresh(cx))).into_any_element())).into_any_element(),
            None => {}
        }
        if p.raw.as_ref().is_some_and(|r| r.sessions.is_empty()) {
            let buttons = div()
                .flex()
                .gap_2()
                .child(two())
                .child(button(t, "empty-take", "Take checkpoint", Some("checkpoint"), Kind::Primary, cx.listener(|k, _, _, cx| k.take_checkpoint(cx))))
                .when(!p.connected, |d| d.child(button(t, "empty-connect", "Connect Claude Code", Some("link"), Kind::Quiet, cx.listener(|k, _, _, cx| k.show_connect(cx)))));
            // Without a checkpoint there is still the last commit to compare with.
            if p.whole.machine.as_ref().is_some_and(|m| !m.parts.is_empty()) {
                return div().flex().flex_col().flex_1().min_h_0()
                    .child(div().flex().flex_none().items_center().gap_3().px_4().py_2().child(div().flex_1().min_w_0().truncate().text_color(c(t.ink_2)).child("No checkpoints yet, so this compares with the last commit.")).child(buttons))
                    .child(self.whole_page(p, &self.review_span_text(p), cx))
                    .into_any_element();
            }
            return message(t, "history", "No checkpoints yet", &["Connect Claude Code and every session gets one before it works and after each turn. Or take one yourself now.".into()], Some(buttons.into_any_element())).into_any_element();
        }
        let Some(detail) = &p.detail else {
            return div().p_4().text_color(c(t.ink_3)).child(if self.busy > 0 { "Reading the changes…" } else { "Pick a checkpoint." }).into_any_element();
        };
        let point = p.session().zip(p.pick.as_ref()).and_then(|(s, k)| s.checkpoints.iter().find(|x| x.n == k.n));
        let title = point.zip(p.session()).map(|(x, s)| checkpoint_title(x, &s.checkpoints)).unwrap_or_default();
        let first = p.session().and_then(|s| s.checkpoints.iter().map(|k| k.n).min()) == p.pick.as_ref().map(|k| k.n);
        let step = p.span == Span::ThisStep && !first;
        let heading = if step { format!("What changed in: {title}") } else { format!("Changed since: {title}") };
        let can = !step && detail.count(FileState::restorable) > 0;
        let me = cx.entity().downgrade();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).truncate().child(heading))
                            .child(div().text_size(px(scale::LABEL)).text_color(c(t.ink_3)).truncate().child(format!("{} · saved {}", detail.summary(), point.map(|x| when::label(&x.created)).unwrap_or_default()))),
                    )
                    .when(!first, |d| {
                        d.child(quarter_kit::pieces::text_segments(t, "span", &["Since here", "Only this step"], step as usize, step as usize as f32, 112., move |i, _, cx| {
                            _ = me.update(cx, |k, cx| k.set_span(if i == 0 { Span::SinceHere } else { Span::ThisStep }, cx))
                        }))
                    })
                    .child(two())
                    .when(can, |d| d.child(button(t, "put-back", "Put back to here…", Some("undo-2"), Kind::Quiet, cx.listener(|k, _, _, cx| k.plan_picked(cx))))),
            )
            .when_some(detail.banner.clone(), |d, b| {
                d.child(div().mx_4().mb_3().p_3().rounded_lg().bg(c(t.changed_bg)).text_color(c(t.changed_ink)).child(b.text).when_some(b.finish_command, |d, f| d.child(div().pt_1().font_family(t.font_mono).text_size(px(scale::LABEL)).child(format!("To finish it: {f}")))))
            })
            .when(detail.files.is_empty(), |d| {
                d.child(message(t, "check", "Nothing changed", &[if step { "This step changed no files.".into() } else { "Your files are as this checkpoint has them.".to_string() }], None))
            })
            .when(!detail.files.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div().flex().flex_col().flex_none().w(px(self.sizes.changes)).min_h_0()
                                .when(!self.right_open, |d| {
                                    d.child(
                                        div().flex().flex_col().flex_1().min_h_0()
                                            .child(div().flex().flex_none().items_center().justify_between().pl_3().pr_1().pt_1().child(small_title(t, "Timeline")).child(icon_button(t, "take-here", "checkpoint", self.tip("Take a checkpoint", "checkpoint.take"), false, cx.listener(|k, _, _, cx| k.take_checkpoint(cx)))))
                                            .child(self.sessions(p, cx)),
                                    )
                                })
                                .children(self.whole_row(p, cx))
                                .child(self.change_list(detail.files.len(), cx)),
                        )
                        .child(self.grip(Edge::Changes, cx))
                        .child(if p.whole.on { self.whole_page(p, &self.review_span_text(p), cx) } else { self.one_file(p, &detail.files, step, cx).into_any_element() }),
                )
            })
            .into_any_element()
    }

    fn change_list(&self, len: usize, cx: &Context<Self>) -> Div {
        
        div().flex().flex_none().h(px((len as f32 * 30. + 12.).min(220.))).w_full().py_1p5().child(
            uniform_list(
                "changes",
                len,
                cx.processor(|k, range: Range<usize>, _, cx| {
                    let t = k.theme.clone();
                    let Some(p) = &k.project else { return vec![] };
                    let Some(d) = &p.detail else { return vec![] };
                    range
                        .filter_map(|ix| {
                            let f = d.files.get(ix)?;
                            let on = !p.whole.on && p.file.as_ref() == Some(&f.path);
                            let (letter, ink, bg) = mark(&t, &f.state);
                            let (name, dir) = split(&f.path);
                            let (path, hover, tip, theme) = (f.path.clone(), c(t.surface_hover), SharedString::from(format!("{} ({})", f.path, f.state.label())), t.clone());
                            Some(
                                div().px_2().w_full().child(
                                    quarter_kit::reach(&t, div()
                                        .id(ix))
                                        .role(Role::ListItem)
                                        .aria_label(tip.clone())
                                        .aria_selected(on)
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .h(px(30.))
                                        .px_2()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .when(on, |d| d.bg(c(t.surface_selected)))
                                        .when(!on, |d| d.hover(move |h| h.bg(hover)))
                                        .child(badge(letter, ink, bg))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_1()
                                                .min_w_0()
                                                .items_center()
                                                .gap_1p5()
                                                .child(div().flex_none().max_w(px(150.)).truncate().child(name))
                                                .child(div().min_w_0().truncate().text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child(dir)),
                                        )
                                        .child(counts(&t, f))
                                        .tooltip(move |_, cx| cx.new(|_| Tip { text: tip.clone(), theme: theme.clone() }).into())
                                        .on_click(cx.listener(move |k, _, _, cx| k.pick_file(&path, cx))),
                                ),
                            )
                        })
                        .collect()
                }),
            )
            .size_full(),
        )
    }

    fn one_file(&self, p: &Project, files: &[FileRow], step: bool, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let row = p.file.as_ref().and_then(|f| files.iter().find(|x| &x.path == f));
        let body = match &p.view {
            None | Some(FileView::Loading) => div().p_4().text_color(c(t.ink_3)).child("Reading…").into_any_element(),
            Some(FileView::Part(p)) => div().flex_1().min_h_0().child(p.clone()).into_any_element(),
            Some(FileView::Note { title, lines }) => div()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().font_weight(FontWeight::MEDIUM).child(title.clone()))
                .children(lines.iter().map(|l| div().font_family(t.font_mono).text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(l.clone())))
                .into_any_element(),
            Some(FileView::Diff { rows, widest, truncated }) => {
                let cols = if self.wrap { self.diff_cols.get().max(20) } else { usize::MAX - 1 };
                let cut = std::rc::Rc::new(crate::state::pieces(rows, cols));
                let wrap = self.wrap;
                let n = cut.len();
                let list = uniform_list(
                    "diff",
                    n,
                    cx.processor(move |k, range: Range<usize>, _, _| {
                        let t = &k.theme;
                        let Some(FileView::Diff { rows, .. }) = k.project.as_ref().and_then(|p| p.view.as_ref()) else { return vec![] };
                        range.filter_map(|ix| cut.get(ix)).filter_map(|p| Some((p, rows.get(p.row)?))).map(|(p, r)| diff_row(t, r, &p.part)).collect()
                    }),
                )
                .when(!wrap, |l| l.with_width_from_item(Some(*widest)).with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained))
                .track_scroll(&p.diff_scroll)
                .flex_1()
                .min_h_0();
                // Measures the space, so the next frame cuts the lines where the panel ends.
                let (known, me) = (self.diff_cols.clone(), cx.entity().downgrade());
                let measure = gpui::canvas(
                    move |b, window, cx| {
                        let cols = ((f32::from(b.size.width) - 2. * NUMBER - 18. - 16.) / 7.5).max(20.) as usize;
                        if known.replace(cols) != cols {
                            let me = me.clone();
                            window.defer(cx, move |_, cx| {
                                me.update(cx, |_, cx| cx.notify()).ok();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0();
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(div().relative().flex().flex_col().flex_1().min_h_0().child(measure).child(list).child(scrollbar(t, &self.bars[1], p.diff_scroll.0.borrow().base_handle.clone())))
                    .when(*truncated, |d| d.child(div().flex_none().px_4().py_2().text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child("Only the first 2,000 lines are shown.")))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when_some(row, |d, f| {
                let name = p.pick.as_ref().map(Pick::name).unwrap_or_default();
                let path = f.path.clone();
                let open = p.root.join(&f.path);
                let here = open.is_file();
                // A name that is not UTF-8 cannot be passed on as it is, so it has no button of its own.
                let can = !step && f.state.restorable() && f.path_bytes.is_none();
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .h(px(42.))
                        .pl_4()
                        .pr_2()
                        .child(div().flex_1().min_w_0().truncate().font_family(t.font_mono).text_size(px(scale::LABEL)).child(f.path.clone()))
                        .child(icon_button(t, "wrap", "split", if self.wrap { "Long lines go on below. Press for one long row" } else { "Wrap long lines" }, self.wrap, cx.listener(|k, _, _, cx| {
                            k.wrap = !k.wrap;
                            cx.notify();
                        })))
                        .when(here, |d| d.child(button(t, "open-file", "Open", None, Kind::Quiet, cx.listener(move |k, _, w, cx| k.open_file(&open, w, cx)))))
                        .when(can, |d| d.child(button(t, "put-file", "Put this file back…", None, Kind::Quiet, cx.listener(move |k, _, _, cx| k.plan(name.clone(), vec![path.clone()], cx))))),
                )
            })
            .children(self.told_panel(p, cx))
            .child(body)
    }

    fn file(&self, p: &Project, ix: usize, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let Some(f) = p.tabs.get(ix) else { return div().into_any_element() };
        let say = |title: &str, line: String| message(t, "file", title, &[line], None).into_any_element();
        if let Some(x) = &f.talk {
            return self.talk_page(p, &f.path, x, cx);
        }
        if let Some(v) = &f.viewer {
            return self.viewer(&f.path, v, cx);
        }
        match (&f.editor, &f.preview) {
            (Some(e), _) if f.markdown.is_some() => self.markdown_panes(e, f.markdown.as_ref().expect("just asked"), cx),
            (Some(e), _) => div().flex().flex_1().min_h_0().child(e.clone()).into_any_element(),
            (_, Preview::Binary(n)) => say("A binary file", kernel::sessions::human_bytes(*n)),
            (_, Preview::TooBig(n)) => say("This file is too big to show", kernel::sessions::human_bytes(*n)),
            (_, Preview::Missing(e)) => say("This file is not here", e.clone()),
            (_, Preview::Text(_)) => say("This file could not be read", "It may not be UTF-8 text.".into()),
        }
    }

    // ---------- below, and on top

    /// A notice is the kit's white pill, with at most one action. In a project it takes a row of its own under the panels
    /// (`in_row`), so it never lies over a line that is read or typed. The first screen and the crash page have no editor:
    /// there it floats at the bottom.
    fn toast(&self, in_row: bool, cx: &Context<Self>) -> Option<AnyElement> {
        // The first screen has no error on it: a missing engine is one toast, with a way to read why.
        // Only with no project, so this one always floats.
        if self.notice.is_none() && self.project.is_none() && !self.engine_said {
            if let Some(words) = crate::welcome::engine_gap(&self.engine_version) {
                let (a, b) = (cx.entity().downgrade(), cx.entity().downgrade());
                return Some(quarter_kit::pieces::toast(&self.theme, "toast-engine", "alert", words, Some(("Details", Box::new(move |_, cx| _ = a.update(cx, |k, cx| k.open_settings("about", cx))))), Some(Box::new(move |_, cx| {
                    _ = b.update(cx, |k, cx| {
                        k.engine_said = true;
                        cx.notify();
                    })
                }))));
            }
        }
        // The trust bar has a place of its own (`trust_bar`): floating, it hid the last lines of a terminal.
        let n = self.notice.as_ref().filter(|n| !waits_for_trust(n))?;
        let words = match &n.detail {
            Some(d) => format!("{} {d}", n.text),
            None => n.text.clone(),
        };
        let me = cx.entity().downgrade();
        // One action at most: the way back after a put-back, or getting a missing program.
        let action: Option<(&'static str, Box<dyn Fn(&mut Window, &mut gpui::App)>)> = match (&n.back, &n.get) {
            (Some((label, r)), _) => {
                let (m, r) = (me.clone(), r.clone());
                Some((*label, Box::new(move |_, cx| _ = m.update(cx, |k, cx| k.plan(r.clone(), vec![], cx)))))
            }
            (None, Some(g)) => {
                let (m, g) = (me.clone(), g.clone());
                Some(("Get it", Box::new(move |w, cx| _ = m.update(cx, |k, cx| k.get_it(&g, w, cx)))))
            }
            // The switch for staying beside the clock is with the terminals, as what runs in them is why it is there.
            (None, None) if n.text == crate::tray::TOLD => {
                let m = me.clone();
                Some(("Change in Settings", Box::new(move |_, cx| _ = m.update(cx, |k, cx| k.open_settings("terminal", cx)))))
            }
            _ => None,
        };
        let (id, mark) = (SharedString::from(format!("toast {words}")), if n.good { "check" } else { "alert" });
        let close: Box<dyn Fn(&mut Window, &mut gpui::App)> = Box::new(move |_, cx| {
            _ = me.update(cx, |k, cx| {
                k.notice = None;
                cx.notify();
            })
        });
        Some(if in_row {
            quarter_kit::pieces::toast_row(&self.theme, id, mark, words, action, Some(close))
        } else {
            quarter_kit::pieces::toast(&self.theme, id, mark, words, action, Some(close))
        })
    }

    /// Says what waits for trust, under the panels, with the way to give it. A press that waited makes it stand out.
    fn trust_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let n = self.notice.as_ref().filter(|n| waits_for_trust(n))?;
        let words = format!("{} {}", n.text, n.detail.as_deref().unwrap_or_default());
        let insist = n.detail.as_ref() == Some(&self.insist.1);
        let (trust, close) = (cx.entity().downgrade(), cx.entity().downgrade());
        let id = SharedString::from(format!("trust {} {words}", if insist { self.insist.0 } else { 0 }));
        Some(quarter_kit::pieces::toast_bar(&self.theme, id, "alert", words, ("Trust this folder", Box::new(move |_, cx| _ = trust.update(cx, |k, cx| k.trust_project(cx)))), Box::new(move |_, cx| {
            _ = close.update(cx, |k, cx| {
                k.notice = None;
                cx.notify();
            })
        }), insist))
    }

    fn activity(&self) -> Stateful<Div> {
        let t = &self.theme;
        div().id("activity").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().px_3().py_2().font_family(t.font_mono).text_size(px(scale::LABEL)).children(self.log.iter().rev().map(|l| {
            div().flex().gap_3().py_0p5().child(div().flex_none().text_color(c(t.ink_3)).child(l.at.clone())).child(div().text_color(c(if l.good { t.ink_2 } else { t.removed_ink })).child(l.text.clone()))
        }))
    }

    fn status_bar(&self, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        // The engine is a program that runs when a checkpoint is asked for. It shows only when it is missing, and then it says
        // what does not work.
        let engine = crate::welcome::engine_gap(&self.engine_version).unwrap_or_default();
        let p = self.project.as_ref();
        let place = self.editor().map(|e| place_words(e.read(cx)));
        // The build is at the left, from the kit. Then what Kernel knows: Git, problems, the language servers.
        let mut items: Vec<AnyElement> = vec![];
        if let Some(g) = p.and_then(|p| p.around.git.as_ref()) {
            let (a, x) = g.files.iter().fold((0, 0), |(a, x), f| (a + f.added, x + f.removed));
            items.push(
                quarter_kit::reach(t, div().id("status-git")).role(Role::Button).aria_label("Git").flex().flex_none().items_center().gap_1().cursor_pointer().hover(|h| h.text_color(c(t.ink))).child(icon("git-branch", 13., c(t.ink_3))).child(g.branch.clone())
                    .when(g.ahead + g.behind > 0, |d| d.child(format!("↑{} ↓{}", g.ahead, g.behind)))
                    .when(!g.files.is_empty(), |d| d.child(div().pl_1().child(format!("{} changed", g.files.len()))).child(div().text_color(c(t.added_ink)).child(format!("+{a}"))).child(div().text_color(c(t.removed_ink)).child(format!("-{x}"))))
                    .on_click(cx.listener(|k, _, w, cx| k.run_command("view.git", w, cx)))
                    .into_any_element(),
            );
        }
        if let Some(s) = p.map(|p| &p.servers) {
            let (e, w) = (s.count(Severity::Error), s.count(Severity::Warning));
            items.push(
                quarter_kit::reach(t, div().id("status-problems")).role(Role::Button).aria_label("Problems").flex().flex_none().items_center().gap_1().cursor_pointer().hover(|h| h.text_color(c(t.ink)))
                    .child(icon("circle-x", 13., c(if e > 0 { t.removed_edge } else { t.ink_3 }))).child(e.to_string())
                    .child(icon("alert", 13., c(if w > 0 { t.changed_edge } else { t.ink_3 }))).child(w.to_string())
                    .on_click(cx.listener(|k, _, w, cx| k.run_command("view.problems", w, cx)))
                    .into_any_element(),
            );
            items.extend(s.names().into_iter().map(|n| div().flex().flex_none().items_center().gap_1().child(div().size(px(6.)).rounded_full().bg(c(t.added_edge))).child(n).into_any_element()));
            items.extend(s.failed.keys().map(|n| div().flex().flex_none().items_center().gap_1().child(div().size(px(6.)).rounded_full().bg(c(t.removed_edge))).child(format!("{n}: not running")).into_any_element()));
            items.extend(s.busy.clone().map(|b| div().flex_none().child(b).into_any_element()));
        }
        let mut right: Vec<AnyElement> = vec![];
        if self.slow {
            right.push(busy(t, "kernel", self.jobs, cx).into_any_element());
        }
        right.extend(place.map(|x| div().flex_none().child(x).into_any_element()));
        if !engine.is_empty() {
            right.push(div().id("status-engine").flex().flex_none().items_center().gap_1().tooltip({
                let (theme, said) = (t.clone(), SharedString::from(engine));
                move |_, cx| quarter_kit::tip(said.clone(), &theme, cx)
            }).child(div().size(px(6.)).rounded_full().bg(c(t.changed_edge))).child("Checkpoints off").into_any_element());
        }
        quarter_kit::status::status_bar(t, items, right)
    }

    /// Does a dialog or the list of tasks lie over the window? The finder has its own box, which has the keyboard.
    fn is_covered(&self) -> bool {
        self.finder.is_none() && (self.dialog.is_some() || self.menu.is_some())
    }

    /// A key while the editor or a terminal behind a dialog still has the keyboard: Tab goes into the dialog, Escape closes
    /// it, and nothing is typed out of sight.
    fn covered_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_covered() || self.over_focus.contains_focused(window, cx) {
            return;
        }
        if e.keystroke.key == "escape" {
            self.dismiss(cx);
        } else {
            quarter_kit::stay_within(&self.over_focus, e, window, cx);
        }
        cx.stop_propagation();
    }

    /// What the editor and the terminal left: Tab and the arrows between controls, and Escape.
    fn window_key(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let covered = self.is_covered();
        let moved = if covered { quarter_kit::stay_within(&self.over_focus, e, window, cx) } else { quarter_kit::tab_moves(e, window, cx) };
        if moved || e.keystroke.key != "escape" {
            return;
        }
        self.dismiss(cx);
        // The part that had the keyboard is gone with the dialog.
        if covered && !self.is_covered() {
            self.focus_middle(window, cx);
        }
    }

    fn over(&self, child: Stateful<Div>) -> Stateful<Div> {
        div().id("backdrop").track_focus(&self.over_focus).absolute().inset_0().occlude().flex().justify_center().items_center().bg(c(quarter_kit::tokens::colour(&self.theme, "scrim"))).child(quarter_kit::motion::dialog_in(child, "dialog-in"))
    }

    fn dialog(&self, d: &Dialog, cx: &Context<Self>) -> Stateful<Div> {
        let t = &self.theme;
        let frame = |label: &'static str| {
            div().id("dialog").role(Role::Dialog).aria_label(label).flex().flex_col().w(px(600.)).max_h(relative(0.86)).bg(c(t.surface_overlay)).rounded(px(18.)).shadow(quarter_kit::look::float_shadow(t))
        };
        let foot = || div().flex().flex_none().items_center().justify_end().gap_2().p_4();
        let cancel = |label: &'static str| button(t, "cancel", label, None, Kind::Quiet, cx.listener(|k, _, _, cx| k.dismiss(cx)));
        self.over(match d {
            Dialog::Plan { view, running, changed, paths, extra, with_extra } => {
                let more = if *with_extra { extra.len() } else { 0 };
                let n = view.step_count() + more;
                let can = view.approval_request(paths).is_ok() || (more > 0 && view.refused.is_none());
                let go = if view.takes_back_an_undo { format!("Redo {n} {}", if n == 1 { "file" } else { "files" }) } else { format!("Put back {n} {}", if n == 1 { "file" } else { "files" }) };
                frame("Put files back")
                    .child(div().flex().flex_col().gap_1().p_5().pb_3().child(div().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child(if view.takes_back_an_undo { "Redo the changes?" } else { "Put files back?" })).child(div().text_color(c(t.ink_2)).child("Kernel saves your files as they are now first, and Redo goes back to that."))
                        .child(div().text_size(px(12.)).text_color(c(t.ink_3)).child(if cfg!(windows) { "Put back is not a backup: commit your work too. Known on Windows: when two file names differ only in upper and lower case, the list may name the same file as put back and as left alone." } else { "Put back is not a backup: commit your work too." })))
                    .when(*changed, |d| d.child(note_box(t, "Your files changed while this window was open. Nothing was written. This is the new plan.")))
                    .when_some(view.refused.clone(), |d, r| d.child(note_box(t, &format!("The engine refused: {r}"))))
                    .children(view.warnings.iter().map(|w| note_box(t, w)))
                    .child(plan_list(t, view, self.extra_list(extra, *with_extra, cx)))
                    .child(if *running {
                        foot().child(div().text_color(c(t.ink_2)).child("Putting files back… Please keep Kernel open."))
                    } else {
                        foot().child(cancel("Cancel")).when(can, |d| d.child(button(t, "go", go, Some(if view.takes_back_an_undo { "redo-2" } else { "undo-2" }), if view.takes_back_an_undo { Kind::Primary } else { Kind::Danger }, cx.listener(|k, _, _, cx| k.put_back(cx)))))
                    })
            }
            Dialog::Clone { input, running } => {
                let text = input.read(cx).text().to_string();
                let hint = crate::welcome::clone_hint(&text);
                let name = crate::welcome::clone_name(&text).filter(|_| hint.as_deref().is_some_and(|h| h.starts_with("Will clone")));
                frame("Clone a repository")
                    .child(
                        div().flex().flex_col().gap_3().p_5()
                            .child(div().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child("Clone a repository"))
                            .child(div().text_color(c(t.ink_2)).child("Paste its address. Kernel uses the Git and the sign-in you already have."))
                            .child(div().flex().items_center().h(px(38.)).px_3().rounded_lg().bg(soft(t)).child(input.clone()))
                            .children(hint.map(|h| div().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child(h))),
                    )
                    .child(if *running {
                        foot().child(div().text_color(c(t.ink_2)).child("Cloning…"))
                    } else {
                        foot().child(cancel("Cancel")).when(name.is_some(), |d| d.child(button(t, "go", "Choose where to put it", Some("folder"), Kind::Primary, cx.listener(|k, _, _, cx| k.clone_now(cx)))))
                    })
            }
            Dialog::Rename { input, old, running, .. } => {
                let new = input.read(cx).text().trim().to_string();
                let can = !new.is_empty() && new != *old;
                frame("Rename")
                    .child(
                        div().flex().flex_col().gap_3().p_5()
                            .child(div().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child(format!("Rename {old}")))
                            .child(div().text_color(c(t.ink_2)).child("In every file that uses it. Words in comments stay."))
                            .child(div().flex().items_center().h(px(38.)).px_3().rounded_lg().bg(soft(t)).font_family(t.font_mono).child(input.clone())),
                    )
                    .child(if *running {
                        foot().child(div().text_color(c(t.ink_2)).child("Looking for it everywhere…"))
                    } else {
                        foot().child(cancel("Cancel")).when(can, |d| d.child(button(t, "go", "Rename", None, Kind::Primary, cx.listener(|k, _, _, cx| k.rename_now(cx)))))
                    })
            }
            Dialog::Branch { input, said, running } => {
                let name = input.read(cx).text().trim().to_string();
                let from = self.project.as_ref().and_then(|p| p.branch.clone()).unwrap_or_default();
                frame("New branch")
                    .child(
                        div().flex().flex_col().gap_3().p_5()
                            .child(div().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child("New branch"))
                            .child(div().text_color(c(t.ink_2)).child(format!("It starts from where {from} is now, and Kernel switches to it. Files you changed stay as they are.")))
                            .child(div().flex().items_center().h(px(38.)).px_3().rounded_lg().bg(soft(t)).font_family(t.font_mono).child(input.clone())),
                    )
                    .children(said.clone().map(|s| note_box(t, &s)))
                    .child(if *running {
                        foot().child(div().text_color(c(t.ink_2)).child("Making the branch…"))
                    } else {
                        foot().child(cancel("Cancel")).when(!name.is_empty(), |d| d.child(button(t, "branch-go", "Make branch", Some("git-branch"), Kind::Primary, cx.listener(|k, _, _, cx| k.branch_now(cx))).debug_selector(|| "branch-go".into())))
                    })
            }
            Dialog::Files { job, input, ask, said } => {
                let name = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let title = match job {
                    Job::Choose(p) => name(p),
                    Job::NewFile(_) => "New file".to_string(),
                    Job::NewFolder(_) => "New folder".to_string(),
                    Job::Rename(p) => format!("Rename {}", name(p)),
                    Job::Move(p) => format!("Move {}", name(p)),
                    Job::Delete(p) => format!("Delete {}", name(p)),
                    Job::PutBack(p) => format!("Put back {}", name(p)),
                };
                let where_ = match job {
                    Job::NewFile(f) | Job::NewFolder(f) => self.project.as_ref().and_then(|p| p.relative(f)).map(|r| if r.is_empty() { "In the project's top folder. A name like src/util.c makes the folders too.".to_string() } else { format!("In {r}. A name like src/util.c makes the folders too.") }),
                    Job::Move(_) => Some("Write the folder to move it to, from the project's top, such as src/drivers. A dot is the top folder. The folder has to be there.".to_string()),
                    _ => None,
                };
                frame("Files and folders")
                    .child(
                        div().flex().flex_col().gap_3().p_5()
                            .child(div().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child(title))
                            .children(where_.map(|w| div().text_color(c(t.ink_2)).child(w)))
                            .when(!ask.is_empty(), |d| d.child(div().text_color(c(t.ink_2)).child(ask.clone())))
                            .children(input.clone().map(|i| div().flex().items_center().h(px(38.)).px_3().rounded_lg().bg(soft(t)).font_family(t.font_mono).child(i)))
                            .when(matches!(job, Job::Choose(_)), |d| {
                                let Job::Choose(p) = job else { return d };
                                d.child(div().flex().flex_col().gap_1().children(fileops::choices(p, p.is_dir()).into_iter().map(|(label, next)| {
                                    let id = match label { "New file" => "choose-new-file", "New folder" => "choose-new-folder", "Rename" => "choose-rename", "Move" => "choose-move", _ => "choose-delete" };
                                    let icon_name = match label { "New file" => "plus", "New folder" => "folder-plus", "Rename" => "file-text", "Move" => "folder-open", _ => "trash" };
                                    button(t, id, label, Some(icon_name), if label == "Delete" { Kind::Danger } else { Kind::Quiet }, cx.listener(move |k, _, w, cx| k.ask_file_job(next.clone(), w, cx))).debug_selector(move || id.to_string())
                                })))
                            }),
                    )
                    .children(said.clone().map(|s| note_box(t, &s)))
                    .child(match job {
                        Job::Choose(_) => foot().child(cancel("Cancel")),
                        _ => {
                            let (go, kind) = match job {
                                Job::NewFile(_) => ("Make file", Kind::Primary),
                                Job::NewFolder(_) => ("Make folder", Kind::Primary),
                                Job::Rename(_) => ("Rename", Kind::Primary),
                                Job::Move(_) => ("Move", Kind::Primary),
                                Job::PutBack(_) => ("Put back", Kind::Danger),
                                _ => ("Delete", Kind::Danger),
                            };
                            foot().child(cancel("Cancel")).child(button(t, "go", go, None, kind, cx.listener(|k, _, w, cx| k.file_job_now(w, cx))).debug_selector(|| "file-go".into()))
                        }
                    })
            }
            Dialog::Fixes { all, running, .. } => {
                frame("Fixes")
                    .child(div().px_5().pt_5().pb_2().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child("What can be done here"))
                    .child(div().id("fixes").flex().flex_col().min_h_0().overflow_y_scroll().follows_focus().px_3().pb_3().children(all.iter().take(100).enumerate().map(|(i, a)| {
                        quarter_kit::reach(t, div().id(("fix", i))).role(Role::Button).aria_label(SharedString::from(a.title.clone())).flex().flex_none().items_center().gap_2().min_h(px(32.)).px_2().rounded_md().cursor_pointer().hover(|h| h.bg(c(t.surface_hover)))
                            .child(icon(if a.preferred { "sparkles" } else { "chevron-right" }, 14., c(if a.preferred { t.action } else { t.ink_3 }))).child(div().flex_1().min_w_0().child(a.title.clone())).child(div().flex_none().text_size(px(scale::NOTE)).text_color(c(t.ink_3)).child(crate::mend::kind(a)))
                            .on_click(cx.listener(move |k, _, _, cx| k.fix_now(i, cx)))
                    })))
                    .child(foot().when(*running, |d| d.child(div().flex_1().text_color(c(t.ink_2)).child("Working it out…"))).child(cancel("Close")))
            }
            Dialog::Connect { file, text } => {
                let head = div().flex().flex_col().gap_1().p_5().pb_3().child(div().text_size(px(scale::TITLE)).font_weight(FontWeight::SEMIBOLD).child("Connect Claude Code")).child(div().text_color(c(t.ink_2)).child("Two hooks take a checkpoint before Claude Code works in this folder and after each turn. This is the whole settings file as it will be."));
                match text {
                    Ok(body) => {
                        let copy = body.clone();
                        frame("Connect Claude Code")
                            .child(head)
                            .child(div().px_5().pb_2().font_family(t.font_mono).text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child(file.clone()))
                            .child(div().id("settings").mx_5().mb_4().p_3().min_h_0().overflow_y_scroll().follows_focus().rounded_lg().bg(c(t.surface_sunken)).font_family(t.font_mono).text_size(px(scale::LABEL)).line_height(px(18.)).children(body.lines().map(|l| div().min_h(px(18.)).child(SharedString::from(l.replace(' ', "\u{a0}"))))))
                            .child(foot().child(button(t, "copy", "Copy", Some("copy"), Kind::Quiet, cx.listener(move |k, _, _, cx| k.copy(copy.clone(), cx)))).child(div().flex_1()).child(cancel("Cancel")).child(button(t, "go", "Add to this project", Some("link"), Kind::Primary, cx.listener(|k, _, _, cx| k.connect(cx)))))
                    }
                    Err(e) => frame("Connect Claude Code").child(head).child(note_box(t, &format!("{file}: {e}. Nothing was written."))).child(foot().child(cancel("Close"))),
                }
            }
        })
    }

    /// What Git does not keep and Kernel does: shown with its own switch.
    fn extra_list(&self, extra: &[Difference], on: bool, cx: &Context<Self>) -> Option<Div> {
        if extra.is_empty() {
            return None;
        }
        let t = &self.theme;
        Some(
            div().flex().flex_col().mb_3().p_3().rounded_lg().bg(c(t.surface_sunken))
                .child(
                    quarter_kit::reach(t, div().id("with-extra")).role(Role::CheckBox).aria_label("Also put back files that Git ignores").aria_selected(on).flex().items_center().gap_2().pb_1().cursor_pointer()
                        .child(div().flex().flex_none().items_center().justify_center().size(px(17.)).rounded(px(5.)).bg(c(t.line_strong)).when(on, |d| d.bg(c(t.action)).child(icon("check", 13., c(t.ink_on_brand)))))
                        .child(div().font_weight(FontWeight::MEDIUM).child(format!("Also what Git ignores ({})", extra.len())))
                        .on_click(cx.listener(|k, _, _, cx| {
                            if let Some(Dialog::Plan { with_extra, running: false, .. }) = &mut k.dialog {
                                *with_extra = !*with_extra;
                            }
                            cx.notify();
                        })),
                )
                .children(extra.iter().take(200).map(|d| {
                    let (name, what) = match (d.database, d.secret, d.change) {
                        (true, ..) => ("database", "database"),
                        (_, true, _) => ("lock", "secret, never shown"),
                        (.., Change::Gone) => ("file", "make again"),
                        (.., Change::Permissions) => ("file", "old permissions back"),
                        _ => ("file", "old version back"),
                    };
                    div().flex().items_center().gap_2().h(px(26.)).when(!on, |d| d.opacity(0.45)).child(icon(name, 15., c(t.ink_3))).child(div().flex_1().min_w_0().truncate().font_family(t.font_mono).text_size(px(scale::LABEL)).child(d.path.clone())).child(div().flex_none().text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child(what))
                }))
                .when(extra.len() > 200, |d| d.child(div().pt_1().text_size(px(scale::LABEL)).text_color(c(t.ink_3)).child(format!("And {} more.", extra.len() - 200))))
                .when(extra.iter().any(|d| d.database), |d| d.child(div().pt_1().text_size(px(scale::LABEL)).text_color(c(t.changed_ink)).child("Stop the program that uses the database first."))),
        )
    }

    fn finder_view(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let t = &self.theme;
        let f = self.finder.as_ref()?;
        // Every row is drawn by the kit, as one list: commands, files, repositories, places in this file.
        let row = |ix: usize, r: &Found| {
            let (item, marks) = match r {
                Found::Command { id, title, key } => (Item::new(What::Command, id.clone(), title.clone(), key.clone()), vec![]),
                Found::Task(_, n) => (Item::new(What::Command, "", format!("Run {n}"), "Task"), vec![]),
                Found::Symbol { name, line } => (Item::new(What::Place, "", name.clone(), format!("line {}", line + 1)), vec![]),
                Found::Def { name, path, line, marks } => (Item::new(What::Symbol, "", name.clone(), format!("{path}:{}", line + 1)), marks.clone()),
                Found::Text { words, path, line, marks, .. } => (Item::new(What::Text, "", words.clone(), format!("{path}:{line}")), marks.clone()),
                Found::Line(n) => (Item::new(What::Place, "", format!("Go to line {n}"), ""), vec![]),
                Found::Repo(path) => (Item::new(What::Repo, "", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), path.parent().map(|d| d.display().to_string()).unwrap_or_default()), vec![]),
                Found::File { path, marks } => {
                    let (n, d) = split(path);
                    let from = path.len() - n.len();
                    (Item::new(What::File, path.clone(), n, d), marks.iter().filter_map(|m| m.checked_sub(from)).collect())
                }
            };
            let pick = r.clone();
            everywhere::row(t, ix, &item, &marks, ix == f.at).rounded(px(10.)).mx(px(scale::S2)).on_click(cx.listener(move |k, _, w, cx| k.choose(Some(pick.clone()), w, cx)))
        };
        // A few rows are on screen; the list moves with the picked one.
        let from = f.at.saturating_sub(crate::find_code::SEEN - 1);
        let nothing = match f.input.read(cx).text().chars().next() {
            _ if f.looking.as_ref().is_some_and(|l| l.busy()) => "Searching…",
            Some('@' | ':') if !f.recent && self.editor().is_none() => "Open a file first.",
            Some(':') if !f.recent => "Type the number of a line.",
            None if f.recent => "No other folder was opened lately.",
            _ => "Nothing has that name.",
        };
        Some(
            div().id("finder-back").absolute().inset_0().occlude().flex().justify_center().items_start().pt(px(64.)).bg(c(quarter_kit::tokens::colour(t, "scrim"))).on_click(cx.listener(|k, _, w, cx| k.close_finder(w, cx))).child(
                div()
                    .id("finder")
                    .role(Role::Dialog)
                    .aria_label("Search everywhere")
                    .w(px(640.))
                    .flex()
                    .flex_col()
                    .bg(c(t.surface_overlay))
                    .rounded(px(quarter_kit::tokens::tokens().radius_dialog))
                    .shadow(quarter_kit::look::float_shadow(t))
                    .overflow_hidden()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(div().flex().flex_none().items_center().gap_3().h(px(44.)).m(px(scale::S2)).px_4().rounded_full().bg(c(quarter_kit::tokens::colour(t, "fill"))).text_size(px(scale::TITLE)).child(icon("search", 18., c(t.ink_3))).child(f.input.clone()))
                    .child(
                        div().flex().flex_col().py(px(scale::S1)).max_h(px(430.)).overflow_hidden()
                            .when(f.rows.is_empty(), |d| d.child(div().p_3().text_color(c(t.ink_3)).child(nothing)))
                            .children(f.rows.iter().enumerate().skip(from).take(crate::find_code::SEEN).map(|(ix, r)| row(ix, r))),
                    ),
            ),
        )
    }
}

/// The soft grey of a quiet fill: fields, quiet buttons, the open tab.
pub fn soft(t: &Theme) -> gpui::Hsla {
    c(quarter_kit::tokens::colour(t, "fill"))
}

fn counts(t: &Theme, f: &FileRow) -> Div {
    let d = div().flex().flex_none().gap_1().text_size(px(scale::NOTE)).font_family(t.font_mono);
    match f.lines_label.split_once(' ') {
        Some((a, r)) => d.when(a != "+0", |d| d.child(div().text_color(c(t.added_ink)).child(a.to_string()))).when(r != "-0", |d| d.child(div().text_color(c(t.removed_ink)).child(r.to_string()))),
        None => d.text_color(c(t.ink_3)).child(f.lines_label.clone()),
    }
}

/// The words under a session in the timeline. Only what is there is counted: a session by hand has no turns, so it says how
/// many checkpoints it has, and files only when some changed.
pub(crate) fn session_facts(s: &Session) -> String {
    let n = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut facts = vec![if s.agent { n(u64::from(s.turns), "turn", "turns") } else { n(s.checkpoints.len() as u64, "checkpoint", "checkpoints") }];
    facts.extend(s.files_changed.filter(|f| *f > 0).map(|f| n(f, "file", "files")));
    facts.join(" \u{b7} ")
}

fn note_box(t: &Theme, text: &str) -> Div {
    div().mx_5().mb_3().p_3().rounded_lg().bg(c(t.changed_bg)).text_color(c(t.changed_ink)).child(text.to_string())
}

fn plan_list(t: &Theme, v: &PutBackPlanView, extra: Option<Div>) -> quarter_kit::follow::Follow {
    let group = |title: &str, rows: &[PlanStepRow], letter: &'static str, ink: &'static str, bg: &'static str| {
        (!rows.is_empty()).then(|| {
            div().flex().flex_col().pb_3().child(small_title(t, format!("{title} ({})", rows.len())).pb_1()).children(rows.iter().map(|r| {
                div().flex().items_center().gap_2().h(px(26.)).child(badge(letter, ink, bg)).child(div().min_w_0().truncate().font_family(t.font_mono).text_size(px(scale::LABEL)).child(r.path.clone()))
            }))
        })
    };
    div()
        .id("plan")
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_y_scroll().follows_focus()
        .px_5()
        .pt_1()
        .children(group("Delete, because the checkpoint does not have them", &v.deletes, "D", t.removed_ink, t.removed_bg))
        .children(group(if v.takes_back_an_undo { "Put the changed version back" } else { "Put the old version back" }, &v.replaces, "M", t.changed_ink, t.changed_bg))
        .children(group("Create again", &v.creates, "A", t.added_ink, t.added_bg))
        .children(group("Other", &v.other_steps, "?", t.refused_ink, t.refused_bg))
        .children(extra)
        .when(!v.turns_undone.is_empty(), |d| {
            let turns = v.turns_undone.iter().map(|x| x.split_once('(').map(|(_, l)| l.trim_end_matches(')').to_string()).unwrap_or_else(|| x.clone())).collect::<Vec<_>>();
            let later = if v.changed_after_last_checkpoint == Some(true) { ", and changes after the last checkpoint" } else { "" };
            d.child(div().pb_3().text_color(c(t.ink_2)).child(format!("This takes back: {}{later}.", turns.join(", "))))
        })
        .when(!v.stays.is_empty(), |d| {
            d.child(div().flex().flex_col().pb_3().child(small_title(t, format!("Stays as it is ({})", v.stays.len())).pb_1()).children(v.stays.iter().take(50).map(|s| div().text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(format!("{}: {}", s.path, s.reason))))
                .when(v.stays.len() > 50, |d| d.child(div().text_size(px(scale::LABEL)).text_color(c(t.ink_2)).child(format!("And {} more.", v.stays.len() - 50)))))
        })
}

impl Kernel {
    /// Good news leaves by itself after the kit's six seconds. A toast with a button, or bad news, stays until closed.
    fn leave_good_toast(&mut self, cx: &mut Context<Self>) {
        let words = match &self.notice {
            Some(n) if n.good && n.back.is_none() && n.get.is_none() => format!("{}|{}", n.text, n.detail.clone().unwrap_or_default()),
            _ => {
                self.toast_armed = None;
                return;
            }
        };
        if self.toast_armed.as_ref() == Some(&words) {
            return;
        }
        self.toast_armed = Some(words.clone());
        quarter_kit::pieces::leave_after(
            cx,
            move |k: &Kernel| k.toast_armed.as_ref() == Some(&words),
            |k, _| {
                k.notice = None;
                k.toast_armed = None;
            },
        );
    }
}

impl Render for Kernel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.open_kept_tabs(window, cx);
        self.keep_dock();
        self.leave_good_toast(cx);
        let t = self.theme.clone();
        let keys = |id: &str| self.keys.iter().find(|b| b.command == id).map(|b| b.keys.clone()).unwrap_or_default();
        quarter_kit::menu::keep(&self.menus, &t, quarter_kit::menu::menus(crate::workspace::COMMANDS.iter().filter(|x| crate::workspace::offered(x.0, self.project.is_some(), self.at_crash)).map(|(id, title)| (*id, *title, keys(id)))), cx);
        // F10 steps over a line while a program is being debugged, and at other times it goes to the menus, as in every app.
        // A program in a terminal has uses for it too, and a command that a person gave the key keeps it.
        let project = self.project.as_ref();
        let stepping = project.is_some_and(|p| p.debug.at_work());
        let in_terminal = project.is_some_and(|p| p.terms.iter().map(|x| &x.view).chain(p.agent.as_ref()).any(|v| v.read(cx).focus.is_focused(window)));
        let theirs = self.keys.iter().any(|b| b.keys == "f10" && b.command != "debug.over");
        let lend = !stepping && !in_terminal && !theirs && self.finder.is_none() && !self.is_covered();
        self.menus.update(cx, |m, _| m.lend_f10(lend));
        // A remembered size from a larger screen is held inside this window, as a drag would hold it.
        let (w, h) = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height));
        let z = &mut self.sizes;
        (z.left, z.right, z.below) = (dock::fit(z.left, 180., 0.4, w), dock::fit(z.right, 300., 0.6, w), dock::fit(z.below, 110., 0.7, h));
        // Where each panel should be. While an edge is dragged it follows the hand at once.
        let goals = [
            if self.side.is_some() { self.sizes.left + GRIP } else { 0. },
            if self.right_open { self.sizes.right + GRIP } else { 0. },
            if self.below.is_some() { self.sizes.below + GRIP } else { 0. },
        ];
        for (g, to) in self.slide.iter_mut().zip(goals) {
            if self.drag.is_some() { g.set(to) } else { g.go(to, cx) }
        }
        let [left, right, below] = self.slide.map(|g| g.now(window));
        let shown = self.side.unwrap_or(self.last_side);
        self.last_side = shown;
        if self.below.is_some() {
            self.last_below = self.below;
        }
        let crash = self.crash.as_ref().filter(|_| self.at_crash);
        let body = match &self.project {
            _ if crash.is_some() => div().flex().flex_1().min_w_0().min_h_0().bg(c(t.bg)).child(self.start_rail(cx)).child(div().flex().flex_1().min_w_0().min_h_0().pb_1p5().children(crash.map(|k| self.crash_page(k, cx)))).into_any_element(),
            None => self.welcome(window, cx).into_any_element(),
            Some(p) => div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .pr(px(scale::GAP))
                .pb(px(scale::GAP))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .when(left > 0.5, |d| d.child(div().flex().flex_none().justify_end().w(px(left)).h_full().overflow_hidden().child(self.side_panel(p, shown, cx)).child(self.grip(Edge::Left, cx))))
                        .child(
                            div().flex().flex_col().flex_1().min_w_0().min_h_0().child(self.middle(p, window, cx)).when_some(self.last_below.filter(|_| below > 0.5), |d, b| {
                                d.child(div().flex().flex_col().flex_none().h(px(below)).overflow_hidden().child(self.grip(Edge::Bottom, cx)).child(self.below_panel(p, b, cx)))
                            }),
                        )
                        .when(right > 0.5, |d| d.child(div().flex().flex_none().w(px(right)).h_full().overflow_hidden().child(self.grip(Edge::Right, cx)).child(self.right_panel(p, cx)))),
                )
                .into_any_element(),
        };
        let bar = match &self.project {
            _ if crash.is_some() => div().flex().flex_1().min_w_0().items_center().gap_1()
                .child(quarter_kit::titlebar::lead(&t, "kernel", "Hard fault analysis", self.menus.clone()))
                .child(control(button(&t, "crash-back", if self.project.is_some() { "Back to project" } else { "Back to start" }, None, Kind::Quiet, cx.listener(|k, _, _, cx| k.leave_crash(cx))), cx))
                .child(div().flex_1())
                .into_any_element(),
            Some(p) => self.top_bar(p, f32::from(window.viewport_size().width), cx).into_any_element(),
            None => div().flex().flex_1().min_w_0().items_center().pr(px(6.)).child(quarter_kit::titlebar::lead_home(&t, "kernel", "Kernel", self.menus.clone(), Some(self.home(cx)))).child(div().flex_1()).into_any_element(),
        };
        let open = self.project.is_some() && crash.is_none();
        let inside = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .child(title_bar(&t, window, bar))
            // An open project fills the window edge to edge: strip, panels and editor, split by lines.
            .child(div().debug_selector(|| "body".into()).flex().flex_1().min_h_0().when(open, |d| d.child(self.strip(cx))).child(body))
            .children(self.trust_bar(cx))
            .when(open, |d| d.children(self.toast(true, cx)).child(self.status_bar(cx)))
            .children(self.task_menu(cx))
            .when(!open, |d| d.children(self.toast(false, cx)))
            .when_some(self.dialog.as_ref(), |d, x| d.child(self.dialog(x, cx)))
            .children(self.finder_view(cx));
        div()
            .id("kernel")
            .role(Role::Application)
            .aria_label("Kernel")
            .key_context("Kernel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|k, r: &Run, w, cx| k.run_command(&r.0, w, cx)))
            .on_modifiers_changed(cx.listener(|k, e: &gpui::ModifiersChangedEvent, w, cx| {
                if k.shift.modifiers(&e.modifiers, std::time::Instant::now()) && k.finder.is_none() && k.dialog.is_none() {
                    k.open_finder("", w, cx);
                }
            }))
            // Caught before the editor or a terminal takes the key: Shift+Enter there is no press of Shift alone.
            .capture_key_down(cx.listener(|k, _: &gpui::KeyDownEvent, _, _| k.shift.other_key()))
            // The editor and the terminal had Tab before this, and keep it.
            .capture_key_down(cx.listener(Self::covered_key))
            .on_key_down(cx.listener(Self::window_key))
            .on_mouse_move(cx.listener(Self::drag_to))
            .on_mouse_up(MouseButton::Left, cx.listener(|k, _, _, cx| {
                if k.drag.take().is_some() {
                    k.keep_sizes();
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|k, files: &gpui::ExternalPaths, w, cx| {
                if k.at_crash && files.paths().iter().all(|p| p.is_file()) {
                    k.drop_on_crash(files.paths(), cx);
                } else if let Some(p) = files.paths().iter().find(|p| p.is_dir()) {
                    k.open_folder(&p.clone(), cx);
                } else if k.project.is_some() && !k.at_crash {
                    for f in files.paths().iter().filter(|f| f.is_file()) {
                        k.open_file(f, w, cx);
                    }
                } else if let Some(f) = files.paths().iter().find(|f| f.is_file() && !k.at_crash) {
                    // From the start page a file opens in the folder it is in, as one named at the start does.
                    k.bring = Some((f.clone(), None));
                    k.open_folder(f.parent().unwrap_or(f), cx);
                }
            }))
            .size_full()
            .text_color(c(t.ink))
            .font_family(t.font_ui)
            .text_size(px(scale::BODY))
            .line_height(relative(1.4))
            .child(quarter_kit::frame(&t, window, inside))
    }
}

#[cfg(test)]
mod tests {
    /// The window of an open project: what the kit gives every app, and the sizes of one scale.
    #[test]
    fn the_window_is_built_from_the_kit_and_keeps_to_the_scale() {
        let src = include_str!("view.rs");
        let view = src.split("#[cfg(test)]").next().unwrap();
        assert_eq!(quarter_kit::scale::off_scale(view), Vec::<String>::new(), "view.rs");
        assert!(view.contains("dock::strip("), "the tool strip is the kit's");
        assert!(view.contains("dock::grip("), "the edges are the kit's lines");
        assert!(view.contains("status::status_bar("), "the status bar is the kit's, with the build at its left");
        assert!(!view.contains("In development"), "the version is said, not a word for it");
        assert!(!view.contains("card(t)"), "regions are split by lines, not by cards");
    }

    /// The shell is the same as in every app: the kit's start with the heading Start, Settings once at the foot of the
    /// rail and never in the title bar, and the rail beside the hard fault page too.
    #[test]
    fn the_start_settings_and_rail_are_the_same_as_in_every_app() {
        let view = include_str!("view.rs").split("#[cfg(test)]").next().unwrap();
        let welcome = include_str!("welcome.rs").split("#[cfg(test)]").next().unwrap();
        assert!(welcome.contains("quarter_kit::pieces::welcome_with("), "the kit's start page");
        assert!(!welcome.contains("What are you building"), "the heading is Start");
        assert!(!welcome.contains("pieces::pill("), "grey buttons, not white pills");
        assert!(!view.contains("bar_buttons(") && !welcome.contains("bar_buttons("), "Settings is not in the title bar");
        assert_eq!(view.matches("\"rail-settings\"").count() + welcome.matches("\"rail-settings\"").count(), 2, "Settings at the foot of the start rail and of the project strip");
        assert!(view.contains(".child(self.start_rail(cx)).child("), "the hard fault page keeps the rail");
    }

    /// The tabs and Search everywhere are the kit's: one list of commands, files and repositories, opened with Shift
    /// twice. In a narrow window the search box shrinks to its sign, so it lies over nothing.
    #[test]
    fn tabs_and_search_everywhere_come_from_the_kit() {
        let view = include_str!("view.rs").split("#[cfg(test)]").next().unwrap();
        let work = include_str!("workspace.rs");
        assert!(view.contains("tabs::row(") && view.contains("tabs::tab("), "the editor's tabs");
        assert!(view.contains("everywhere::row("), "the rows of the list");
        assert!(work.contains("everywhere::search(") && work.contains("Found::Repo("), "commands and repositories in one search");
        assert!(view.contains("k.shift.modifiers(") && view.contains(".capture_key_down(cx.listener(|k, _: &gpui::KeyDownEvent, _, _| k.shift.other_key()))"), "Shift twice opens it, and every key is seen first");
        assert!(view.contains("room < WIDE"), "the narrow title bar");
        assert!(!view.contains(".w(px(380.))\n                    .h("), "no search box of a fixed width in every window");
    }

    /// What the window does with the keys, in the order a person presses them: Shift, Shift opens Search everywhere.
    /// Shift+Enter twice while typing does not, nor Ctrl+Shift.
    #[test]
    fn shift_twice_opens_search_everywhere_and_typing_does_not() {
        use gpui::Modifiers;
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |n| t0 + Duration::from_millis(n);
        let (shift, none, ctrl_shift) = (Modifiers::shift(), Modifiers::none(), Modifiers { control: true, shift: true, ..Modifiers::none() });
        let mut d = quarter_kit::everywhere::DoubleShift::default();
        let opened: Vec<bool> = [(shift, 0), (none, 70), (shift, 180), (none, 240)].iter().map(|(m, t)| d.modifiers(m, at(*t))).collect();
        assert_eq!(opened, [false, false, false, true]);
        // Typing: Shift held, Enter goes down (the window catches it first), Shift let go. Twice, quickly.
        let mut d = quarter_kit::everywhere::DoubleShift::default();
        for t in [0, 150] {
            assert!(!d.modifiers(&shift, at(t)));
            d.other_key();
            assert!(!d.modifiers(&none, at(t + 60)));
        }
        let mut d = quarter_kit::everywhere::DoubleShift::default();
        let chord = [(shift, 0), (none, 50), (shift, 100), (ctrl_shift, 120), (none, 160)];
        assert!(!chord.iter().any(|(m, t)| d.modifiers(m, at(*t))));
    }

    /// A header with a degree sign of one byte and a file that PowerShell wrote: both open, and the status bar names how they are
    /// written, not UTF-8.
    #[gpui::test]
    fn the_status_bar_names_the_encoding_of_the_file(cx: &mut gpui::TestAppContext) {
        use crate::filejobs::hands::*;
        let dir = project("status-encoding");
        std::fs::write(dir.join("latin.h"), b"/* \xb0C */\n").unwrap();
        std::fs::write(dir.join("wide.txt"), [0xff, 0xfe, b'h', 0, b'i', 0, 10, 0]).unwrap();
        let (k, cx) = open(cx, &dir);
        for (file, name) in [("file latin.h", "Windows-1252"), ("file wide.txt", "UTF-16"), ("file notes.txt", "UTF-8")] {
            click(cx, file);
            let words = k.read_with(cx, |k, cx| super::place_words(k.editor().expect("it opens in the editor").read(cx)));
            assert!(words.contains(&format!("     {name}     ")), "{file}: {words}");
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// The table of repositories reads in the same sizes, with lines between its rows.
    #[test]
    fn the_repository_table_keeps_to_the_scale() {
        let src = include_str!("welcome.rs");
        let table = src.split("fn fleet_card(").nth(1).unwrap().split("fn examples(").next().unwrap();
        assert_eq!(quarter_kit::scale::off_scale(table), Vec::<String>::new(), "welcome.rs, the repository table");
        assert!(!table.contains("card(t)"), "the table is a panel, not a card");
    }
}
