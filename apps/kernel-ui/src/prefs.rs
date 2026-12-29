//! Kernel's part of the settings window: what only Kernel can draw there, and what its buttons do.

use std::rc::Rc;

use gpui::{AnyElement, App, Context, div, prelude::*, px};
use quarter_kit::settings::{About, Command, Extra};
use quarter_kit::{c, icon, key_text};
use quarter_shell::theme::{AppId, Theme};

use crate::state::Kernel;
use crate::workspace::COMMANDS;

/// Settings, Trusted folders: each with "Also what comes later" and Remove.
fn trusted_list(t: &Theme) -> AnyElement {
    use quarter_kit::{Kind, button};
    let all = kernel::trust::list();
    let mut d = div().flex().flex_col().gap_2().px_4().pb_3()
        .child(div().text_size(px(12.)).text_color(c(t.ink_3)).child("A trusted folder may run its Git hooks, language servers, formatters, tasks, tests and agents. Trust covers the repositories in it when you trusted it; one cloned into it later asks again, unless Also later is on."));
    if all.is_empty() {
        return d.child(div().text_color(c(t.ink_3)).child("No folder is trusted yet. Open one, and its bar asks.")).into_any_element();
    }
    for (i, x) in all.into_iter().enumerate() {
        let (a, b, on) = (x.folder.clone(), x.folder.clone(), x.later_too);
        d = d.child(
            div().flex().flex_col().gap_1().py_1()
                .child(div().flex().items_center().gap_2()
                    .child(div().flex_1().min_w_0().truncate().font_family(t.font_mono).child(x.folder.clone()))
                    .child(button(t, ("trust-later", i), if on { "Also later: on" } else { "Also later: off" }, None, Kind::Quiet, move |_, _, cx| {
                        let _ = kernel::trust::set_later_too(&a, !on);
                        cx.refresh_windows();
                    }))
                    .child(button(t, ("trust-remove", i), "Remove", Some("x"), Kind::Quiet, move |_, _, cx| {
                        let _ = kernel::trust::remove(&b);
                        cx.refresh_windows();
                    })))
                .when(on, |d| d.child(div().text_size(px(12.)).text_color(c(t.changed_ink)).child("A repository you clone in here later runs its tools too, with no question."))),
        );
    }
    d.into_any_element()
}

/// The report as it goes out: room for what the person writes, then the version, the engine and the system.
fn report(me: &gpui::Entity<Kernel>, crash: Option<&str>, cx: &App) -> String {
    let engine = match &me.read(cx).engine_version {
        Some(Ok(v)) => v.clone(),
        _ => "not running".into(),
    };
    kernel::gaps::feedback_text("What happened, and what you expected:\n\n", env!("CARGO_PKG_VERSION"), &engine, crash)
}

/// Settings, About: what this version does not do yet, and feedback the person sends themself.
fn gaps_list(me: &gpui::Entity<Kernel>, t: &Theme, cx: &App) -> AnyElement {
    use quarter_kit::{Kind, button};
    let crash = crate::state::config_dir().map(|d| d.join("last-crash.txt")).filter(|f| f.is_file());
    let send = |me: gpui::Entity<Kernel>, with_crash: Option<std::path::PathBuf>| {
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| {
            let last = with_crash.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
            let me = me.clone();
            let text = report(&me, last.as_deref(), cx);
            if kernel::gaps::FEEDBACK_TO.is_empty() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                me.update(cx, |k, cx| {
                    k.note("The feedback is copied, with the version and nothing from your files.", Some("Paste it where you were asked to send feedback, and write what happened at the top.".into()), true, None);
                    cx.notify();
                });
            } else {
                cx.open_url(&kernel::gaps::mailto(kernel::gaps::FEEDBACK_TO, "Kernel feedback", &text));
            }
        }
    };
    // With no mail program the button above does nothing that Kernel can see, so this way is always beside it.
    let copy = {
        let me = me.clone();
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| {
            let text = kernel::gaps::copy_text(&report(&me, None, cx));
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            me.update(cx, |k, cx| {
                k.feedback_copied = true;
                cx.notify();
            });
            cx.refresh_windows();
        }
    };
    let to = kernel::gaps::FEEDBACK_TO;
    let note = |words: String| div().text_size(px(12.)).text_color(c(t.ink_3)).child(words);
    div().flex().flex_col().gap_1().px_4().pb_3()
        .children(kernel::gaps::KNOWN.iter().map(|g| div().flex().gap_2().text_size(px(12.5)).child(div().flex_none().text_color(c(t.ink_3)).child("•")).child(div().flex_1().min_w_0().child(*g))))
        .child(note("Kernel sends nothing by itself. Feedback opens your own mail, or is copied, and you decide what goes.".into()).pt_2())
        .child(div().flex().flex_wrap().gap_2().pt_1()
            .child(button(t, "feedback", "Send feedback…", Some("message-square"), Kind::Quiet, send(me.clone(), None)))
            .child(button(t, "feedback-copy", "Copy address and report", Some("copy"), Kind::Quiet, copy).debug_selector(|| "feedback-copy".into()))
            .children(crash.map(|f| button(t, "feedback-crash", "Send feedback with the last crash report…", Some("alert"), Kind::Quiet, send(me.clone(), Some(f))))))
        .child(note(format!("No mail program on this computer? Copy puts {to} and the short report on the clipboard, to send from any mail page.")))
        .when(me.read(cx).feedback_copied, |d| d.child(note(format!("Copied. Paste it into a new message to {to} and write what happened.")).text_color(c(t.ink)).debug_selector(|| "feedback-copied".into())))
        .into_any_element()
}

/// The checkpoint engine in Settings, About: its version, or that it is off. Its own words are copied, not shown.
pub(crate) fn engine_row(engine: &Option<Result<String, String>>) -> String {
    match engine {
        Some(Ok(v)) => v.clone(),
        Some(Err(_)) => "Missing or did not start".into(),
        None => "Starting".into(),
    }
}

fn pair(t: &Theme, name: &str, value: String) -> AnyElement {
    div().flex().flex_none().items_center().gap_4().min_h(px(34.)).px_4().child(div().flex_none().w(px(150.)).text_color(c(t.ink_2)).child(name.to_string())).child(div().flex_1().min_w_0().truncate().child(value)).into_any_element()
}

impl Kernel {
    pub fn open_settings(&mut self, page: &str, cx: &mut Context<Self>) {
        let me = cx.entity();
        let extra = |page, title, about, draw: Rc<dyn Fn(&Theme, &mut gpui::Window, &mut App) -> AnyElement>| Extra { page, title, about, draw };
        let (a, b, e, k, m, n) = (me.clone(), me.clone(), me.clone(), me.clone(), me.clone(), me.clone());
        let f = me.clone();
        let about = About {
            name: "Kernel",
            app_id: "quarter.kernel",
            extras: vec![
                extra("languages", "Found on this computer", "languages tools servers clangd rust python typescript go make cargo npm docker git", Rc::new(move |_, _, cx| div().flex().flex_col().px_3().pb_2().children(a.read(cx).tool_list()).into_any_element())),
                extra("agent", "Tools you can add to your agent", "mcp connections slack asana clickup monday miro pagerduty grafana github playwright figma linear jira notion sentry supabase vercel stripe context7", Rc::new(move |t, _, cx| connections(&n, t, cx))),
                extra("trust", "Folders that may run what they bring", "trust trusted folders hooks safe security remove", Rc::new(move |t, _, _| trusted_list(t))),
                extra("suite", "On this computer", "quarter apps voltage pilot statics entropy hub open in", Rc::new(move |t, _, cx| b.read(cx).suite_list(t))),
                extra("about", "Kernel", "version engine about licence license folder", Rc::new(move |t, _, cx| e.read(cx).about_list(t))),
                extra("about", "Known gaps in this version", "known gaps missing not yet feedback report crash send bug", Rc::new(move |t, _, cx| gaps_list(&f, t, cx))),
            ],
            commands: Rc::new(move |cx| {
                let k = k.read(cx);
                COMMANDS.iter().map(|(id, title)| Command { id, title, keys: k.keys.iter().find(|b| b.command == *id).map(|b| b.keys.clone()).unwrap_or_default() }).collect()
            }),
            act: Rc::new(move |what, _, cx| {
                m.update(cx, |k, cx| match what {
                    "tools.look" => k.find_tools(cx),
                    "agent.connect" if k.project.is_some() => k.show_connect(cx),
                    "agent.connect" => k.tell("Open a project first.", Some("The hooks go in that project's own settings.".into())),
                    _ => {}
                });
            }),
        };
        self.feedback_copied = false;
        let page = page.to_string();
        // The settings window reads this view, so it opens once this view is free.
        cx.defer(move |cx| quarter_kit::settings::open(about, &page, cx));
    }

    fn suite_list(&self, t: &Theme) -> AnyElement {
        let does = |a: AppId| match a {
            AppId::Voltage => "Circuits, boards, scope captures and parts lists",
            AppId::Pilot => "Flight logs and simulations",
            AppId::Statics => "3D models, parts lists and checks",
            AppId::Entropy => "Data, notebooks and run results",
            AppId::Control => "I/O lists against PLC programs, and motor control code",
            AppId::Wave => "Measured optics results against the written spec",
            AppId::Hub => "Installs and updates the apps. Never needed",
            AppId::Kernel => "Code",
        };
        div().flex().flex_col().py_1().children(AppId::ALL.into_iter().filter(|a| *a != AppId::Kernel).map(|a| {
            let found = self.suite.iter().find(|i| i.app == a);
            div().flex().flex_none().items_center().gap_3().h(px(46.)).px_4()
                .child(icon(crate::told::app_icon(a), 18., c(if found.is_some() { a.accent(t.mode).accent } else { t.ink_3 })))
                .child(div().flex().flex_col().flex_1().min_w_0().child(a.name()).child(div().truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(does(a))))
                .child(div().flex_none().text_size(px(12.)).text_color(c(t.ink_3)).child(found.map(|f| f.version.clone()).unwrap_or_else(|| "Not here".into())))
        })).into_any_element()
    }

    fn about_list(&self, t: &Theme) -> AnyElement {
        let engine = engine_row(&self.engine_version);
        div().flex().flex_col().py_1()
            .child(pair(t, "Made by", "Quarter".into()))
            .children(quarter_kit::settings::company(t))
            .child(pair(t, "Version", env!("CARGO_PKG_VERSION").to_string()))
            .child(pair(t, "Checkpoint engine", engine))
            .children(self.engine_version.as_ref().and_then(|v| v.as_ref().err()).map(|raw| {
                let raw = raw.clone();
                div().flex().px_4().py_1().child(quarter_kit::button(t, "engine-details", "Copy details", Some("copy"), quarter_kit::Kind::Quiet, move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(raw.clone()))))
            }))
            .child(pair(t, "Settings and lists", crate::state::config_dir().map(|d| d.display().to_string()).unwrap_or_default()))
            .child(pair(t, "Drawn with", quarter_kit::settings::drawn_with()))
            .child(pair(t, "Find anything", self.keys.iter().find(|b| b.command == "file.quick-open").map(|b| key_text(&b.keys)).unwrap_or_default()))
            .into_any_element()
    }
}

/// Other services for the coding agent, each added by the agent's own command in the person's terminal.
fn connections(me: &gpui::Entity<Kernel>, t: &Theme, cx: &mut App) -> AnyElement {
    let root = me.read(cx).project.as_ref().map(|p| p.root.clone());
    let own = root.as_deref().map(kernel::connections::of_project).unwrap_or_default();
    let open = root.is_some();
    let agent = me.read(cx).agent(cx);
    let can = kernel::connections::CONNECTIONS[0].add_line(agent.program, false).is_some();
    div().flex().flex_col().py_1()
        .when(!own.is_empty(), |d| d.child(pair(t, "This project asks for", own.join(", "))))
        .children(kernel::connections::CONNECTIONS.iter().map(|x| {
            div().flex().flex_none().items_center().gap_3().h(px(46.)).px_4()
                .child(icon("link", 16., c(t.ink_3)))
                .child(div().flex().flex_col().flex_1().min_w_0().child(x.title).child(div().truncate().text_size(px(12.)).text_color(c(t.ink_3)).child(format!("{}{}", x.does, if x.sign_in { ". You sign in there" } else { "" }))))
                .when(open && can, |d| {
                    d.child(quarter_kit::button(t, x.name, "Add", Some("plus"), quarter_kit::Kind::Quiet, move |_, _, cx| {
                        let Some(line) = x.add_line(agent.program, cfg!(windows)) else { return };
                        let Some(main) = cx.windows().into_iter().find_map(|w| w.downcast::<Kernel>()) else { return };
                        cx.defer(move |cx| {
                            let _ = main.update(cx, |_, w, cx| {
                                w.activate_window();
                                cx.defer_in(w, move |k: &mut Kernel, w, cx| k.run_line(&format!("Add {}", x.title), &line, w, cx));
                            });
                        });
                    }))
                })
        }))
        .when(open && !can, |d| d.child(div().px_4().py_2().text_size(px(12.)).text_color(c(t.ink_3)).child(format!("The buttons work with Claude Code and Codex. For {}, see its own settings.", agent.name))))
        .when(!open, |d| d.child(div().px_4().py_2().text_size(px(12.)).text_color(c(t.ink_3)).child("Open a project to add one to it.")))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use crate::filejobs::hands::*;
    use gpui::TestAppContext;

    /// A computer with no mail program: one press copies the address and the report, and the window says so.
    #[gpui::test]
    fn the_address_and_the_report_are_copied_with_no_mail_program(cx: &mut TestAppContext) {
        let dir = project("feedback-copy");
        let (k, cx) = open(cx, &dir);
        k.update(cx, |k, cx| k.open_settings("about", cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("feedback-copied").is_none(), "nothing is copied yet");
        // About is longer than its page: a person turns the wheel over it to reach the buttons.
        let room = cx.update(|w, _| w.viewport_size());
        cx.simulate_event(gpui::ScrollWheelEvent { position: gpui::point(room.width / 2., room.height / 2.), delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-10_000.))), ..Default::default() });
        cx.run_until_parked();
        click(cx, "feedback-copy");
        let copied = cx.read_from_clipboard().and_then(|i| i.text()).expect("something was copied");
        for part in ["To: hello@quarterfi.com", "Subject: Kernel feedback", "What happened, and what you expected:", concat!("Kernel ", env!("CARGO_PKG_VERSION")), "System: "] {
            assert!(copied.contains(part), "{part} is not in {copied}");
        }
        assert!(cx.debug_bounds("feedback-copied").is_some(), "the window does not say that it copied");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
