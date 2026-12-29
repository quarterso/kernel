//! Small things a person expects, tried through the window.

use gpui::{ExternalPaths, FileDropEvent, Modifiers, TestAppContext, point, px};

use crate::filejobs::hands::*;
use crate::state::{Tab, start_folder};

/// In a folder nobody trusted a press of Pull is answered: the note names it and asks again, and nothing starts.
#[gpui::test]
fn a_press_that_waits_for_trust_says_which_and_stands_out(cx: &mut TestAppContext) {
    let dir = repo("qol-insist");
    let (k, cx) = open_untrusted(cx, &dir);
    click(cx, "view.git");
    let terms = k.read_with(cx, |k, _| k.project.as_ref().map(|p| p.terms.len()));
    for (n, button, name) in [(1, "git-pull", "Pull"), (2, "git-pull", "Pull"), (3, "git-fetch", "Fetch")] {
        click(cx, button);
        let (count, said, detail) = k.read_with(cx, |k, _| (k.insist.0, k.insist.1.clone(), k.notice.as_ref().and_then(|n| n.detail.clone())));
        assert_eq!(count, n, "each press brings the bar forward again");
        assert!(said.starts_with(&format!("{name} waits until you trust this folder.")), "{said}");
        assert_eq!(detail, Some(said), "and the bar says it");
    }
    assert_eq!(k.read_with(cx, |k, _| k.project.as_ref().map(|p| p.terms.len())), terms, "nothing ran");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[gpui::test]
fn the_trust_bar_covers_nothing(cx: &mut TestAppContext) {
    let dir = repo("qol-bar");
    let (_, cx) = open_untrusted(cx, &dir);
    let bar = cx.debug_bounds("toast").expect("the trust bar is drawn");
    let body = cx.debug_bounds("body").expect("the panels are drawn");
    assert!(bar.top() >= body.bottom(), "the bar {bar:?} is over the panels {body:?}");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// Started with nothing to open, the folder of last time comes back, unless it was closed, is gone or the setting is off.
#[gpui::test]
fn the_folder_that_was_open_comes_back(cx: &mut TestAppContext) {
    let dir = project("qol-last");
    let (k, cx) = open(cx, &dir);
    let last = |cx: &mut gpui::VisualTestContext, bare| cx.update(|_, cx| start_folder(bare, cx));
    assert_eq!(last(cx, true).as_deref(), Some(dir.as_path()));
    assert_eq!(last(cx, false), None, "something was named at the start");
    cx.update(|_, cx| quarter_kit::settings::set("window.reopen", false.into(), cx).expect("the setting is one"));
    assert_eq!(last(cx, true), None, "switched off");
    cx.update(|_, cx| quarter_kit::settings::set("window.reopen", true.into(), cx).expect("the setting is one"));
    let away = dir.with_extension("away");
    std::fs::rename(&dir, &away).unwrap();
    assert_eq!(last(cx, true), None, "the folder is gone");
    std::fs::rename(&away, &dir).unwrap();
    k.update(cx, |k, cx| k.close_project(cx));
    assert_eq!(last(cx, true), None, "closed on purpose");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

/// Closing the window keeps the tab a person was on, the line in it, and the folders that were open in the list.
#[gpui::test]
fn the_next_window_stands_where_this_one_was_closed(cx0: &mut TestAppContext) {
    let dir = project("qol-place");
    let long: String = (0..400).map(|n| format!("line {n}\n")).collect();
    std::fs::write(dir.join("long.txt"), long).unwrap();
    let place;
    {
        let (k, cx) = open(cx0, &dir);
        cx.update(|w, cx| {
            k.update(cx, |k, cx| {
                k.open_file(&dir.join("long.txt"), w, cx);
                k.open_file(&dir.join("notes.txt"), w, cx);
                k.toggle_dir(&dir.join("src"), cx);
            })
        });
        cx.run_until_parked();
        click(cx, "tab-0");
        k.update(cx, |k, cx| k.editor().cloned().expect("an editor").update(cx, |e, cx| e.go_to(300, 2, cx)));
        cx.run_until_parked();
        place = k.read_with(cx, |k, cx| k.editor().expect("an editor").read(cx).place());
        assert!(cx.simulate_close(), "nothing is unsaved, so the window goes");
        cx.update(|w, _| w.remove_window());
    }
    cx0.run_until_parked();
    let (k, cx) = open_again(cx0, &dir);
    k.read_with(cx, |k, cx| {
        let p = k.project.as_ref().unwrap();
        assert!(p.tab == Tab::File(0), "the tab that was in front");
        assert_eq!(p.tabs.len(), 2);
        assert!(p.expanded.contains(&dir.join("src")), "the open folder of the list");
        let now = k.editor().expect("an editor").read(cx).place();
        assert_eq!((now.0, now.1), (300, 2));
        assert_eq!(now.3, place.3, "scrolled as it was");
    });
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[gpui::test]
fn a_file_dropped_on_the_window_opens(cx: &mut TestAppContext) {
    let dir = project("qol-drop");
    let (k, cx) = open(cx, &dir);
    let mut paths = ExternalPaths::default();
    paths.0.push(dir.join("notes.txt"));
    let position = point(px(600.), px(300.));
    cx.simulate_mouse_move(position, None, Modifiers::none());
    cx.simulate_event(FileDropEvent::Entered { position, paths });
    cx.simulate_event(FileDropEvent::Submit { position });
    cx.run_until_parked();
    let open: Vec<_> = k.read_with(cx, |k, _| k.project.as_ref().unwrap().tabs.iter().map(|t| t.path.clone()).collect());
    assert_eq!(open, [dir.join("notes.txt")]);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}
