//! Two versions side by side: a release, a day, the folder as it is now, or an older copy in another folder. The person
//! picks them by the names that they know, and `whole` shows the review. `kernel::release` does the work.

use std::sync::Arc;

use gpui::{AnyElement, Context, Div, Entity, FontWeight, PathPromptOptions, Role, SharedString, Window, div, prelude::*, px};
use kernel::release::{self, Choices, Version};
use quarter_kit::FollowsFocus;
use quarter_kit::input::{Input, InputEvent};
use quarter_kit::{Kind, button, c, icon, icon_button, message, small_title};

use crate::state::{Kernel, Project, Tab};

/// More than this is not listed. Typing a part of a name brings up the rest.
const MOST: usize = 120;

pub struct Release {
    /// Nothing while the history is read. An error says what to do instead.
    choices: Option<Result<Arc<Choices>, String>>,
    pub before: Option<Version>,
    pub after: Version,
    /// The list is open for the version before, or for the one after.
    pub picking: Option<bool>,
    pub word: Entity<Input>,
    /// Why what was typed is no version.
    bad: Option<String>,
    /// Why the two could not be compared.
    pub failed: Option<String>,
}

impl Release {
    pub fn span(&self) -> Option<String> {
        Some(release::span(&self.before.as_ref()?.name, &self.after.name))
    }
}

impl Kernel {
    /// Opens the review of two versions. Without words it takes what most people want: the last release and now.
    pub fn open_release(&mut self, words: Option<String>, cx: &mut Context<Self>) {
        let theme = self.theme.clone();
        let Some(p) = &mut self.project else { return };
        p.tab = Tab::Changes;
        if p.release.is_some() {
            return cx.notify();
        }
        let word = cx.new(|cx| Input::new("A release, or a date such as 2024-03-01", theme, cx));
        cx.subscribe(&word, |k: &mut Self, _, e, cx| match e {
            InputEvent::Enter { .. } => k.pick_typed(cx),
            InputEvent::Escape => k.close_list(cx),
            _ => cx.notify(),
        })
        .detach();
        p.release = Some(Release { choices: None, before: None, after: release::now(), picking: None, word, bad: None, failed: None });
        p.whole.clear();
        let root = p.root.clone();
        let same = root.clone();
        let work = move || {
            let all = release::choices(&root)?;
            let pair = match words.as_deref().filter(|w| !w.is_empty()) {
                None => Ok(release::usual(&root, &all)),
                Some(w) => {
                    let (a, b) = w.split_once("..").unwrap_or((w, "now"));
                    release::find(&root, &all, a).and_then(|a| Ok((Some(a), release::find(&root, &all, b)?)))
                }
            };
            Ok((all, pair))
        };
        self.ask(cx, work, move |k, out: Result<_, String>, cx| {
            let Some(r) = k.project.as_mut().filter(|p| p.root == same).and_then(|p| p.release.as_mut()) else { return };
            match out {
                Ok((all, pair)) => {
                    r.choices = Some(Ok(Arc::new(all)));
                    match pair {
                        Ok((a, b)) => (r.before, r.after) = (a, b),
                        Err(e) => (r.bad, r.picking) = (Some(e), Some(true)),
                    }
                    if r.before.is_none() {
                        r.picking = Some(true);
                    }
                }
                Err(e) => r.choices = Some(Err(e)),
            }
            k.review_whole(cx);
        });
        cx.notify();
    }

    /// Back to the checkpoints and the last commit.
    fn leave_release(&mut self, cx: &mut Context<Self>) {
        self.keep_reason(cx);
        if let Some(p) = &mut self.project {
            p.release = None;
            p.whole.clear();
        }
        self.review_whole(cx);
        cx.notify();
    }

    fn close_list(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = self.project.as_mut().and_then(|p| p.release.as_mut()) {
            (r.picking, r.bad) = (None, None);
        }
        cx.notify();
    }

    fn open_list(&mut self, before: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.project.as_mut().and_then(|p| p.release.as_mut()) else { return };
        r.picking = (r.picking != Some(before)).then_some(before);
        r.bad = None;
        let word = r.word.clone();
        word.update(cx, |i, cx| i.set("", cx));
        window.focus(&word.read(cx).focus.clone(), cx);
        cx.notify();
    }

    fn set_version(&mut self, before: bool, v: Version, cx: &mut Context<Self>) {
        self.keep_reason(cx);
        let Some(p) = &mut self.project else { return };
        let Some(r) = &mut p.release else { return };
        if before {
            r.before = Some(v);
        } else {
            r.after = v;
        }
        (r.picking, r.bad, r.failed) = (None, None, None);
        p.whole.clear();
        self.review_whole(cx);
        cx.notify();
    }

    fn pick_typed(&mut self, cx: &mut Context<Self>) {
        let Some(p) = &self.project else { return };
        let Some((r, before)) = p.release.as_ref().and_then(|r| Some((r, r.picking?))) else { return };
        let Some(Ok(all)) = r.choices.clone() else { return };
        let (root, word) = (p.root.clone(), r.word.read(cx).text().to_string());
        self.ask(cx, move || release::find(&root, &all, &word), move |k, out, cx| match out {
            // The older one has to be a version of its own.
            Ok(v) if before && v.at.is_none() => k.bad_word("The folder as it is now cannot be the version before. Select an older version.".into()),
            Ok(v) => k.set_version(before, v, cx),
            Err(e) => k.bad_word(e),
        });
    }

    fn bad_word(&mut self, e: String) {
        if let Some(r) = self.project.as_mut().and_then(|p| p.release.as_mut()) {
            r.bad = Some(e);
        }
    }

    fn swap_versions(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.project.as_ref().and_then(|p| p.release.as_ref()) else { return };
        let Some(old) = r.before.clone().filter(|_| r.after.at.is_some()) else { return };
        let new = r.after.clone();
        if let Some(r) = self.project.as_mut().and_then(|p| p.release.as_mut()) {
            r.before = Some(new);
        }
        self.set_version(false, old, cx);
    }

    /// The way without a history: the older version lies in a folder of its own.
    fn ask_old_folder(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Use as older version".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(old) = paths.into_iter().next() else { return };
            this.update(cx, |k, cx| {
                if k.project.as_ref().is_some_and(|p| p.root == old || p.root.starts_with(&old) || old.starts_with(&p.root)) {
                    k.tell("Select a different folder.", Some("The older copy must be outside this project.".into()));
                    return cx.notify();
                }
                // The folder that is open is the newer one.
                if let Some(r) = k.project.as_mut().and_then(|p| p.release.as_mut()) {
                    r.after = release::now();
                }
                k.set_version(true, release::folder(&old), cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn release_page(&self, p: &Project, r: &Release, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let history = matches!(r.choices, Some(Ok(_)));
        let side = |id: &'static str, label: &'static str, v: Option<&Version>, before: bool| {
            let on = r.picking == Some(before);
            let name = v.map_or("Select…".to_string(), |v| v.name.clone());
            let day = v.filter(|v| !v.day.is_empty() && !v.name.ends_with(v.day.get(..4).unwrap_or("-"))).map(|v| v.day.clone());
            div().flex().flex_col().min_w_0().gap_0p5()
                .child(div().text_size(px(11.5)).text_color(c(t.ink_3)).child(label))
                .child(
                    quarter_kit::reach(t, div().id(id)).role(Role::Button).aria_label(SharedString::from(format!("{label}: {name}"))).flex().items_center().gap_2().h(px(32.)).px_2p5().rounded_full().bg(c(if on { t.action_soft } else { t.surface })).when(history, |d| d.cursor_pointer().hover(|h| h.bg(c(t.surface_hover))).on_click(cx.listener(move |k, _, w, cx| k.open_list(before, w, cx))))
                        .child(div().min_w_0().max_w(px(260.)).truncate().font_weight(FontWeight::MEDIUM).child(name))
                        .children(day.map(|d| div().flex_none().text_size(px(12.)).text_color(c(t.ink_3)).child(d)))
                        .when(history, |d| d.child(icon("chevron-down", 13., c(t.ink_3)))),
                )
        };
        let head = div().flex().flex_none().flex_wrap().items_end().gap_3().px_4().py_3()
            .child(side("release-before", "Version before", r.before.as_ref(), true))
            .child(div().pb_2().child(icon("arrow-right", 15., c(t.ink_3))))
            .child(side("release-after", "Version after", Some(&r.after), false))
            .when(r.after.at.is_some() && r.before.is_some(), |d| d.child(button(t, "release-swap", "Swap", None, Kind::Quiet, cx.listener(|k, _, _, cx| k.swap_versions(cx)))))
            .child(button(t, "release-folder", "Older folder…", Some("folder"), Kind::Quiet, cx.listener(|k, _, _, cx| k.ask_old_folder(cx))))
            .child(div().flex_1())
            .child(icon_button(t, "release-close", "x", "Back to checkpoints".to_string(), false, cx.listener(|k, _, _, cx| k.leave_release(cx))));
        let page = div().flex().flex_col().flex_1().min_h_0().child(head);
        let below = match (&r.choices, r.picking, &r.before) {
            (None, ..) => message(t, "history", "Reading history", &[], None).into_any_element(),
            (Some(Ok(all)), Some(before), _) => self.version_list(r, all, before, cx),
            (Some(Err(e)), _, None) => message(t, "folder", "Select the older version", std::slice::from_ref(e), Some(button(t, "release-folder-2", "Older folder…", Some("folder"), Kind::Primary, cx.listener(|k, _, _, cx| k.ask_old_folder(cx))).into_any_element())).into_any_element(),
            (_, _, None) => message(t, "history", "Select the older version", &["There is only one version here.".into()], None).into_any_element(),
            _ if r.failed.is_some() => message(t, "alert", "Could not compare the two versions", r.failed.as_slice(), None).into_any_element(),
            _ if p.whole.machine.as_ref().is_some_and(|m| m.parts.is_empty()) => message(t, "equal", "No files changed", &["The two versions have the same files. Select a different version.".into()], None).into_any_element(),
            _ => self.whole_page(p, &self.review_span_text(p), cx),
        };
        page.child(below).into_any_element()
    }

    fn version_list(&self, r: &Release, all: &Arc<Choices>, before: bool, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let word = r.word.read(cx).text().trim().to_lowercase();
        let fits = |v: &&Version| word.is_empty() || [&v.name, &v.day, &v.about].iter().any(|s| s.to_lowercase().contains(&word));
        let now = (!before).then(release::now);
        let groups = [("", now.iter().filter(fits).collect::<Vec<_>>()), ("Releases", all.releases.iter().filter(fits).collect()), ("Dates with changes", all.days.iter().filter(fits).collect())];
        let mut n = 0usize;
        let mut rows: Vec<AnyElement> = vec![];
        for (title, list) in groups {
            if !title.is_empty() && !list.is_empty() {
                rows.push(div().flex_none().px_4().pt_3().pb_1().child(small_title(t, title)).into_any_element());
            }
            let more = list.len().saturating_sub(MOST);
            for v in list.into_iter().take(MOST) {
                n += 1;
                let pick = v.clone();
                let line: Div = div().flex().flex_1().min_w_0().items_center().gap_3()
                    .child(div().flex_none().w(px(230.)).truncate().font_weight(FontWeight::MEDIUM).child(v.name.clone()))
                    .child(div().flex_none().w(px(84.)).text_size(px(12.)).text_color(c(t.ink_3)).child(v.day.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_color(c(t.ink_2)).child(v.about.clone()));
                rows.push(quarter_kit::reach(t, div().id(("version", n))).role(Role::ListItem).aria_label(SharedString::from(v.name.clone())).flex().flex_none().items_center().h(px(30.)).px_4().cursor_pointer().hover(|h| h.bg(c(t.surface_hover))).child(line).on_click(cx.listener(move |k, _, _, cx| k.set_version(before, pick.clone(), cx))).into_any_element());
            }
            if more > 0 {
                rows.push(div().flex_none().px_4().py_1().text_size(px(12.)).text_color(c(t.ink_3)).child(format!("{more} more. Type part of the name, or a date.")).into_any_element());
            }
        }
        div().flex().flex_col().flex_1().min_h_0()
            .child(div().flex().flex_none().items_center().h(px(36.)).mx_4().mt_3().px_3().rounded_lg().bg(crate::view::soft(t)).child(r.word.clone()))
            .children(r.bad.as_ref().map(|e| div().flex_none().mx_4().mt_2().text_size(px(12.5)).text_color(c(t.removed_ink)).child(e.clone())))
            .children(all.note.as_ref().map(|e| div().flex_none().mx_4().mt_2().text_size(px(12.5)).text_color(c(t.changed_ink)).child(e.clone())))
            .when(n == 0, |d| d.child(div().flex_none().mx_4().mt_3().text_color(c(t.ink_2)).child("No match in the list. If this is a date, press Enter to use the last change before it.")))
            .child(div().id("versions").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().follows_focus().pb_4().children(rows))
            .into_any_element()
    }
}
