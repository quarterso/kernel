//! Where Kernel meets the other Quarter apps: a file one of them knows is told in that app's words, and opens
//! there when the app is on this computer. Nothing here needs the other app, or Quarter Hub, to be installed.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use kernel::told::{Since, told};
use quarter_explain::{Sort, Told};
use quarter_kit::FollowsFocus;
use quarter_kit::{Kind as Press, button, c, icon, small_title};
use quarter_link::Kind;
use quarter_shell::theme::{Accent, AppId};

use crate::state::{Kernel, Project};

/// A file in a tab that another app knows.
pub struct Known {
    pub kind: Kind,
    /// What differs from the last commit. `None` until it was looked at, or when nothing does.
    pub since_commit: Option<Told>,
    pub open: bool,
}

pub fn app_icon(a: AppId) -> &'static str {
    match a {
        AppId::Voltage => "voltage",
        AppId::Pilot => "pilot",
        AppId::Statics => "statics",
        AppId::Entropy => "entropy",
        AppId::Control => "control",
        AppId::Wave => "wave",
        AppId::Kernel => "kernel",
        AppId::Hub => "hub",
    }
}

impl Kernel {
    pub fn app_look(&self, a: AppId) -> Accent {
        a.accent(self.theme.mode)
    }

    /// Reads what changed in an open file since the last commit, if another app knows such files.
    pub fn look_at_known(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let Some(rel) = p.relative(path) else { return };
        let (root, file, same): (PathBuf, PathBuf, PathBuf) = (p.root.clone(), path.into(), path.into());
        self.ask(
            cx,
            move || kernel::told::known(&file).map(|k| (k, told(&root, &rel, &Since::Commit, None))),
            move |k, out, _| {
                let Some(tab) = k.project.as_mut().and_then(|p| p.tabs.iter_mut().find(|t| t.path == same)) else { return };
                let open = tab.known.as_ref().is_some_and(|x| x.open);
                tab.known = out.map(|(kind, since_commit)| Known { kind, since_commit, open });
            },
        );
    }

    /// A button for each other Quarter app that opens this file, when it is on this computer.
    fn open_there(&self, id: &'static str, app: AppId, path: PathBuf, cx: &Context<Self>) -> Option<AnyElement> {
        let there = self.suite.iter().find(|i| i.app == app && app != AppId::Kernel)?.clone();
        Some(
            button(&self.theme, id, format!("Open in {}", app.name()), Some("arrow-up-right"), Press::Quiet, cx.listener(move |k, _, _, cx| {
                match quarter_link::open(&there, &path, None) {
                    Ok(()) => k.say(format!("Opened {} in {}.", path.display(), there.app.name()), true),
                    Err(e) => k.tell("It was not opened.", Some(e)),
                }
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    /// The strip above a file another app knows: what it is, and what changed since the last commit.
    pub fn known_strip(&self, p: &Project, ix: usize, cx: &Context<Self>) -> Option<Div> {
        let t = &self.theme;
        let tab = p.tabs.get(ix)?;
        let k = tab.known.as_ref()?;
        let (app, look) = (k.kind.app(), self.app_look(k.kind.app()));
        let path = tab.path.clone();
        let said = k.since_commit.as_ref().map(|x| if x.refused.is_some() { "changed, and not readable as one".to_string() } else { format!("{} since the last commit", x.headline) });
        Some(
            div().flex().flex_col().flex_none()
                .child(
                    div().flex().items_center().gap_2().h(px(34.)).pl_3().pr_1p5().bg(c(look.soft))
                        .child(icon(app_icon(app), 15., c(look.accent)))
                        .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(c(look.ink)).child(upper(k.kind.name())))
                        .child(div().flex_1().min_w_0().truncate().text_color(c(t.ink_2)).child(said.unwrap_or_default()))
                        .when(k.since_commit.is_some(), |d| {
                            d.child(button(t, "known-more", if k.open { "Hide" } else { "Show what changed" }, None, Press::Quiet, cx.listener(move |k, _, _, cx| {
                                if let Some(x) = k.project.as_mut().and_then(|p| p.tabs.get_mut(ix)).and_then(|t| t.known.as_mut()) {
                                    x.open = !x.open;
                                }
                                cx.notify();
                            })))
                        })
                        .children(self.open_there("known-open", app, path, cx)),
                )
                .when(k.open, |d| d.children(k.since_commit.as_ref().map(|x| self.told_lines(x, 260.)))),
        )
    }

    /// What another app's engine says about the file whose diff is on screen.
    pub fn told_panel(&self, p: &Project, cx: &Context<Self>) -> Option<Div> {
        let t = &self.theme;
        let (path, x) = p.told.as_ref().filter(|(f, _)| Some(f) == p.file.as_ref())?;
        let app = AppId::ALL.into_iter().find(|a| a.name() == x.by)?;
        let look = self.app_look(app);
        Some(
            div().flex().flex_col().flex_none()
                .child(
                    div().flex().items_center().gap_2().h(px(36.)).pl_4().pr_2().bg(c(look.soft))
                        .child(icon(app_icon(app), 15., c(look.accent)))
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(c(look.ink)).child(if x.refused.is_some() { format!("{} could not compare this {}", x.by, x.file) } else { x.headline.clone() }))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(format!("{}, read by {}", x.file, x.by)))
                        .children(self.open_there("told-open", app, p.root.join(path), cx)),
                )
                .child(self.told_lines(x, 230.)),
        )
    }

    fn told_lines(&self, x: &Told, tall: f32) -> impl IntoElement {
        let t = &self.theme;
        let mono = |text: &str, ink: &'static str| div().flex_1().min_w_0().truncate().font_family(t.font_mono).text_size(px(12.)).text_color(c(ink)).child(SharedString::from(text.to_string()));
        div().id("told-lines").flex().flex_col().max_h(px(tall)).overflow_y_scroll().follows_focus().py_1()
            .children(x.refused.iter().map(|e| div().px_4().py_1().text_color(c(t.ink_2)).child(format!("{e}. Its lines are below."))))
            .children(x.lines.iter().map(|l| {
                let (sign, ink) = match l.sort {
                    Sort::Added => ("+", t.added_ink),
                    Sort::Removed => ("-", t.removed_ink),
                    Sort::Changed => ("~", t.changed_ink),
                    Sort::Look => ("·", t.ink_3),
                };
                div().flex().flex_none().items_center().gap_2().min_h(px(23.)).px_4()
                    .child(div().flex_none().w(px(10.)).font_family(t.font_mono).text_color(c(ink)).child(sign))
                    .child(div().flex_none().w(px(150.)).truncate().font_weight(FontWeight::MEDIUM).child(l.what.clone()))
                    .child(div().flex_none().w(px(104.)).truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(if l.field == quarter_explain::PLAIN { String::new() } else { l.field.clone() }))
                    .child(mono(&l.before, if l.sort == Sort::Look { t.ink_2 } else { t.removed_ink }))
                    .child(div().flex_none().w(px(14.)).when(!l.before.is_empty() && !l.after.is_empty(), |d| d.child(icon("arrow-right", 12., c(t.ink_3)))))
                    .child(mono(&l.after, if l.sort == Sort::Look { t.ink_2 } else { t.added_ink }))
            }))
            .when(x.more > 0, |d| d.child(div().px_4().py_1().text_size(px(12.)).text_color(c(t.ink_3)).child(format!("And {} more.", x.more))))
            .when(!x.not_checked.is_empty(), |d| {
                d.child(div().px_4().pt_1p5().child(small_title(t, "Good to know")))
                    .children(x.not_checked.iter().map(|n| div().px_4().py_0p5().text_size(px(12.)).text_color(c(t.ink_2)).child(n.clone())))
            })
    }
}

pub fn upper(s: &str) -> String {
    let mut ch = s.chars();
    ch.next().map(|f| f.to_uppercase().chain(ch).collect()).unwrap_or_default()
}
