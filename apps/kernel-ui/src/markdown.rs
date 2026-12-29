//! A Markdown file in the window: its source, the page beside it as it reads, and which of the two are shown. What
//! the page is made of, and where a link may go, is `kernel::markdown`. Nothing here loads a picture or runs anything.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, Entity, FocusHandle, FontStyle, FontWeight, HighlightStyle, InteractiveText, ListAlignment,
    ListOffset, ListState, SharedString, StrikethroughStyle, StyledText, UnderlineStyle, Window, div, list, prelude::*, px,
};
use kernel::markdown::{CODE_LINES, Doc, Kind, MAX_COLUMNS, Rich, Style, Target};
use quarter_kit::{c, scale};

use crate::editor::Editor;
use crate::state::Kernel;

/// Which sides of a Markdown file are shown. There is no way to show neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Source,
    Both,
    Preview,
}

const PANES: [Pane; 3] = [Pane::Source, Pane::Both, Pane::Preview];
/// The setting that keeps the choice.
const CHOICE: &str = "editor.markdown";

impl Pane {
    fn kept(self) -> &'static str {
        match self {
            Pane::Source => "source",
            Pane::Both => "split",
            Pane::Preview => "preview",
        }
    }
}

pub struct MarkdownView {
    editor: Entity<Editor>,
    pub doc: Arc<Doc>,
    /// The version of the text that `doc` was read from.
    version: Option<u64>,
    reading: bool,
    pub list: ListState,
    /// The line of the source that both sides were put at last.
    line: usize,
    /// The source is shown for now though the choice is the preview alone: the person was sent to a line in it.
    pub peek: bool,
    pub focus: FocusHandle,
}

impl MarkdownView {
    fn new(editor: Entity<Editor>, cx: &mut Context<Self>) -> Self {
        // Each change of the text and each scroll of the source is a notice from the editor.
        cx.observe(&editor, |m, _, cx| {
            m.read(cx);
            m.follow(cx);
        })
        .detach();
        let list = ListState::new(0, ListAlignment::Top, px(300.));
        let me = cx.entity().downgrade();
        // The list is in use while it calls this, and what it hands over is where it was before the move. So the place
        // is asked for once the event is done.
        list.set_scroll_handler(move |_, _, cx| {
            let me = me.clone();
            cx.defer(move |cx| _ = me.update(cx, |m, cx| m.scrolled(m.list.logical_scroll_top().item_ix, cx)));
        });
        let mut this = MarkdownView { editor, doc: Arc::default(), version: None, reading: false, list, line: 0, peek: false, focus: cx.focus_handle() };
        this.read(cx);
        this
    }

    /// Reads the newest text away from the window's thread. One at a time; what was typed meanwhile is read after.
    fn read(&mut self, cx: &mut Context<Self>) {
        let buffer = &self.editor.read(cx).buffer;
        let version = buffer.version();
        if self.reading || self.version == Some(version) {
            return;
        }
        self.reading = true;
        let text = buffer.text();
        cx.spawn(async move |this, cx| {
            let doc = cx.background_spawn(async move { kernel::markdown::read(&text) }).await;
            _ = this.update(cx, |m, cx| {
                m.reading = false;
                m.version = Some(version);
                m.show(doc);
                m.read(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts a new reading in place. Only the pieces that differ are drawn anew, so the page stays where it was.
    fn show(&mut self, doc: Doc) {
        let (old, new) = (&self.doc.blocks, &doc.blocks);
        let same = |a: &kernel::markdown::Block, b: &kernel::markdown::Block| a.kind == b.kind && a.depth == b.depth && a.quote == b.quote;
        let head = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
        let most = old.len().min(new.len()) - head;
        let tail = old.iter().rev().zip(new.iter().rev()).take(most).take_while(|(a, b)| same(a, b)).count();
        let first = old.is_empty();
        let at = self.list.logical_scroll_top();
        self.list.splice(head..old.len() - tail, new.len() - head - tail);
        // Nothing above the place changed, so it stays. The list alone would move past what was put in right here,
        // and a long file would open at its end.
        if at.item_ix <= head {
            self.list.scroll_to(at);
        }
        self.doc = Arc::new(doc);
        if first && self.line > 0 {
            self.seek();
        }
    }

    fn seek(&self) {
        let item_ix = self.doc.blocks.partition_point(|b| b.line <= self.line).saturating_sub(1);
        self.list.scroll_to(ListOffset { item_ix, offset_in_item: px(0.) });
    }

    /// The source moved: the page goes along.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let top = self.editor.read(cx).top_line();
        if top != self.line {
            self.line = top;
            self.seek();
            cx.notify();
        }
    }

    /// The page moved to the piece `at`: the source goes along.
    fn scrolled(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(line) = self.doc.blocks.get(at).map(|b| if at == 0 { 0 } else { b.line }) else { return };
        self.line = self.editor.update(cx, |e, cx| e.show_top(line, cx));
    }

    /// To the heading that a link of the page names.
    fn show_heading(&mut self, name: &str, cx: &mut Context<Self>) {
        let found = self.doc.blocks.iter().position(|b| matches!(&b.kind, Kind::Heading(_, r) if kernel::markdown::slug(&r.text) == name));
        if let Some(at) = found {
            self.list.scroll_to(ListOffset { item_ix: at, offset_in_item: px(0.) });
            self.scrolled(at, cx);
            cx.notify();
        }
    }
}

impl Kernel {
    pub fn make_markdown(&mut self, editor: Entity<Editor>, cx: &mut Context<Self>) -> Entity<MarkdownView> {
        let view = cx.new(|cx| MarkdownView::new(editor, cx));
        cx.observe(&view, |_, _, cx| cx.notify()).detach();
        view
    }

    /// The page of the tab in front, when that is a Markdown file.
    pub fn markdown_view(&self) -> Option<&Entity<MarkdownView>> {
        let p = self.project.as_ref()?;
        match p.tab {
            crate::state::Tab::File(ix) => p.tabs.get(ix)?.markdown.as_ref(),
            _ => None,
        }
    }

    pub fn pane(&self, view: &Entity<MarkdownView>, cx: &gpui::App) -> Pane {
        match quarter_kit::prefs(cx).choice(CHOICE) {
            "source" => Pane::Source,
            "preview" if view.read(cx).peek => Pane::Both,
            "preview" => Pane::Preview,
            _ => Pane::Both,
        }
    }

    /// Where the keys go when only the page is shown.
    pub fn preview_focus(&self, cx: &gpui::App) -> Option<FocusHandle> {
        let v = self.markdown_view()?;
        (self.pane(v, cx) == Pane::Preview).then(|| v.read(cx).focus.clone())
    }

    /// Something is about to happen in the text: with the page alone in front, the source comes back beside it.
    pub fn show_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.markdown_view().cloned().filter(|v| self.pane(v, cx) == Pane::Preview) else { return };
        v.update(cx, |v, cx| {
            v.peek = true;
            cx.notify();
        });
        self.focus_middle(window, cx);
        cx.notify();
    }

    /// Shows these sides, and keeps the choice for every Markdown file.
    pub fn set_markdown(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.markdown_view().cloned() else { return };
        v.update(cx, |v, _| v.peek = false);
        if let Err(e) = quarter_kit::settings::set(CHOICE, serde_json::json!(pane.kept()), cx) {
            self.tell("The choice was not kept.", Some(e));
        }
        self.focus_middle(window, cx);
        cx.notify();
    }

    /// The key's turn: both sides, the page alone, the source alone.
    pub fn next_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.markdown_view() else {
            return self.tell("Open a Markdown file first.", None);
        };
        let next = match self.pane(v, cx) {
            Pane::Both => Pane::Preview,
            Pane::Preview => Pane::Source,
            Pane::Source => Pane::Both,
        };
        self.set_markdown(next, window, cx);
    }

    /// A person pressed a link of the page.
    pub fn follow_link(&mut self, from: &Path, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.project.as_ref().map(|p| p.root.clone()) else { return };
        match kernel::markdown::target(&root, from, address) {
            Target::Web(url) => cx.open_url(&url),
            Target::File(path) => self.open_file(&path, window, cx),
            Target::Heading(name) => {
                if let Some(v) = self.markdown_view().cloned() {
                    v.update(cx, |v, cx| v.show_heading(&name, cx));
                }
            }
            Target::Refused(why) => self.tell("The link was not opened.", Some(why.into())),
        }
        cx.notify();
    }

    /// The source and the page of one file, with the buttons that choose between them.
    pub fn markdown_panes(&self, editor: &Entity<Editor>, view: &Entity<MarkdownView>, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let pane = self.pane(view, cx);
        let on = PANES.iter().position(|p| *p == pane).unwrap_or(1);
        let me = cx.entity().downgrade();
        let head = div().flex().flex_none().justify_end().px_3().py_1()
            .child(quarter_kit::pieces::text_segments(t, "md-panes", &["Source", "Both", "Preview"], on, on as f32, 72., move |i, w, cx| {
                _ = me.update(cx, |k, cx| k.set_markdown(PANES[i], w, cx))
            }));
        let body = div().flex().flex_1().min_h_0()
            .when(pane != Pane::Preview, |d| d.child(div().debug_selector(|| "md source".into()).flex().flex_1().min_w_0().min_h_0().child(editor.clone())))
            .when(pane == Pane::Both, |d| d.child(div().flex_none().w(px(scale::LINE)).h_full().bg(c(t.line))))
            .when(pane != Pane::Source, |d| d.child(self.markdown_page(view, cx)));
        div().flex().flex_col().flex_1().min_h_0().child(head).child(body).into_any_element()
    }

    fn markdown_page(&self, view: &Entity<MarkdownView>, cx: &Context<Self>) -> Div {
        let t = &self.theme;
        let v = view.read(cx);
        let (doc, state) = (v.doc.clone(), v.list.clone());
        let from = v.editor.read(cx).path.clone();
        let cut = doc.cut.clone().map(|why| {
            div().debug_selector(|| "md cut".into()).flex_none().mx_3().mt_2().p_2().rounded_md().bg(c(t.changed_bg)).text_color(c(t.changed_ink)).text_size(px(scale::LABEL))
                .child(format!("{why} The source has the whole file."))
        });
        let rows = list(state, cx.processor(move |k: &mut Kernel, ix: usize, _: &mut Window, cx: &mut Context<Kernel>| k.markdown_block(&doc, ix, &from, cx)));
        div().flex().flex_col().flex_1().min_w_0().min_h_0()
            .child(
                div().debug_selector(|| "md preview".into()).flex().flex_col().flex_1().min_h_0().key_context("markdown").track_focus(&v.focus)
                    .children(cut)
                    .child(div().flex_1().min_h_0().py_2().child(rows.size_full())),
            )
    }

    fn markdown_block(&self, doc: &Doc, ix: usize, from: &Path, cx: &Context<Self>) -> AnyElement {
        let Some(b) = doc.blocks.get(ix) else { return div().into_any_element() };
        let t = &self.theme;
        let words = |n: usize, r: &Rich| self.markdown_words(ix * MAX_COLUMNS + n, r, from, cx);
        let body = match &b.kind {
            Kind::Heading(level, r) => {
                let size = match level {
                    1 => scale::DISPLAY,
                    2 => scale::HEAD,
                    3 => scale::TITLE,
                    _ => scale::BODY,
                };
                div().pt_3().pb_1().text_size(px(size)).font_weight(FontWeight::SEMIBOLD).child(words(0, r))
            }
            Kind::Text(r) => div().py_1().child(words(0, r)),
            Kind::Item(mark, r) => div().flex().gap_2().py_0p5()
                .child(div().flex_none().min_w(px(18.)).text_color(c(t.ink_3)).child(mark.clone()))
                .child(div().flex_1().min_w_0().child(words(0, r))),
            Kind::Code(text) | Kind::Html(text) => {
                // A long block is several pieces that read as one.
                let code = |at: Option<usize>| at.and_then(|i| doc.blocks.get(i)).is_some_and(|x| matches!(x.kind, Kind::Code(_) | Kind::Html(_)) && x.line == b.line + CODE_LINES);
                div().px_3().bg(c(t.surface_sunken)).font_family(t.font_mono).text_size(px(scale::LABEL))
                    .when(matches!(b.kind, Kind::Html(_)), |d| d.text_color(c(t.ink_3)))
                    .pt_1()
                    .when(!code(Some(ix + 1)), |d| d.pb_1())
                    .child(SharedString::from(text.clone()))
            }
            Kind::Row { cells, head } => div().flex()
                .when(ix % 2 == 1, |d| d.bg(c(t.surface_hover)))
                .when(*head, |d| d.bg(c(t.surface_sunken)).font_weight(FontWeight::SEMIBOLD))
                .children(cells.iter().enumerate().map(|(n, r)| div().flex_1().min_w_0().px_2().py_1().child(words(n, r)))),
            Kind::Rule => div().py_3().child(div().h(px(scale::LINE)).bg(c(t.line))),
        };
        let body = match b.quote {
            0 => body,
            _ => div().bg(c(t.surface_sunken)).pl_3().text_color(c(t.ink_2)).child(body),
        };
        div().debug_selector(move || format!("md {ix}")).w_full().px_4().when(b.depth > 0, |d| d.pl(px(16. + 20. * b.depth.min(8) as f32))).child(body).into_any_element()
    }

    /// Words with their looks. A link shows where it goes under the pointer and is followed only by a press.
    fn markdown_words(&self, key: usize, r: &Rich, from: &Path, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let mut cuts: Vec<usize> = r.styles.iter().map(|x| &x.0).chain(r.links.iter().map(|x| &x.0)).flat_map(|x| [x.start, x.end]).collect();
        cuts.sort_unstable();
        cuts.dedup();
        let (mut looks, mut mono) = (vec![], vec![]);
        for w in cuts.windows(2) {
            let (from, to) = (w[0], w[1]);
            let style = r.styles.get(r.styles.partition_point(|x| x.0.end <= from)).filter(|x| x.0.start <= from).map_or(Style::default(), |x| x.1);
            let link = r.links.get(r.links.partition_point(|x| x.0.end <= from)).is_some_and(|x| x.0.start <= from);
            if style == Style::default() && !link {
                continue;
            }
            if style.code {
                mono.push((from..to, SharedString::from(t.font_mono)));
            }
            looks.push((from..to, HighlightStyle {
                color: if link { Some(c(t.action)) } else { style.faint.then(|| c(t.ink_3)) },
                font_weight: style.bold.then_some(FontWeight::BOLD),
                font_style: style.italic.then_some(FontStyle::Italic),
                background_color: style.code.then(|| c(t.surface_sunken)),
                underline: link.then(|| UnderlineStyle { thickness: px(1.), ..Default::default() }),
                strikethrough: style.strike.then(|| StrikethroughStyle { thickness: px(1.), ..Default::default() }),
                ..Default::default()
            }));
        }
        let text = StyledText::new(SharedString::from(r.text.clone())).with_highlights(looks).with_font_family_overrides(mono);
        let holder = div().debug_selector(move || format!("md text {key}")).w_full().min_w_0();
        if r.links.is_empty() {
            return holder.child(text).into_any_element();
        }
        let ranges: Vec<_> = r.links.iter().map(|x| x.0.clone()).collect();
        let addresses: Vec<String> = r.links.iter().map(|x| x.1.clone()).collect();
        let (shown, theme, me, from): (_, _, _, PathBuf) = (r.links.clone(), t.clone(), cx.entity().downgrade(), from.to_path_buf());
        let text = InteractiveText::new(("md-text", key), text)
            .on_click(ranges, move |i, window, cx| {
                if let Some(address) = addresses.get(i) {
                    _ = me.update(cx, |k, cx| k.follow_link(&from, address, window, cx));
                }
            })
            .tooltip(move |at, _, cx| shown.iter().find(|x| x.0.contains(&at)).map(|x| quarter_kit::tip(x.1.clone(), &theme, cx)));
        holder.cursor_pointer().child(text).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filejobs::hands::*;
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};
    use quarter_settings::Settings;

    /// The settings of one test, in a folder of its own, so that a choice made here is no other test's.
    fn own_settings(cx: &mut VisualTestContext, at: &Path) {
        std::fs::create_dir_all(at).unwrap();
        std::fs::write(at.join("settings.json"), r#"{"motion":"less"}"#).unwrap();
        cx.update(|_, cx| {
            cx.set_global(quarter_kit::settings::Prefs(Settings::open(Some(at), "Kernel", kernel::prefs::PAGES)));
            crate::bind(&crate::keys(cx), cx);
        });
        cx.run_until_parked();
    }

    fn chosen(cx: &mut VisualTestContext) -> &'static str {
        cx.update(|_, cx| quarter_kit::prefs(cx).choice(CHOICE))
    }

    fn key(keys: &str) -> String {
        keys.replace("cmd-", if cfg!(target_os = "macos") { "cmd-" } else { "ctrl-" })
    }

    /// Whether the source and the page are on the screen.
    fn sides(cx: &mut VisualTestContext) -> (bool, bool) {
        (drawn(cx, "md source"), drawn(cx, "md preview"))
    }

    fn words(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Vec<String> {
        k.read_with(cx, |k, cx| {
            let doc = k.markdown_view().expect("a Markdown file is in front").read(cx).doc.clone();
            doc.blocks.iter().map(|b| match &b.kind {
                Kind::Heading(n, r) => format!("{n} {}", r.text),
                Kind::Text(r) | Kind::Item(_, r) => r.text.clone(),
                Kind::Code(s) | Kind::Html(s) => s.clone(),
                _ => String::new(),
            }).collect()
        })
    }

    fn editor(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> Entity<Editor> {
        k.read_with(cx, |k, _| k.editor().cloned()).expect("a file is open")
    }

    /// The page's piece at the top, and the source's line at the top.
    fn tops(k: &Entity<Kernel>, cx: &mut VisualTestContext) -> (usize, usize) {
        k.read_with(cx, |k, cx| {
            let v = k.markdown_view().unwrap().read(cx);
            (v.list.logical_scroll_top().item_ix, k.editor().unwrap().read(cx).top_line())
        })
    }

    /// Presses the first letters of a piece's words, where a link that starts the piece is.
    fn press_words(cx: &mut VisualTestContext, piece: usize) {
        let name: &'static str = Box::leak(format!("md text {}", piece * MAX_COLUMNS).into_boxed_str());
        let b = cx.debug_bounds(name).unwrap_or_else(|| panic!("no words drawn for piece {piece}"));
        cx.simulate_click(point(b.left() + px(3.), b.center().y), Modifiers::none());
        cx.run_until_parked();
    }

    fn done(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn a_markdown_file_opens_with_its_page_beside_it_and_the_page_follows_typing(cx: &mut TestAppContext) {
        let dir = project("md-open");
        std::fs::write(dir.join("README.md"), "# Title\n\nBody\n").unwrap();
        std::fs::write(dir.join("other.MARKDOWN"), "*more*\n").unwrap();
        let (k, cx) = open(cx, &dir);
        own_settings(cx, &dir.parent().unwrap().join("set"));
        click(cx, "file README.md");
        assert_eq!(sides(cx), (true, true));
        assert!(drawn(cx, "md 0") && drawn(cx, "md 1"), "the page is drawn");
        assert_eq!(words(&k, cx), ["1 Title", "Body"]);

        // Typed in the source, seen on the page, with no save.
        editor(&k, cx).update(cx, |e, cx| e.go_to(2, 4, cx));
        cx.run_until_parked();
        cx.simulate_input(" more");
        cx.run_until_parked();
        assert_eq!(words(&k, cx), ["1 Title", "Body more"]);
        cx.simulate_keystrokes("enter enter");
        cx.simulate_input("## Next");
        cx.run_until_parked();
        assert_eq!(words(&k, cx), ["1 Title", "Body more", "2 Next"]);
        assert!(drawn(cx, "md 2"));
        assert_eq!(std::fs::read_to_string(dir.join("README.md")).unwrap(), "# Title\n\nBody\n", "nothing was saved");

        click(cx, "file other.MARKDOWN");
        assert_eq!((sides(cx), words(&k, cx)), ((true, true), vec!["more".to_string()]));
        click(cx, "file notes.txt");
        assert_eq!(sides(cx), (false, false), "a file that is not Markdown has no page");
        assert!(!drawn(cx, "segment Preview"));
        done(&dir);
    }

    #[gpui::test]
    fn one_side_at_a_time_is_hidden_and_the_choice_is_kept(cx: &mut TestAppContext) {
        let dir = project("md-panes");
        std::fs::write(dir.join("README.md"), "# One\n\ntext\n").unwrap();
        std::fs::write(dir.join("b.md"), "# Two\n").unwrap();
        let settings = dir.parent().unwrap().join("set");
        let (k, cx) = open(cx, &dir);
        own_settings(cx, &settings);
        click(cx, "file README.md");

        click(cx, "segment Source");
        assert_eq!((sides(cx), chosen(cx)), ((true, false), "source"));
        click(cx, "segment Preview");
        assert_eq!((sides(cx), chosen(cx)), ((false, true), "preview"));
        click(cx, "file b.md");
        assert_eq!(sides(cx), (false, true), "the next file is shown the same way");
        let kept = Settings::open(Some(&settings), "Kernel", kernel::prefs::PAGES);
        assert_eq!(kept.choice(CHOICE), "preview", "the choice is on the disk for the next start");

        // The key goes around, from the page and from the source.
        for (sides_then, choice) in [((true, false), "source"), ((true, true), "split"), ((false, true), "preview")] {
            cx.simulate_keystrokes(&key("cmd-shift-v"));
            cx.run_until_parked();
            assert_eq!((sides(cx), chosen(cx)), (sides_then, choice));
        }

        // Find needs the text: the source comes beside the page, and the choice stays.
        cx.simulate_keystrokes(&key("cmd-f"));
        cx.run_until_parked();
        assert_eq!((sides(cx), chosen(cx)), ((true, true), "preview"));
        click(cx, "segment Preview");
        assert_eq!(sides(cx), (false, true));
        // So does being sent to a line, as from a search of all files.
        k.update_in(cx, |k, w, cx| k.open_file_at(&dir.join("README.md"), Some(3), 1, w, cx));
        cx.run_until_parked();
        assert_eq!(sides(cx), (true, true));
        click(cx, "segment Both");
        assert_eq!((sides(cx), chosen(cx)), ((true, true), "split"));
        done(&dir);
    }

    #[gpui::test]
    fn the_page_loads_and_runs_nothing_and_a_link_opens_only_on_a_press(cx: &mut TestAppContext) {
        let dir = project("md-safe");
        std::fs::write(dir.parent().unwrap().join("secret.txt"), "no").unwrap();
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/more.md"), "# More\n\n[back](../README.md)\n").unwrap();
        let text = "[script](javascript:alert(1))\n\n[out](../secret.txt)\n\n![pic](https://example.com/p.png)\n\n<script>alert(1)</script>\n\n[web](https://example.com/x)\n\n[inside](docs/more.md)\n";
        std::fs::write(dir.join("README.md"), text).unwrap();
        let (k, cx) = open_untrusted(cx, &dir);
        own_settings(cx, &dir.parent().unwrap().join("set"));
        click(cx, "file README.md");
        assert_eq!(sides(cx), (true, true), "reading needs no trust");
        assert_eq!(words(&k, cx)[2..4], ["[Picture: pic] (https://example.com/p.png)".to_string(), "<script>alert(1)</script>".to_string()]);
        assert_eq!(cx.opened_url(), None, "nothing goes anywhere by itself");

        let said = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, _| k.notice.as_ref().map(|n| n.text.clone()));
        for bad in [0, 1] {
            k.update(cx, |k, _| k.notice = None);
            press_words(cx, bad);
            assert_eq!((cx.opened_url(), said(&k, cx)), (None, Some("The link was not opened.".to_string())), "piece {bad}");
            assert_eq!(k.read_with(cx, |k, _| k.project.as_ref().unwrap().tabs.len()), 1);
        }
        press_words(cx, 4);
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.com/x"));
        press_words(cx, 5);
        assert_eq!(words(&k, cx), ["1 More", "back"], "a file of the project opens here");
        press_words(cx, 1);
        assert_eq!(words(&k, cx).len(), 6, "and a link leads back");
        assert!(!kernel::trust::allowed(&dir), "nothing was trusted on the way");
        done(&dir);
    }

    #[gpui::test]
    fn the_two_sides_scroll_together_and_a_huge_file_is_cut_and_said(cx: &mut TestAppContext) {
        let dir = project("md-big");
        let big: String = (0..50_000).map(|i| format!("line {i}\n\n")).collect();
        std::fs::write(dir.join("big.md"), big).unwrap();
        std::fs::write(dir.join("deep.md"), format!("top\n\n{}x\n", "> ".repeat(20_000))).unwrap();
        let (k, cx) = open(cx, &dir);
        own_settings(cx, &dir.parent().unwrap().join("set"));
        click(cx, "file big.md");
        let now = (sides(cx), words(&k, cx).len(), drawn(cx, "md 0"), drawn(cx, "md cut"));
        assert_eq!(now, ((true, true), kernel::markdown::MAX_BLOCKS, true, true), "sides, pieces, the first one, the note");
        assert!(!drawn(cx, "md 1000"), "only what is on the screen is drawn");
        cx.simulate_input("# Top");
        cx.simulate_keystrokes("enter enter");
        cx.run_until_parked();
        assert_eq!((words(&k, cx)[0].as_str(), tops(&k, cx), drawn(cx, "md 0")), ("1 Top", (0, 0), true), "typed at the top, seen at the top");

        editor(&k, cx).update(cx, |e, cx| e.go_to(800, 0, cx));
        cx.run_until_parked();
        let (piece, line) = tops(&k, cx);
        assert!(line > 700 && piece.abs_diff(line / 2) <= 1, "the page went along: piece {piece}, line {line}");

        let middle = at(cx, "md preview").unwrap();
        cx.simulate_event(gpui::ScrollEvent { position: middle, delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-900.))), ..Default::default() });
        cx.run_until_parked();
        let (then_piece, then_line) = tops(&k, cx);
        assert!(then_piece > piece && then_line.abs_diff(then_piece * 2) <= 1, "the source went along: piece {then_piece}, line {then_line}");

        click(cx, "file deep.md");
        assert!(drawn(cx, "md cut"));
        assert_eq!(words(&k, cx), ["top"]);
        done(&dir);
    }
}
