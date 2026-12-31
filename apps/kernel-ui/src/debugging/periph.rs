//! The tab Peripherals: the registers of a chip's peripherals by the names of the maker's SVD file, with their bits, read
//! from the chip each time it stands. A register whose reading would change the chip is not read.

use gpui::PathPromptOptions;

use super::*;

impl Kernel {
    /// Takes the one SVD file at the top of the project, when none was chosen.
    pub(super) fn find_svd(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.project.as_ref().filter(|p| p.debug.svd.is_none()) else { return };
        let found: Vec<PathBuf> = std::fs::read_dir(&p.root).into_iter().flatten().flatten().map(|e| e.path()).filter(|f| f.extension().is_some_and(|x| x.eq_ignore_ascii_case("svd"))).collect();
        if let [one] = found.as_slice() {
            let one = one.clone();
            self.use_svd(one, cx);
        }
    }

    fn choose_svd(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use this SVD file".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(p))) = rx.await
                && let Some(f) = p.first().cloned()
            {
                this.update(cx, |k, cx| k.use_svd(f, cx)).ok();
            }
        })
        .detach();
    }

    pub(super) fn use_svd(&mut self, file: PathBuf, cx: &mut Context<Self>) {
        match kernel::svd::names(&file) {
            Ok(names) => {
                let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
                (d.svd, d.peripherals, d.peripheral, d.peripheral_read) = (Some(file), names, None, None);
                self.keep_debug(cx);
            }
            Err(why) => self.tell("This SVD file was not read.", Some(why)),
        }
        cx.notify();
    }

    fn pick_peripheral(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_mut().map(|p| &mut p.debug) else { return };
        (d.peripheral, d.peripheral_read) = (Some(name), None);
        self.keep_debug(cx);
        self.read_peripheral(cx);
        cx.notify();
    }

    /// Asks the chip for the picked peripheral. Nothing when none is debugged.
    pub(super) fn read_peripheral(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.project.as_ref().map(|p| &p.debug) else { return };
        let (Some(svd), Some(name)) = (d.svd.clone(), d.peripheral.clone()) else { return };
        let Some(c) = d.live.as_ref().and_then(Live::chip).filter(|c| c.is_there()) else { return };
        let (send, got) = async_channel::bounded(1);
        c.order(kernel::chip_debug::Order::Peripheral { svd, name: name.clone(), answer: Box::new(move |v| _ = send.try_send(v)) });
        cx.spawn(async move |this, cx| {
            // No answer comes when the session has ended before.
            let Ok(out) = got.recv().await else { return };
            this.update(cx, |k, cx| {
                if let Some(d) = k.project.as_mut().map(|p| &mut p.debug).filter(|d| d.peripheral.as_deref() == Some(name.as_str())) {
                    d.peripheral_read = Some(out);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn peripherals_view(&self, d: &Debugging, on_chip: bool, cx: &Context<Self>) -> AnyElement {
        let t = &self.theme;
        let file = d.svd.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned());
        let choose = button(t, "svd-choose", file.as_ref().map_or_else(|| "Choose the SVD file…".to_string(), |f| format!("{f}, change…")), Some("folder-plus"), Kind::Quiet, cx.listener(|k, _, _, cx| k.choose_svd(cx)));
        let hint = match () {
            _ if file.is_none() => "The maker of the chip gives an SVD file that names every register. STM32CubeIDE and Keil packs contain it.",
            _ if !on_chip => "The registers are read from a chip, or from QEMU, while it is debugged.",
            _ if d.peripheral.is_none() => "Pick a peripheral.",
            _ if d.peripheral_read.is_none() => "It is read while the chip stands still: pause it.",
            _ => "",
        };
        let text = d.peripheral_read.as_ref().map(|r| match r {
            Ok(t) => t.clone(),
            Err(e) => e.clone(),
        });
        div().id("debug-peripherals").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().px_3().pb_2().gap_2()
            .child(div().flex().flex_none().child(choose))
            .child(div().flex().flex_none().flex_wrap().gap_1().children(d.peripherals.iter().enumerate().map(|(i, name)| {
                let (kind, name) = (if d.peripheral.as_ref() == Some(name) { Kind::Primary } else { Kind::Quiet }, name.clone());
                button(t, ("peripheral", i), name.clone(), None, kind, cx.listener(move |k, _, _, cx| k.pick_peripheral(name.clone(), cx)))
            })))
            .when(!hint.is_empty(), |x| x.child(div().flex_none().text_size(px(12.)).text_color(c(t.ink_3)).child(hint)))
            .children(text.map(|text| {
                div().flex().flex_col().flex_none().font_family(t.font_mono).text_size(px(12.)).line_height(px(17.))
                    .children(text.lines().map(|l| div().flex_none().min_h(px(17.)).child(l.to_string())))
            }))
            .into_any_element()
    }
}
