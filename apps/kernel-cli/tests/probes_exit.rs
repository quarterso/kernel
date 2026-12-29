//! Row 36: the probes that are plugged in are listed, one of them is chosen, and its GDB server is started. The USB devices are
//! files made here as Linux lays them out, and `openocd` is a stand-in that writes down its words and listens on its port. No
//! real probe was tried.
#![cfg(target_os = "linux")]

#[path = "jobs_c/common.rs"]
mod common;
use common::Project;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn usb(p: &Project, at: &str, ids: (&str, &str), product: &str, serial: &str) {
    p.put(&format!("usb/{at}/idVendor"), &format!("{}\n", ids.0));
    p.put(&format!("usb/{at}/idProduct"), &format!("{}\n", ids.1));
    p.put(&format!("usb/{at}/product"), &format!("{product}\n"));
    if !serial.is_empty() {
        p.put(&format!("usb/{at}/serial"), &format!("{serial}\n"));
    }
}

/// OpenOCD is told to say when it could not read memory. Without this it gives zeros, which look like a value.
const HONEST: &str = "if {[catch {gdb report_data_abort enable}]} {catch {gdb_report_data_abort enable}}";

fn probes(p: &Project, args: &[&str]) -> (i32, String) {
    let path = format!("{}:/usr/bin:/bin", p.base.join("bin").display());
    let o = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).arg("probes").args(args).current_dir(&p.root).env("KERNEL_USB_DEVICES", p.root.join("usb")).env("PATH", path).output().unwrap();
    (o.status.code().unwrap(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

#[test]
fn row_36_one_of_several_probes_is_chosen_and_its_server_started() {
    let p = Project::new("probes", &[("usb/1-0:1.0/bInterfaceClass", "09\n"), ("interface/stlink.cfg", "a file of the project that must not be read\n")]);
    assert_eq!(probes(&p, &[]).0, 5, "no probe is there");
    usb(&p, "1-1", ("0483", "374b"), "STM32 STLink", "0669FF3535");
    usb(&p, "1-2", ("1366", "0101"), "J-Link", "000683012345");
    usb(&p, "1-3", ("2e8a", "000c"), "Debug Probe (CMSIS-DAP)", "E6614103E7");
    usb(&p, "1-4", ("0403", "6001"), "FT232R USB UART", "A50285BI");
    let (code, out) = probes(&p, &[]);
    assert_eq!((code, out.as_str()), (0, "000683012345\tJ-Link\t1366:0101 J-Link\n0669FF3535\tST-LINK\t0483:374b STM32 STLink\nE6614103E7\tCMSIS-DAP\t2e8a:000c Debug Probe (CMSIS-DAP)\n"));
    // Three are there and none is chosen: no server for any of them.
    let (code, out) = probes(&p, &["--target", "stm32f4x", "--start"]);
    assert!(code == 5 && out.contains("Give --pick"), "{out}");
    // Each server is told the serial number of the one that is meant.
    let (code, out) = probes(&p, &["--pick", "3535", "--target", "stm32f4x"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains(&format!("openocd -f interface/stlink.cfg -c \"adapter serial 0669FF3535\" -f target/stm32f4x.cfg -c \"{HONEST}\" -c \"gdb_port 3333\"\n")), "{out}");
    let (_, out) = probes(&p, &["--pick", "000683012345", "--target", "STM32F407VG", "--port", "2331"]);
    assert!(out.contains("JLinkGDBServer -select USB=000683012345 -device STM32F407VG -if SWD -port 2331\n"), "{out}");
    let (_, out) = probes(&p, &["--pick", "e6614103e7", "--target", "rp2040", "--with", "pyocd"]);
    assert!(out.contains("pyocd gdbserver -u E6614103E7 -t rp2040 -p 3333\n"), "{out}");
    assert_eq!(probes(&p, &["--pick", "999", "--target", "rp2040"]).0, 2);
    assert_eq!(probes(&p, &["--pick", "3535", "--target", "x;shutdown"]).0, 2);
    assert_eq!(probes(&p, &["--pick", "3535", "--target", "x", "--with", "jlink"]).0, 2);

    // The server gets its words, in a folder that is not the project's.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
    let start = ["--pick", "3535", "--target", "stm32f4x", "--port", port.as_str(), "--start"];
    let tool = p.base.join("bin/openocd");
    std::fs::create_dir_all(tool.parent().unwrap()).unwrap();
    std::fs::write(&tool, "#!/bin/sh\nfor w in \"$@\"; do echo \"$w\"; done > \"$0.said\"\npwd > \"$0.where\"\ntest ! -e \"$0.fails\"\n").unwrap();
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (code, out) = probes(&p, &start);
    assert!(code == 0 && out.contains(&format!("--server 127.0.0.1:{port}")), "{out}");
    let said = |f: &str| std::fs::read_to_string(p.base.join("bin").join(f)).unwrap();
    assert_eq!(said("openocd.said"), format!("-f\ninterface/stlink.cfg\n-c\nadapter serial 0669FF3535\n-f\ntarget/stm32f4x.cfg\n-c\n{HONEST}\n-c\ngdb_port {port}\n"));
    assert_eq!(said("openocd.where").trim(), p.base.join("bin").to_str().unwrap(), "the project's own interface/stlink.cfg is not found there");
    std::fs::write(p.base.join("bin/openocd.fails"), "").unwrap();
    assert_eq!(probes(&p, &start).0, 3);
    // Another server is on the port.
    let taken = std::net::TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
    let (code, out) = probes(&p, &start);
    assert!(code == 2 && out.contains("listens on port"), "{out}");
    drop(taken);

    // A probe without a serial number cannot be named to a server.
    let one = Project::new("probes-bare", &[]);
    usb(&one, "2-1", ("0d28", "0204"), "DAPLink", "");
    let (code, out) = probes(&one, &["--target", "nrf52"]);
    assert!(code == 5 && out.contains("no serial number"), "{out}");
}
