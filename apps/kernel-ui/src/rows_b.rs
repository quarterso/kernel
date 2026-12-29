//! Round 5: jobs of the second half of the list that no test drove in the window.

use gpui::{Entity, TestAppContext, VisualTestContext};

use crate::filejobs::hands::*;
use crate::rows4::{FakeAgent, wait};
use crate::state::Kernel;

/// "Check the agent can only run in a trusted folder". A folder that nobody trusted, and an agent on the computer (a
/// program of the test's own that writes down the words it gets). Each way to start it says that the folder is not trusted,
/// and nothing starts: no terminal, no words, no copy of the project. After Trust it starts and gets the words. After Remove in
/// Settings it waits again.
/// Driven: the calls that the buttons end in, a real program started for the agent. Not driven: a real agent, and Windows.
#[gpui::test]
fn row_119_an_agent_starts_only_in_a_folder_that_was_trusted(cx: &mut TestAppContext) {
    let dir = project("agent-trust");
    let (k, cx) = open_untrusted(cx, &dir);
    let agent = FakeAgent::install();
    let started = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.read_with(cx, |k, _| k.project.as_ref().is_some_and(|p| p.agent.is_some()));
    let asked = |k: &Entity<Kernel>, cx: &mut VisualTestContext| k.update(cx, |k, _| k.notice.take().map(|n| n.text)).as_deref() == Some(kernel::trust::ASK);
    for way in ["start", "with words", "give", "box", "beside"] {
        k.update_in(cx, |k, w, cx| {
            k.notice = None;
            match way {
                "start" => k.start_agent(w, cx),
                "with words" => k.start_agent_with("before the trust", w, cx),
                "give" => assert!(!k.give_agent("before the trust", w, cx), "it said that the words were given"),
                "box" => assert!(!k.put_in_agent_box("before the trust", w, cx), "it said that the words were given"),
                _ => k.agent_beside(cx),
            }
        });
        cx.run_until_parked();
        assert!(!started(&k, cx), "{way}: an agent started in a folder nobody trusted");
        assert!(asked(&k, cx), "{way}: it did not ask for trust");
    }
    assert!(!dir.parent().unwrap().join("project-agent-2").exists(), "a copy was made");
    let Some(agent) = agent else { return };

    k.update(cx, |k, cx| k.trust_project(cx));
    k.update_in(cx, |k, w, cx| assert!(k.give_agent("after the trust", w, cx)));
    assert!(started(&k, cx));
    assert!(wait(cx, |_| agent.got().iter().any(|g| g == "after the trust")), "the agent was given {:?}", agent.got());
    assert!(!agent.got().iter().any(|g| g.contains("before the trust")), "words from before the trust reached it");

    kernel::trust::remove(&kernel::trust::key(&dir).unwrap()).unwrap();
    k.update_in(cx, |k, w, cx| {
        k.notice = None;
        assert!(!k.give_agent("after Remove", w, cx), "it runs after Remove");
    });
    assert!(asked(&k, cx), "Remove did not put the question back");
    assert!(!agent.got().iter().any(|g| g.contains("after Remove")));
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}
