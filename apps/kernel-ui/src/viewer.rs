//! Files that are not text to edit: pictures, databases and tables, shown in a tab.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AnyElement, Context, Entity, FontWeight, ListHorizontalSizingBehavior, ObjectFit, Role, SharedString, div, img, prelude::*, px, uniform_list};
use kernel::data::{self, Page, Table};
use quarter_kit::FollowsFocus;
use quarter_kit::part::PartPage;
use quarter_kit::{c, icon, small_title};

use crate::state::Kernel;

/// Rows read at a time. More are read with a button.
const ROWS: usize = 500;

pub enum Viewer {
    Picture,
    /// A part in three dimensions. Made when the tab opens.
    Part(Option<Entity<PartPage>>),
    Data { tables: Vec<Table>, at: usize, from: usize, page: Option<Result<Arc<Page>, String>> },
}

/// What a file needs, if it is not text.
pub fn viewer_for(path: &Path) -> Option<Viewer> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" => Some(Viewer::Picture),
        "stl" | "3mf" | "step" | "stp" | "p21" => Some(Viewer::Part(None)),
        "obj" if kernel::told::known(path) == Some(quarter_link::Kind::Solid) => Some(Viewer::Part(None)),
        "csv" | "tsv" => Some(Viewer::Data { tables: vec![], at: 0, from: 0, page: None }),
        _ if data::is_sqlite(path) => Some(Viewer::Data { tables: data::tables(path).unwrap_or_default(), at: 0, from: 0, page: None }),
        _ => None,
    }
}

impl Kernel {
    /// A part, with the version before it when there is one.
    pub fn part_page(&self, root: &Path, file: &str, versions: Option<(kernel::told::Since, Option<kernel::told::Since>)>, cx: &mut Context<Self>) -> Entity<PartPage> {
        let (theme, root, file) = (self.theme.clone(), root.to_path_buf(), file.to_string());
        cx.new(|cx| {
            let mut p = PartPage::new(theme, "kernel", cx);
            let (full, name) = (root.join(&file), file.clone());
            match versions {
                Some((from, to)) => p.load(name, move || kernel::told::versions(&root, &file, &from, to.as_ref()).map(|(a, b)| (b, a)).ok_or_else(|| "One of the two versions could not be read.".into()), cx),
                None => p.load(name, move || std::fs::read(&full).map(|b| (b, None)).map_err(|e| e.to_string()), cx),
            }
            p
        })
    }

    pub fn read_page(&mut self, path: &Path, at: usize, from: usize, cx: &mut Context<Self>) {
        let Some(Viewer::Data { tables, at: now, from: start, page }) = self.viewer_mut(path) else { return };
        (*now, *start) = (at, from);
        // Rows of the table before would stand under the new one's name and numbers.
        *page = None;
        let table = tables.get(at).map(|t| t.name.clone());
        let (file, same): (PathBuf, PathBuf) = (path.into(), path.into());
        let work = move || match table {
            Some(t) => data::table_page(&file, &t, from, ROWS),
            None if data::is_sqlite(&file) => Err("This database has no tables.".into()),
            None => data::csv_page(&file, 5000),
        };
        self.ask(cx, work, move |k, out, _| {
            if let Some(Viewer::Data { page, at: now, from: start, .. }) = k.viewer_mut(&same)
                && (*now, *start) == (at, from)
            {
                *page = Some(out.map(Arc::new));
            }
        });
    }

    fn viewer_mut(&mut self, path: &Path) -> Option<&mut Viewer> {
        self.project.as_mut()?.tabs.iter_mut().find(|t| t.path == path)?.viewer.as_mut()
    }

    pub fn viewer(&self, path: &Path, v: &Viewer, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let (tables, at, from, page) = match v {
            Viewer::Picture => {
                let size = std::fs::metadata(path).map(|m| kernel::sessions::human_bytes(m.len())).unwrap_or_default();
                return div().flex().flex_col().flex_1().min_h_0().items_center().justify_center().gap_3().p_6().bg(c(t.surface_sunken))
                    .child(div().flex_1().min_h_0().flex().items_center().justify_center().child(img(path.to_path_buf()).max_w_full().max_h_full().object_fit(ObjectFit::ScaleDown)))
                    .child(div().flex_none().text_size(px(12.)).text_color(c(t.ink_3)).child(size))
                    .into_any_element();
            }
            Viewer::Part(p) => return div().flex_1().min_h_0().children(p.clone()).into_any_element(),
            Viewer::Data { tables, at, from, page } => (tables, *at, *from, page),
        };
        let list = (!tables.is_empty()).then(|| {
            div().id("tables").flex().flex_col().flex_none().w(px(190.)).overflow_y_scroll().follows_focus().p_1p5()
                .child(div().px_1p5().py_1().child(small_title(t, "Tables")))
                .children(tables.iter().enumerate().map(|(i, x)| {
                    let file = path.to_path_buf();
                    quarter_kit::reach(t, div().id(("table", i))).role(Role::ListItem).aria_label(SharedString::from(x.name.clone())).flex().flex_none().items_center().gap_1p5().h(px(24.)).px_1p5().rounded_md().cursor_pointer().when(i == at, |d| d.bg(c(t.surface_selected))).when(i != at, |d| d.hover(|h| h.bg(c(t.surface_hover))))
                        .child(icon("database", 13., c(t.action)))
                        .child(div().flex_1().min_w_0().truncate().child(x.name.clone()))
                        .child(div().flex_none().text_size(px(11.)).text_color(c(t.ink_3)).child(x.rows.to_string()))
                        .on_click(cx.listener(move |k, _, _, cx| k.read_page(&file, i, 0, cx)))
                }))
        });
        let grid = match page {
            None => div().p_4().text_color(c(t.ink_3)).child("Reading…").into_any_element(),
            Some(Err(e)) => div().p_4().text_color(c(t.removed_ink)).child(e.clone()).into_any_element(),
            Some(Ok(p)) => {
                // Each column is as wide as what is in it, within reason.
                let wide: Arc<Vec<f32>> = Arc::new(p.columns.iter().enumerate().map(|(i, n)| {
                    let longest = p.rows.iter().take(120).filter_map(|r| r.get(i)?.as_ref()).map(|v| v.chars().count()).max().unwrap_or(0).max(n.chars().count() + 1);
                    (longest as f32 * 7.4 + 22.).clamp(64., 340.)
                }).collect());
                let (rows, cols, head) = (p.clone(), wide.clone(), p.clone());
                let file = path.to_path_buf();
                let last = from + p.rows.len();
                let step = |id: &'static str, text: &'static str, to: usize| {
                    let file = file.clone();
                    quarter_kit::reach(t, div().id(id)).role(Role::Button).aria_label(text).px_2().h(px(22.)).flex().items_center().rounded_md().cursor_pointer().hover(|h| h.bg(c(t.surface_hover))).child(text).on_click(cx.listener(move |k, _, _, cx| k.read_page(&file, at, to, cx)))
                };
                div().flex().flex_col().flex_1().min_w_0().min_h_0()
                    .child(
                        div().id("grid").flex().flex_1().min_h_0().overflow_x_scroll().child(
                            uniform_list("rows", p.rows.len() + 1, cx.processor(move |k, range: std::ops::Range<usize>, _, _| {
                                let t = &k.theme;
                                range.map(|r| {
                                    let top = r == 0;
                                    div().flex().h(px(24.)).items_center().when(top, |d| d.bg(c(t.surface_sunken)).font_weight(FontWeight::SEMIBOLD))
                                        .child(div().flex_none().w(px(54.)).pr_2().text_right().text_size(px(11.)).text_color(c(t.ink_3)).child(if top { String::new() } else { (from + r).to_string() }))
                                        .children(cols.iter().enumerate().map(|(i, w)| {
                                            let v = if top { head.columns.get(i).cloned() } else { rows.rows[r - 1].get(i).cloned().flatten() };
                                            let right = rows.numeric.get(i) == Some(&true);
                                            let cell = div().flex_none().w(px(*w)).h_full().flex().items_center().px_2().overflow_hidden().whitespace_nowrap().when(right, |d| d.justify_end()).when(!top, |d| d.font_family(t.font_mono).text_size(px(12.)));
                                            match v {
                                                Some(v) => cell.child(v),
                                                None => cell.text_color(c(t.ink_3)).child(if top { "" } else { "null" }),
                                            }
                                        }))
                                }).collect()
                            }))
                            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
                            .flex_1(),
                        ),
                    )
                    .child(
                        div().flex().flex_none().items_center().gap_2().h(px(30.)).px_3().text_size(px(12.)).text_color(c(t.ink_3))
                            .child(if p.rows.is_empty() { "No rows".to_string() } else { format!("Rows {} to {last}{}  ·  {} columns", from + 1, tables.get(at).map(|x| format!(" of {}", x.rows)).unwrap_or_default(), p.columns.len()) })
                            .when(p.more && tables.is_empty(), |d| d.child("Only the first rows of this file are shown."))
                            .child(div().flex_1())
                            .when(from > 0, |d| d.child(step("rows-back", "Previous", from.saturating_sub(ROWS))))
                            .when(p.more && !tables.is_empty(), |d| d.child(step("rows-next", "Next", from + ROWS)))
                            .child("Read only"),
                    )
                    .into_any_element()
            }
        };
        div().flex().flex_1().min_h_0().children(list).child(grid).into_any_element()
    }
}
