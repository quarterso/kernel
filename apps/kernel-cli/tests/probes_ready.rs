//! The server that the window of Kernel starts for a probe: chosen as `kernel-cli probes` chooses it, and only when it is clear
//! which probe is meant. The USB devices are files made here as Linux lays them out. No real probe was tried.
#![cfg(target_os = "linux")]

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;
use kernel::probes::ready;
use std::os::unix::fs::PermissionsExt;

#[test]
fn the_window_gets_the_server_of_the_one_probe_and_of_no_other() {
    let p = Project::new("ready", &[("usb/1-0:1.0/bInterfaceClass", "09\n")]);
    // SAFETY: this is the only test of this program, and it has started no thread yet.
    unsafe {
        std::env::set_var("KERNEL_USB_DEVICES", p.root.join("usb"));
        std::env::set_var("PATH", p.base.join("bin"));
    }
    assert!(ready("stm32f4x").unwrap_err().contains("No debug probe"));
    let usb = |at: &str, serial: &str| {
        for (file, text) in [("idVendor", "0483"), ("idProduct", "374b"), ("product", "STM32 STLink"), ("serial", serial)] {
            p.put(&format!("usb/{at}/{file}"), &format!("{text}\n"));
        }
    };
    usb("1-1", "0669FF3535");
    // A name that would be a word of its own for the server is refused before anything is looked for.
    assert!(ready("x;shutdown").unwrap_err().contains("Only letters"));
    let tool = p.base.join("bin/openocd");
    std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
    std::fs::write(&tool, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let begun = std::time::Instant::now();
    let answer = ready(" stm32f4x ");
    // A closed port that gives no answer, as in WSL, is no reason to wait for minutes.
    assert!(begun.elapsed() < std::time::Duration::from_secs(20), "the person waited {:?}", begun.elapsed());
    match answer {
        Ok(r) => {
            assert_eq!((r.program.as_str(), r.server.as_str()), (tool.to_str().unwrap(), "127.0.0.1:3333"));
            assert_eq!(r.words, ["-f", "interface/stlink.cfg", "-c", "adapter serial 0669FF3535", "-f", "target/stm32f4x.cfg", "-c", "if {[catch {gdb report_data_abort enable}]} {catch {gdb_report_data_abort enable}}", "-c", "gdb_port 3333"]);
            assert_eq!(r.folder, p.base.join("bin"), "not the folder of the project");
        }
        // Another program of this computer has the port. Then it is said, and nothing is started over it.
        Err(e) => {
            assert!(e.contains("listens on port 3333"), "{e}");
            // To the stream itself: the test harness holds back what `println!` says when a test passes.
            use std::io::Write;
            let _ = writeln!(std::io::stdout().lock(), "\nSKIPPED: port 3333 is taken, so the server's words were NOT checked here");
        }
    }
    usb("1-2", "0669FF9999");
    assert!(ready("stm32f4x").unwrap_err().contains("2 probes are plugged in"));
}
