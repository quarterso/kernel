//! Kernel beside the clock (Windows): closing the window leaves Kernel in the tray, so what runs in its terminals goes on. The menu
//! of the icon opens it again, and Quit ends it as everywhere else. A switch in the settings turns this off. Then closing
//! the window ends Kernel, as before, and as on a Mac and on Linux.

use gpui::{AnyWindowHandle, App, Global, Window};

/// What the person asked of the icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
enum Asked {
    Open,
    Quit,
}

#[derive(Default)]
struct Tray {
    window: Option<AnyWindowHandle>,
    icon: Option<native::Icon>,
    hidden: bool,
    /// While Kernel ends, its window closes and does not hide.
    quitting: bool,
}

impl Global for Tray {}

/// For the one window of Kernel, when it opens.
pub fn init(window: &mut Window, cx: &mut App) {
    cx.default_global::<Tray>().window = Some(window.window_handle());
    let (send, recv) = async_channel::unbounded();
    native::listen(send);
    cx.spawn(async move |cx| {
        while let Ok(asked) = recv.recv().await {
            cx.update(|cx| match asked {
                Asked::Open => open(cx),
                Asked::Quit => quit(cx),
            });
        }
    })
    .detach();
    follow(cx);
}

/// The icon is there while the settings want it. A window that is hidden comes back when they no longer do: nothing else could
/// bring it.
pub fn follow(cx: &mut App) {
    let wanted = wanted(cx);
    let tray = cx.default_global::<Tray>();
    if !wanted {
        tray.icon = None;
        // Later: the window may be the one that is asking.
        if tray.hidden {
            cx.defer(open);
        }
    } else if tray.icon.is_none() {
        tray.icon = native::icon();
    }
}

#[cfg(not(test))]
fn wanted(cx: &App) -> bool {
    quarter_kit::prefs(cx).on("window.tray")
}

/// Whether closing the window only hides it. Never without an icon to bring it back, and never while Kernel ends.
pub fn stays(window: &mut Window, cx: &mut App) -> bool {
    let wanted = wanted(cx);
    let tray = cx.default_global::<Tray>();
    if !wanted || tray.quitting || tray.icon.is_none() || !native::show(window, false) {
        return false;
    }
    tray.hidden = true;
    true
}

/// What the window says the first time it closes and Kernel would stay beside the clock.
pub const TOLD: &str = "Kernel stays beside the clock when its window closes.";
pub const TOLD_MORE: &str = "What runs in its terminals goes on. Close the window again to hide it. Quit Kernel in the File menu ends it.";

/// The first close of all while Kernel would stay: the window stays open this once, to say so. True then. Never again
/// after that, also after Kernel starts again.
pub fn first_stay(cx: &mut App) -> bool {
    let wanted = wanted(cx);
    let tray = cx.default_global::<Tray>();
    let can = !tray.quitting && tray.icon.is_some();
    if !wanted || !can || told(cx) {
        return false;
    }
    tell_done(cx);
    true
}

/// Whether the window is hidden beside the clock.
#[cfg(test)]
pub fn hidden(cx: &mut App) -> bool {
    cx.default_global::<Tray>().hidden
}

#[cfg(not(test))]
fn told(_: &App) -> bool {
    crate::state::config_dir().is_none_or(|d| d.join(TOLD_FILE).is_file())
}

#[cfg(not(test))]
fn tell_done(_: &mut App) {
    if let Some(d) = crate::state::config_dir() {
        let _ = std::fs::create_dir_all(&d).and_then(|()| std::fs::write(d.join(TOLD_FILE), "Kernel said once that closing the window leaves it beside the clock.\n"));
    }
}

#[cfg(not(test))]
const TOLD_FILE: &str = "told-beside-the-clock.txt";

/// Brings the window back if it is hidden, as before a question that it asks.
pub fn show(window: &mut Window, cx: &mut App) {
    if std::mem::take(&mut cx.default_global::<Tray>().hidden) {
        native::show(window, true);
        window.activate_window();
    }
}

/// Brings back the window of a Kernel that runs already and is hidden. False when there is none.
pub fn wake() -> bool {
    native::wake()
}

pub(crate) fn open(cx: &mut App) {
    let Some(window) = cx.default_global::<Tray>().window else { return };
    let _ = window.update(cx, |_, window, cx| {
        show(window, cx);
        window.activate_window();
    });
}

/// Ends Kernel, when every window may go. A window that asks first, and gets Cancel, hides again at the next close.
pub fn quit(cx: &mut App) {
    cx.default_global::<Tray>().quitting = true;
    quarter_kit::titlebar::quit(cx);
    // The kit asks the windows in a step of its own, which comes before this one.
    cx.defer(|cx| cx.default_global::<Tray>().quitting = false);
}

#[cfg(all(windows, not(test)))]
mod native {
    use super::Asked;
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, ShowWindow};

    pub type Icon = TrayIcon;

    pub fn icon() -> Option<Icon> {
        let menu = Menu::new();
        menu.append(&MenuItem::with_id("open", "Open Kernel", true, None)).ok()?;
        menu.append(&MenuItem::with_id("quit", "Quit Kernel", true, None)).ok()?;
        // The icon of the program itself, see build.rs.
        let picture = tray_icon::Icon::from_resource(1, None).ok()?;
        let made = TrayIconBuilder::new().with_tooltip("Kernel").with_icon(picture).with_menu(Box::new(menu)).with_menu_on_left_click(false).build();
        made.map_err(|e| eprintln!("kernel: no icon beside the clock, so closing the window ends Kernel: {e}")).ok()
    }

    pub fn listen(send: async_channel::Sender<Asked>) {
        let menu = send.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = menu.try_send(if e.id.0 == "quit" { Asked::Quit } else { Asked::Open });
        }));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                let _ = send.try_send(Asked::Open);
            }
        }));
    }

    /// The hidden window of another process of this same program.
    pub fn wake() -> bool {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, SetForegroundWindow};

        unsafe extern "system" fn look(h: HWND, found: LPARAM) -> i32 {
            // SAFETY: `found` is the variable below, which lives as long as EnumWindows runs.
            let found = unsafe { &mut *(found as *mut HWND) };
            if is_ours(h) {
                *found = h;
                return 0;
            }
            1
        }
        let mut found: HWND = std::ptr::null_mut();
        // SAFETY: the function is called only during this call, on this thread. The others take any window, also one that is gone.
        unsafe {
            EnumWindows(Some(look), &mut found as *mut HWND as LPARAM);
            if found.is_null() {
                return false;
            }
            ShowWindow(found, SW_SHOW);
            SetForegroundWindow(found);
        }
        true
    }

    /// Kernel's window, hidden, of another process that runs the same file.
    fn is_ours(h: windows_sys::Win32::Foundation::HWND) -> bool {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible};
        let (mut class, mut title, mut path) = ([0u16; 64], [0u16; 64], [0u16; 1024]);
        // SAFETY: each buffer is given with its own length, and the handle of the process is closed.
        unsafe {
            if IsWindowVisible(h) != 0 {
                return false;
            }
            let c = GetClassNameW(h, class.as_mut_ptr(), 64).max(0) as usize;
            let t = GetWindowTextW(h, title.as_mut_ptr(), 64).max(0) as usize;
            if String::from_utf16_lossy(&class[..c]) != "Zed::Window" || String::from_utf16_lossy(&title[..t]) != "Kernel" {
                return false;
            }
            let mut id = 0;
            GetWindowThreadProcessId(h, &mut id);
            if id == 0 || id == std::process::id() {
                return false;
            }
            let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            if p.is_null() {
                return false;
            }
            let mut n = path.len() as u32;
            let ok = QueryFullProcessImageNameW(p, 0, path.as_mut_ptr(), &mut n) != 0;
            CloseHandle(p);
            let theirs = String::from_utf16_lossy(&path[..if ok { n as usize } else { 0 }]);
            std::env::current_exe().is_ok_and(|me| me.to_string_lossy().eq_ignore_ascii_case(&theirs))
        }
    }

    /// Shows the window, or hides it with its button in the task bar. False when the system gave no handle.
    pub fn show(window: &Window, on: bool) -> bool {
        let Ok(h) = HasWindowHandle::window_handle(window) else { return false };
        let RawWindowHandle::Win32(h) = h.as_raw() else { return false };
        // SAFETY: the handle is of a window of this thread that is alive, and the call keeps nothing.
        unsafe { ShowWindow(h.hwnd.get() as _, if on { SW_SHOW } else { SW_HIDE }) };
        true
    }
}

/// Elsewhere there is no icon, so nothing ever hides.
#[cfg(all(not(windows), not(test)))]
mod native {
    use super::Asked;
    use gpui::Window;

    pub struct Icon;

    pub fn icon() -> Option<Icon> {
        None
    }

    pub fn listen(_: async_channel::Sender<Asked>) {}

    pub fn wake() -> bool {
        false
    }

    pub fn show(_: &Window, _: bool) -> bool {
        false
    }
}

/// In a test the icon is there, and hiding always works.
#[cfg(test)]
mod native {
    use super::Asked;
    use gpui::Window;

    pub struct Icon;

    pub fn icon() -> Option<Icon> {
        Some(Icon)
    }

    pub fn listen(_: async_channel::Sender<Asked>) {}

    pub fn wake() -> bool {
        false
    }

    pub fn show(_: &Window, _: bool) -> bool {
        true
    }
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct Wants(pub bool);

#[cfg(test)]
impl Global for Wants {}

#[cfg(test)]
fn wanted(cx: &App) -> bool {
    cx.try_global::<Wants>().is_some_and(|w| w.0)
}

/// In a test, whether it was said that closing leaves Kernel beside the clock. Unless a test says otherwise, it was.
#[cfg(test)]
pub(crate) struct Told(pub bool);

#[cfg(test)]
impl Global for Told {}

#[cfg(test)]
fn told(cx: &App) -> bool {
    cx.try_global::<Told>().is_none_or(|t| t.0)
}

#[cfg(test)]
fn tell_done(cx: &mut App) {
    cx.set_global(Told(true));
}

/// The rules, in a window of the test platform. The icon and the hiding of Windows itself are not in it.
#[cfg(all(test, unix))]
mod tests {
    use super::{Tray, Wants, follow};
    use crate::filejobs::hands::*;
    use gpui::TestAppContext;

    fn hidden(cx: &mut TestAppContext) -> bool {
        cx.update(|cx| cx.default_global::<Tray>().hidden)
    }

    fn want(cx: &mut TestAppContext, on: bool) {
        cx.update(|cx| {
            cx.set_global(Wants(on));
            follow(cx);
        });
    }

    #[gpui::test]
    fn closing_hides_the_window_and_quit_still_ends_kernel(cx: &mut TestAppContext) {
        let dir = project("tray");
        let (k, cx) = open(cx, &dir);
        want(cx, true);
        k.update_in(cx, |k, w, cx| k.open_file(&dir.join("notes.txt"), w, cx));
        k.update(cx, |k, cx| k.editor().cloned().unwrap().update(cx, |e, _| e.buffer.insert("x")));
        // Closed with a file that is not saved: nothing is lost, so nothing is asked, and the window is only hidden.
        cx.update(quarter_kit::titlebar::close);
        cx.run_until_parked();
        assert!(hidden(cx) && !cx.has_pending_prompt() && cx.windows().len() == 1);
        // The icon brings it back.
        cx.cx.update(super::open);
        cx.run_until_parked();
        assert!(!hidden(cx));
        // Quit from the icon while it is hidden: the question needs a window that can be seen.
        cx.update(quarter_kit::titlebar::close);
        assert!(hidden(cx));
        cx.cx.update(crate::state::quit);
        cx.run_until_parked();
        assert!(!hidden(cx) && cx.has_pending_prompt(), "Quit asks about the file, in the window");
        // Cancel: Kernel goes on, and closing hides again.
        cx.simulate_prompt_answer("Cancel");
        cx.run_until_parked();
        cx.update(quarter_kit::titlebar::close);
        assert!(hidden(cx) && !cx.has_pending_prompt());
        // Don't save: the window really goes.
        cx.cx.update(crate::state::quit);
        cx.run_until_parked();
        cx.simulate_prompt_answer("Don't save");
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[gpui::test]
    fn turned_off_the_window_comes_back_and_closing_closes_it(cx: &mut TestAppContext) {
        let dir = project("tray-off");
        let (_k, cx) = open(cx, &dir);
        want(cx, true);
        cx.update(quarter_kit::titlebar::close);
        assert!(hidden(cx));
        want(cx, false);
        cx.run_until_parked();
        assert!(!hidden(cx), "no icon could bring it back");
        cx.update(quarter_kit::titlebar::close);
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
