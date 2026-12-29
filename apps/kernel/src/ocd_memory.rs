//! The memory of a chip while its program runs (row 42), through the Tcl port of OpenOCD (https://openocd.org/doc/html/Tcl-Scripting-API.html).
//!
//! The GDB port answers nothing while the core runs. OpenOCD has a second port, 6666 when nothing else is set, that takes its
//! own commands at any time; each command and each answer ends with the byte 0x1a. `read_memory` (OpenOCD 0.12) goes over the
//! debug port of the chip straight to its bus, so a Cortex-M is not stopped for it. A value of 1, 2 or 4 bytes at an even
//! place is read at once. A larger one is read in parts, and the program can write it in between.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const END: u8 = 0x1a;

pub(crate) struct Memory {
    s: TcpStream,
}

/// The width of one access in bits, and how many: a value is never read in smaller parts than the bus allows.
fn access(at: u32, n: usize) -> (usize, usize) {
    let bytes = [4usize, 2].into_iter().find(|w| n.is_multiple_of(*w) && (at as usize).is_multiple_of(*w)).unwrap_or(1);
    (8 * bytes, n / bytes)
}

/// The bytes of an answer such as "0x12 0x3400".
fn values(text: &str, width: usize, count: usize) -> Option<Vec<u8>> {
    let words: Option<Vec<u32>> = text.split_whitespace().map(|w| u32::from_str_radix(w.strip_prefix("0x")?, 16).ok()).collect();
    let words = words.filter(|w| w.len() == count && w.iter().all(|v| width == 32 || v >> width == 0))?;
    Some(words.iter().flat_map(|v| v.to_le_bytes()[..width / 8].to_vec()).collect())
}

impl Memory {
    pub(crate) fn connect(at: &str) -> Result<Memory, String> {
        let time = Duration::from_secs(5);
        let addr = at.to_socket_addrs().map_err(|e| format!("{at}: {e}"))?.next().ok_or_else(|| format!("{at} names no address"))?;
        let s = TcpStream::connect_timeout(&addr, time).map_err(|e| format!("{at} cannot be reached: {e}"))?;
        s.set_read_timeout(Some(time)).map_err(|e| e.to_string())?;
        Ok(Memory { s })
    }

    pub(crate) fn read(&mut self, at: u32, n: usize) -> Result<Vec<u8>, String> {
        let (width, count) = access(at, n);
        let mut ask = format!("read_memory {at:#x} {width} {count}").into_bytes();
        ask.push(END);
        self.s.write_all(&ask).map_err(|e| format!("the Tcl port of OpenOCD: {e}"))?;
        let mut answer: Vec<u8> = vec![];
        let mut one = [0u8];
        loop {
            self.s.read_exact(&mut one).map_err(|e| format!("the Tcl port of OpenOCD did not answer: {e}"))?;
            if one[0] == END {
                break;
            }
            answer.push(one[0]);
            if answer.len() > 65536 {
                return Err("the answer of the Tcl port of OpenOCD has no end".into());
            }
        }
        let text = String::from_utf8_lossy(&answer).into_owned();
        values(&text, width, count).ok_or_else(|| format!("OpenOCD did not read {n} bytes at {at:#010x}: it says \"{}\"", crate::semihost::shown(text.trim().as_bytes())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_read_at_once_where_the_bus_allows_it() {
        assert_eq!([access(0x2000_0004, 4), access(0x2000_0002, 4), access(0x2000_0001, 2), access(0x2000_0000, 8), access(0x2000_0000, 1)], [(32, 1), (16, 2), (8, 2), (32, 2), (8, 1)]);
        assert_eq!(values("0x12345678 0x1", 32, 2), Some(vec![0x78, 0x56, 0x34, 0x12, 1, 0, 0, 0]));
        assert_eq!(values("0xfffc", 16, 1), Some(vec![0xfc, 0xff]));
        assert_eq!([values("0x1", 32, 2), values("0x100", 8, 1), values("invalid command name", 8, 1), values("", 8, 1)], [None, None, None, None]);
    }
}
