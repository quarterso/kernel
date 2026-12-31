//! The RTT log of a chip in the tab "What it writes": what the firmware writes with SEGGER_RTT_printf, as it comes, read
//! through the GDB server of any probe. No serial pin is needed.

use super::*;

/// Where OpenOCD listens when nothing else is said.
const USUAL: &str = "127.0.0.1:3333";
/// Lines that are kept of a log that runs.
const KEEP: usize = 4000;

/// Adds a piece of the log: a line that has no end yet takes what comes next.
fn add(output: &mut VecDeque<(bool, String)>, text: &str) {
    for piece in text.split_inclusive('\n') {
        match output.back_mut() {
            Some((false, last)) if !last.ends_with('\n') && last.len() < 4000 => last.push_str(piece),
            _ => output.push_back((false, piece.to_string())),
        }
    }
    let over = output.len().saturating_sub(KEEP);
    output.drain(..over);
}

impl Kernel {
    /// Starts to read the RTT log, or stops it.
    pub(super) fn turn_rtt(&mut self, cx: &mut Context<Self>) {
        self.below = Some(Below::Debug);
        let built = self.built_elf().or_else(|| self.project.as_ref().and_then(|p| kernel::emulate::newest_elf(&p.root)));
        let emulated = self.emulated_server();
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        d.side = Side::Output;
        if let Some(stop) = d.rtt.take() {
            stop.store(true, Ordering::Relaxed);
            return cx.notify();
        }
        if d.live.is_some() || d.starting.is_some() {
            self.note("The RTT log is not read while a program is debugged.", Some("Stop the debugger first: the server of the probe takes one at a time.".into()), false, None);
            return cx.notify();
        }
        let Some(elf) = d.program.clone().filter(|p| d.chips.contains(p)).or(built) else {
            d.said = Some(("There is no built firmware to find the RTT log in. Build the project first.".into(), false));
            return cx.notify();
        };
        let typed = d.server.as_ref().map(|i| i.read(cx).text().trim().to_string()).filter(|t| !t.is_empty());
        // Firmware that runs with no board is read where it runs.
        let typed = emulated.or(typed).unwrap_or_else(|| USUAL.to_string());
        let server = match kernel::chip_debug::address(&typed) {
            Ok(a) => a,
            Err(words) => {
                d.said = Some((words, false));
                return cx.notify();
            }
        };
        let stop = Arc::new(AtomicBool::new(false));
        d.rtt = Some(stop.clone());
        d.said = Some((format!("Reading the RTT log through {server}"), true));
        d.output.clear();
        let (send, got) = async_channel::unbounded::<Result<String, Option<String>>>();
        let flag = stop.clone();
        std::thread::spawn(move || {
            let tell = |text: String| _ = send.send_blocking(Ok(text));
            let end = kernel::rtt::follow(&server, &elf, &flag, &tell);
            _ = send.send_blocking(Err(end.err()));
        });
        cx.spawn(async move |this, cx| {
            while let Ok(first) = got.recv().await {
                let mut all = vec![first];
                while let Ok(more) = got.try_recv() {
                    all.push(more);
                }
                let on = this.update(cx, |k, cx| {
                    let Some(d) = k.project.as_mut().map(|p| &mut p.debug) else { return false };
                    // An older reading has nothing to say any more.
                    if d.rtt.as_ref().is_some_and(|s| !Arc::ptr_eq(s, &stop)) {
                        return false;
                    }
                    let mut on = true;
                    for n in all {
                        match n {
                            Ok(text) => add(&mut d.output, &text),
                            Err(why) => {
                                (d.rtt, on) = (None, false);
                                d.said = Some(why.map_or_else(|| ("The RTT log was stopped. The chip was let run.".to_string(), true), |w| (format!("The RTT log ended: {w}"), false)));
                            }
                        }
                    }
                    // The button is the first child, and the tab draws the last 1200 lines.
                    d.output_scroll.scroll_to_item(d.output.len().min(1200));
                    cx.notify();
                    on
                });
                if !matches!(on, Ok(true)) {
                    // The window or the project is gone: the thread ends, and lets the chip run.
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
            }
        })
        .detach();
        cx.notify();
    }

    /// The button over what a program writes. None while a program is debugged.
    pub(super) fn rtt_button(&self, d: &Debugging, cx: &Context<Self>) -> Option<AnyElement> {
        if d.live.is_some() || d.starting.is_some() {
            return None;
        }
        let t = &self.theme;
        let (label, mark) = if d.rtt.is_some() { ("Stop reading RTT", "square") } else { ("Read the RTT log of the chip", "play") };
        Some(div().flex().flex_none().py_1().font_family(t.font_ui).child(button(t, "rtt-turn", label, Some(mark), Kind::Quiet, cx.listener(|k, _, _, cx| k.turn_rtt(cx)))).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_of_the_log_make_whole_lines() {
        let mut out = VecDeque::new();
        for piece in ["temp ", "21\nte", "mp 22\n"] {
            add(&mut out, piece);
        }
        assert_eq!(out.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["temp 21\n", "temp 22\n"]);
    }
}
