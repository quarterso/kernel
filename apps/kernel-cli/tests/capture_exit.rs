//! `kernel-cli decode`, `packets` and `sniff` as programs. The captures in `fixtures/` are made by
//! `fixtures/make_captures.py`, which writes the wire formats on its own (CAN CRC-15 by polynomial long division, BLE
//! CRC-24 in the other bit order than the app's); what is expected here is what that script put in. All made up: no
//! file of a real analyser, sniffer or device.

use std::process::Command;

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let out = Command::new(env!("CARGO_BIN_EXE_kernel-cli")).args(args).current_dir(dir).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[track_caller]
fn has(out: &str, all: &[&str]) {
    for w in all {
        assert!(out.contains(w), "not found: {w}\n{out}");
    }
}

#[test]
fn uart_bytes_and_a_broken_stop_bit() {
    let (code, out, err) = run(&["decode", "uart", "uart.csv", "--rx", "RX", "--baud", "9600"]);
    assert_eq!(code, Some(0), "{out}{err}");
    has(&out, &["bytes: 48 69 00", "as text: Hi.", "Byte at 1 ms: 0x48 'H'", "All 3 checks PASS."]);
    let (code, out, _) = run(&["decode", "uart", "uart_framing.csv", "--rx", "RX", "--baud", "9600"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["0x55", "framing error"]);
    // Even parity on a line without parity: 'H' has two ones, so the bit that is read as parity (the stop bit, 1) is wrong.
    let (code, out, _) = run(&["decode", "uart", "uart.csv", "--rx", "RX", "--baud", "9600", "--parity", "even"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["Wrong parity bit"]);
    assert_eq!(run(&["decode", "uart", "uart.csv", "--rx", "TX", "--baud", "9600"]).0, Some(2));
}

/// The byte 0x48 at 1 ms and at 10 ms, 9600 baud, a sample every 10 us for 12 ms, without those between `from` and `to` (us).
/// With `broken` the line is low in the stop bit of the first byte.
fn sampled(name: &str, from: u32, to: u32, broken: bool) -> String {
    let bit = 1e6 / 9600.0;
    let mut s = "time (us),RX\n".to_string();
    for t in (0..=12_000_u32).step_by(10).filter(|t| *t <= from || *t >= to) {
        let mut high = true;
        for start in [1_000_u32, 10_000] {
            if t < start {
                continue;
            }
            let k = (f64::from(t - start) / bit) as u32;
            if k == 0 || (1..=8).contains(&k) && (0x48_u32 >> (k - 1)) & 1 == 0 || k == 9 && broken && start == 1_000 {
                high = false;
            }
        }
        s += &format!("{t},{}\n", u8::from(high));
    }
    let p = std::env::temp_dir().join(format!("kernel-decode-{}-{name}.csv", std::process::id()));
    std::fs::write(&p, s).unwrap();
    p.to_string_lossy().into_owned()
}

/// What was sent while the analyser lost its samples is not in the file. A byte that is seen to be broken stays FAIL.
#[test]
fn samples_that_are_missing_are_not_checked() {
    let uart = |file: &str| run(&["decode", "uart", file, "--rx", "RX", "--baud", "9600"]);
    let (code, out, err) = uart(&sampled("whole", 0, 0, false));
    assert_eq!(code, Some(0), "{out}{err}");
    has(&out, &["bytes: 48 48"]);
    let (code, out, _) = uart(&sampled("hole", 4_000, 8_000, false));
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["he capture has no sample from"]);
    let (code, out, _) = uart(&sampled("broken", 4_000, 8_000, true));
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["framing error", "he capture has no sample from"]);
}

#[test]
fn i2c_transfers_and_an_address_nobody_answers() {
    let (code, out, err) = run(&["decode", "i2c", "i2c.csv", "--scl", "SCL", "--sda", "SDA"]);
    assert_eq!(code, Some(0), "{out}{err}");
    has(&out, &["write to 0x68 ACK: 0x75 ACK", "read from 0x68 ACK: 0x71 NACK", "All 2 checks PASS."]);
    let (code, out, _) = run(&["decode", "i2c", "i2c_nack.csv", "--scl", "SCL", "--sda", "SDA"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["write to 0x23 NACK", "No device acknowledged the address"]);
}

#[test]
fn spi_words_and_a_cut_word() {
    let a = ["--sck", "SCK", "--mosi", "MOSI", "--miso", "MISO", "--cs", "CS", "--mode", "0"];
    let (code, out, err) = run(&[&["decode", "spi", "spi.csv"][..], &a].concat());
    assert_eq!(code, Some(0), "{out}{err}");
    has(&out, &["MOSI 0x9F 0x00, MISO 0xFF 0xEF"]);
    let (code, out, _) = run(&[&["decode", "spi", "spi_cut.csv"][..], &a].concat());
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["MOSI 0x9F, MISO 0xFF", "5 bits of a word are left over"]);
}

#[test]
fn can_frames_their_crc_and_ack() {
    let (code, out, err) = run(&["decode", "can", "can.csv", "--rx", "RX", "--bitrate", "500000"]);
    assert_eq!(code, Some(0), "{out}{err}");
    has(&out, &["data frame id 0x123, DLC 4: DE AD BE EF, CRC 0x4E6B", "data frame id 0x18DAF110, DLC 3: 00 00 00, CRC 0x031A"]);
    let (code, out, _) = run(&["decode", "can", "can_bad.csv", "--rx", "RX", "--bitrate", "500000"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["CRC 0x25FF on the wire, 0x25FE from the bits", "id 0x124", "No node acknowledged the frame"]);
    // At the wrong bit rate nothing may pass.
    assert_ne!(run(&["decode", "can", "can.csv", "--rx", "RX", "--bitrate", "125000"]).0, Some(0));
}

#[test]
fn a_network_capture_is_read_and_its_faults_are_told() {
    let (code, out, err) = run(&["packets", "net.pcap"]);
    assert_eq!(code, Some(0), "{out}{err}");
    has(&out, &["packets: 9 in the file, 9 shown here", "protocols: arp 1, dns 2, mqtt 2, tcp 4", "who has 192.168.1.1? tell 192.168.1.50", "query api.example.test", "reply api.example.test: no such name", "MQTT PUBLISH len 12, topic temp/1", "seen: retransmission: 1 times: packet 8", "seen: reset: 1 times: packet 9", "seen: dns-error: 1 times: packet 3", "DNS names: api.example.test"]);
    let (code, out, _) = run(&["packets", "net.pcap", "--fail-on", "reset,retransmission"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["No reset: 1 times: packet 9", "No retransmission: 1 times: packet 8"]);
    let (_, out, _) = run(&["packets", "net.pcap", "--only", "dns"]);
    has(&out, &["9 in the file, 2 shown here"]);
    // The reset is packet 9, a TCP one: `--only dns` lists the 2 DNS packets and still fails on it.
    let (code, out, _) = run(&["packets", "net.pcap", "--only", "dns", "--fail-on", "reset"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["9 in the file, 2 shown here", "No reset: 1 times: packet 9"]);
    let (_, out, _) = run(&["packets", "net.pcap", "--packet", "1"]);
    has(&out, &["0000  ff ff ff ff ff ff 02 00 00 00 00 02 08 06 00 01"]);
    let (code, out, _) = run(&["packets", "net_cut.pcap"]);
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["The file ends inside packet 9"]);
    // Packet 9 is the reset: that none was seen in the first 8 is no PASS.
    let (code, out, _) = run(&["packets", "net_cut.pcap", "--fail-on", "reset"]);
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["Not checked No reset"]);
    let (code, out, _) = run(&["packets", "net_badsum.pcap"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["IPv4 header checksums: wrong in packet 1"]);
    let (code, out, _) = run(&["packets", "net6.pcapng"]);
    assert_eq!(code, Some(0), "{out}");
    has(&out, &["[fe80::1]:5000 -> [fe80::2]:6000", "1 pcapng packets"]);
    assert_eq!(run(&["packets", "uart.csv"]).0, Some(2));
}

/// One ARP packet has no IPv4 header, so nothing is said of header checksums.
#[test]
fn a_capture_without_ipv4_gives_no_answer_for_its_checksums() {
    let mut b: Vec<u8> = vec![0xd4, 0xc3, 0xb2, 0xa1, 2, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 1, 0, 0, 0];
    b.extend([0, 0, 0, 0, 0, 0, 0, 0, 42, 0, 0, 0, 42, 0, 0, 0]);
    b.extend([0xff; 6]);
    b.extend([2, 0, 0, 0, 0, 1, 8, 6, 0, 1, 8, 0, 6, 4, 0, 1, 2, 0, 0, 0, 0, 1, 192, 168, 1, 50, 0, 0, 0, 0, 0, 0, 192, 168, 1, 1]);
    let p = std::env::temp_dir().join(format!("kernel-arp-{}.pcap", std::process::id()));
    std::fs::write(&p, b).unwrap();
    let (code, out, err) = run(&["packets", &p.to_string_lossy()]);
    let _ = std::fs::remove_file(&p);
    assert_eq!(code, Some(0), "{out}{err}");
    has(&out, &["who has 192.168.1.1? tell 192.168.1.50", "The file is whole"]);
    assert!(!out.contains("header checksums"), "{out}");
}

#[test]
fn ble_over_the_air_and_at_the_host() {
    let (code, out, err) = run(&["sniff", "ble.pcap"]);
    assert_eq!(code, Some(3), "{out}{err}");
    has(&out, &["ADV_IND AA:BB:CC:DD:EE:01 \"Sensor\"", "CONNECT_IND from 11:22:33:44:55:66 to AA:BB:CC:DD:EE:01, access address 50654A2D", "ATT write request handle 0x002A value 01 02", "ATT notification handle 0x002B value 19", "LL terminate: supervision timeout (0x08)", "packets with a right CRC: 5", "disconnected: supervision timeout: 1 times: record 5"]);
    let (code, out, _) = run(&["sniff", "ble_crc.pcap"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["wrong CRC: 1 times: record 1"]);
    let (code, out, _) = run(&["sniff", "ble_noconn.pcap"]);
    assert_eq!(code, Some(5), "{out}");
    has(&out, &["2 packets of a connection whose CONNECT_IND is not in the file", "Not checked No failed operation in the capture"]);
    let (code, out, _) = run(&["sniff", "ble_nordic.pcap"]);
    assert_eq!(code, Some(0), "{out}");
    has(&out, &["ADV_IND AA:BB:CC:DD:EE:01 \"Sensor\""]);
    let (code, out, _) = run(&["sniff", "hci.btsnoop"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["host > Reset", "complete: Reset, success", "connected to AA:BB:CC:DD:EE:01 handle 64 as central", "ATT read request handle 0x002A", "insufficient authentication (0x05)", "a piece of a frame, 3 of 9 bytes", "ATT notification handle 0x002B value 19 1a", "the other side ended the connection (0x13)", "1 times: record 5"]);
    assert!(!out.contains("disconnected: the other side"), "{out}");
}

#[test]
fn usb_transfers_descriptors_and_stalls() {
    let (code, out, err) = run(&["sniff", "usb.pcap"]);
    assert_eq!(code, Some(3), "{out}{err}");
    has(&out, &["GET_DESCRIPTOR device 0 length 18", "vendor 0x0483 product 0x5740", "string \"Scope\"", "68 69", "USB device 1.5 endpoint 0x01: stall: 1 times: record 6"]);
    let (code, out, _) = run(&["sniff", "usbpcap.pcap"]);
    assert_eq!(code, Some(3), "{out}");
    has(&out, &["vendor 0x0483 product 0x5740", "USB device 1.3 endpoint 0x81: stall: 1 times: record 3"]);
    assert_eq!(run(&["sniff", "net.pcap"]).0, Some(2));
}

/// MISO read from the column of MOSI shows an answer that no device gave: 0x9F 0x00 for the master and for the device alike.
/// In the capture the device answers 0xFF 0xEF.
#[test]
fn one_column_for_two_wires_is_refused() {
    let spi = |miso: &str| run(&["decode", "spi", "spi.csv", "--sck", "SCK", "--mosi", "MOSI", "--miso", miso, "--cs", "CS", "--mode", "0"]);
    let (code, out, err) = spi("MOSI");
    assert_eq!((code, out.as_str()), (Some(2), ""), "{err}");
    has(&err, &["the column MOSI is named for two wires"]);
    let (code, out, _) = run(&["decode", "i2c", "i2c.csv", "--scl", "SCL", "--sda", "SCL"]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    let (code, out, err) = spi("MISO");
    assert_eq!(code, Some(0), "{out}{err}");
    has(&out, &["MOSI 0x9F 0x00, MISO 0xFF 0xEF"]);
}
