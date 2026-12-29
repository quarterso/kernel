//! Building C on Windows with the Linux that is inside Windows (WSL), for a person who need not know what that
//! is. The project stays in its Windows folder; only make, the compiler and the memory checker run in Linux.

use gpui::{AnyElement, Context, FontWeight, div, prelude::*, px};
use quarter_cdev::wsl::{self, Place};
use quarter_kit::{Kind, button, c, icon};

use crate::state::Kernel;

/// What a C project needs, and is missing where its builds run now.
#[derive(Clone, PartialEq, Eq)]
pub enum Help {
    /// This Linux has make and a compiler: one press and builds run there.
    Use(String),
    /// There is a Linux, without the tools: the names of what is missing.
    Install(String, Vec<&'static str>),
    /// Windows has no Linux yet.
    NoLinux,
}

const NEEDS: [&str; 3] = ["make", "clang", "valgrind"];

/// What of it is not there. One compiler is enough: a Linux that has gcc is not asked for clang too.
fn missing(has: impl Fn(&str) -> bool) -> Vec<&'static str> {
    NEEDS.into_iter().filter(|n| !has(n) && !(*n == "clang" && has("gcc"))).collect()
}

/// The line that installs what is missing in that Linux. The lists are read first: a new Linux has none, and then no
/// package is found. The `;` is for the shell of the Linux, and means nothing to cmd.exe, which starts the line.
fn install_line(name: &str, missing: &[&str]) -> String {
    format!("wsl.exe -d {name} -- sudo apt-get update; sudo apt-get install -y {}", missing.join(" "))
}

/// What to offer. `None` when builds can run as things are. It can take a second while Linux wakes up.
pub fn look(root: &std::path::Path) -> Option<Help> {
    if !cfg!(windows) || (wsl::place_of(root).has("make") && (wsl::place_of(root).has("clang") || wsl::place_of(root).has("gcc"))) {
        return None;
    }
    // Docker's own little Linux is not one to work in.
    let Some(d) = wsl::distributions().into_iter().filter(|d| !d.name.starts_with("docker-")).max_by_key(|d| d.default) else { return Some(Help::NoLinux) };
    let there = Place::Wsl(d.name.clone());
    let missing = missing(|n| there.has(n));
    Some(if missing.is_empty() { Help::Use(d.name) } else { Help::Install(d.name, missing) })
}

impl Kernel {
    /// From now on this project's builds and checks run in that Linux. Kept for next time.
    pub fn use_linux(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(p) = &mut self.project else { return };
        wsl::use_for(&p.root, Some(&name));
        p.c.help = None;
        if let Some(f) = crate::state::config_dir().map(|d| d.join("linux.json")) {
            crate::state::change_list(&f, |all| {
                all.insert(p.root.to_string_lossy().into_owned(), name.clone().into());
            });
        }
        self.say(format!("This project builds in {name} from now on. Its files stay where they are."), true);
        self.find_trials(cx);
        self.build_c("make".into(), "make".into(), self.project.as_ref().map(|p| p.root.clone()).unwrap_or_default(), cx);
    }

    /// Uses what was chosen before, when a project opens.
    pub fn remember_linux(&self) {
        let Some(root) = self.project.as_ref().map(|p| &p.root) else { return };
        let chosen = crate::state::config_dir()
            .and_then(|d| std::fs::read_to_string(d.join("linux.json")).ok())
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v[root.to_string_lossy().as_ref()].as_str().map(String::from));
        if let Some(name) = chosen {
            wsl::use_for(root, Some(&name));
        }
    }

    pub fn linux_help(&self, h: &Help, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let (title, text, act) = match h {
            Help::Use(name) => {
                let pick = name.clone();
                (
                    "Windows has no C tools, but the Linux inside it does".to_string(),
                    format!("{name} is on this computer and has make, a C compiler and valgrind. Kernel can build there. Your files stay in this folder."),
                    button(t, "linux-use", format!("Build with {name}"), Some("hammer"), Kind::Primary, cx.listener(move |k, _, _, cx| k.use_linux(pick.clone(), cx))),
                )
            }
            Help::Install(name, missing) => {
                let line = install_line(name, missing);
                (
                    format!("{name} needs {} first", missing.join(", ")),
                    format!("{name} is the Linux inside your Windows. This runs its installer in a terminal, and it asks for your {name} password. Then press Build again."),
                    button(t, "linux-install", "Install them in a terminal", Some("terminal"), Kind::Primary, cx.listener(move |k, _, w, cx| k.run_line("Install C tools", &line, w, cx))),
                )
            }
            Help::NoLinux => (
                "Windows has no C tools yet".to_string(),
                "Many C projects need Linux tools. Windows can hold a small Linux beside it, made by Microsoft and free. It takes a few minutes and one restart, and Windows asks for your permission.".to_string(),
                button(t, "linux-get", "Show me how", Some("external-link"), Kind::Primary, cx.listener(|_, _, _, cx| cx.open_url("https://learn.microsoft.com/windows/wsl/install"))),
            ),
        };
        div().flex().flex_none().items_center().gap_3().p_3().rounded_lg().bg(c(t.action_soft))
            .child(icon("terminal", 20., c(t.action)))
            .child(div().flex().flex_col().flex_1().min_w_0().child(div().font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_size(px(12.5)).text_color(c(t.ink_2)).child(text)))
            .child(act)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ubuntu with build-essential and valgrind builds and checks C. It was said to need clang first, and nothing was built.
    #[test]
    fn a_linux_with_gcc_is_not_asked_for_clang() {
        let lacks = |there: &[&str]| missing(|n| there.contains(&n));
        assert!(lacks(&["make", "gcc", "valgrind"]).is_empty() && lacks(&["make", "clang", "valgrind"]).is_empty());
        assert_eq!(lacks(&["make", "gcc"]), ["valgrind"]);
        assert_eq!(lacks(&[]), ["make", "clang", "valgrind"]);
    }

    #[test]
    fn the_install_line_reads_the_package_lists_before_it_installs() {
        assert_eq!(install_line("Ubuntu", &["make", "valgrind"]), "wsl.exe -d Ubuntu -- sudo apt-get update; sudo apt-get install -y make valgrind");
    }
}
