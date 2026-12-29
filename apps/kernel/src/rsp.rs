//! The remote protocol of GDB, as far as Kernel speaks it itself: memory, core registers, a breakpoint of the chip, go on and
//! stop. The other side is the server of a probe (OpenOCD, J-Link, pyOCD, ST-LINK) on a TCP port.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

const ANSWER: Duration = Duration::from_secs(5);

/// r15 of an Arm core.
pub(crate) const PC: usize = 15;
/// r14, the return address.
pub(crate) const LR: usize = 14;

pub(crate) struct Server {
    s: TcpStream,
    /// What the server printed for a person (its `O` packets).
    pub(crate) console: Vec<u8>,
    /// The connection is gone, or an answer did not come in its time. A late one would be taken for the answer to the next
    /// question, so nothing that is read from here on counts.
    pub(crate) lost: bool,
}

/// Whether a packet says that the core stopped: T or S and two hex digits.
fn stop_reply(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() >= 3 && matches!(b[0], b'T' | b'S') && b[1].is_ascii_hexdigit() && b[2].is_ascii_hexdigit()
}

pub(crate) fn unhex(t: &str) -> Option<Vec<u8>> {
    if t.len() % 2 != 0 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).ok()).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

impl Server {
    pub(crate) fn connect(at: &str) -> Result<Server, String> {
        let addr = at.to_socket_addrs().map_err(|e| format!("{at}: {e}"))?.next().ok_or_else(|| format!("{at} names no address"))?;
        let s = TcpStream::connect_timeout(&addr, ANSWER).map_err(|e| format!("{at} cannot be reached: {e}"))?;
        s.set_read_timeout(Some(ANSWER)).map_err(|e| e.to_string())?;
        // Each question is a small packet, and waits for no other one to go out with.
        let _ = s.set_nodelay(true);
        Ok(Server { s, console: vec![], lost: false })
    }

    /// Notes that the connection is not to be trusted any more when this went wrong.
    fn kept<T>(&mut self, r: Result<T, String>) -> Result<T, String> {
        self.lost |= r.is_err();
        r
    }

    /// Looks whether the other side has closed the connection, while nothing is asked.
    pub(crate) fn alive(&mut self) -> bool {
        let mut b = [0u8];
        if self.s.set_nonblocking(true).is_err() {
            self.lost = true;
        }
        match self.s.peek(&mut b) {
            Ok(0) => self.lost = true,
            Err(e) if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => self.lost = true,
            _ => {}
        }
        if self.s.set_nonblocking(false).is_err() {
            self.lost = true;
        }
        !self.lost
    }

    fn byte(&mut self) -> Result<u8, String> {
        let mut b = [0u8];
        let r = self.s.read_exact(&mut b).map_err(|e| format!("the GDB server did not answer: {e}"));
        self.kept(r)?;
        Ok(b[0])
    }

    pub(crate) fn send(&mut self, body: &str) -> Result<(), String> {
        self.send_bytes(body.as_bytes())
    }

    fn send_bytes(&mut self, body: &[u8]) -> Result<(), String> {
        let sum = body.iter().fold(0u8, |a, b| a.wrapping_add(*b));
        let mut all = vec![b'$'];
        all.extend(body);
        all.extend(format!("#{sum:02x}").bytes());
        let r = self.s.write_all(&all).map_err(|e| e.to_string());
        self.kept(r)
    }

    /// How long an answer may take, for a server that erases flash before it answers.
    pub(crate) fn patience(&mut self, time: Duration) -> Result<(), String> {
        self.s.set_read_timeout(Some(time)).map_err(|e| e.to_string())
    }

    /// The rest of a packet whose `$` was read.
    fn rest(&mut self) -> Result<String, String> {
        let mut reply: Vec<u8> = vec![];
        loop {
            match self.byte()? {
                b'#' => break,
                // Run length: the byte before, again (n - 29) times.
                b'*' => {
                    let n = self.byte()?.saturating_sub(29);
                    let last = *reply.last().ok_or("the GDB server's answer is not the remote protocol")?;
                    reply.extend(std::iter::repeat_n(last, n as usize));
                }
                // An escaped byte, as in the memory map.
                b'}' => reply.push(self.byte()? ^ 0x20),
                c => reply.push(c),
            }
            if reply.len() > 65536 {
                return Err("the GDB server's answer is too long".into());
            }
        }
        let _ = (self.byte()?, self.byte()?);
        self.s.write_all(b"+").map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&reply).into_owned())
    }

    /// Keeps a text that the server prints. Anything else is given back.
    fn printed(&mut self, t: String) -> Option<String> {
        let text = t.strip_prefix('O').filter(|h| *h != "K").and_then(unhex);
        match text {
            Some(text) => {
                self.console.extend(text);
                None
            }
            None => Some(t),
        }
    }

    /// Sends one packet and gives its answer. An empty one means that the server does not know the packet.
    pub(crate) fn ask(&mut self, body: &str) -> Result<String, String> {
        self.ask_bytes(body.as_bytes())
    }

    /// The same for a packet that holds plain bytes. Its `}`, `#`, `$` and `*` are escaped already.
    pub(crate) fn ask_bytes(&mut self, body: &[u8]) -> Result<String, String> {
        self.send_bytes(body)?;
        // A server can print while it works; one that only prints is not waited for without an end.
        let until = Instant::now() + Duration::from_secs(300);
        loop {
            while self.byte()? != b'$' {}
            let t = self.rest();
            let t = self.kept(t)?;
            // A core that stopped by itself just when it was told to stop is told of twice. The second time is no answer.
            if let Some(t) = self.printed(t).filter(|t| body == b"?" || !stop_reply(t)) {
                return Ok(t);
            }
            if Instant::now() > until {
                return self.kept(Err("the GDB server prints and does not answer".into()));
            }
        }
    }

    /// The remote protocol's `m ADDRESS,LENGTH`. Nothing when the server cannot read all of it.
    pub(crate) fn read(&mut self, at: u64, length: u64) -> Result<Option<Vec<u8>>, String> {
        let t = self.ask(&format!("m{at:x},{length:x}"))?;
        Ok(unhex(&t).filter(|b| b.len() as u64 == length))
    }

    /// `n` bytes, however many packets that takes.
    pub(crate) fn all(&mut self, at: u32, n: usize) -> Result<Vec<u8>, String> {
        let mut out = vec![];
        while out.len() < n {
            let from = u64::from(at) + out.len() as u64;
            let part = (n - out.len()).min(256);
            out.extend(self.read(from, part as u64)?.ok_or_else(|| format!("the memory at {from:#010x} could not be read"))?);
        }
        Ok(out)
    }

    pub(crate) fn write(&mut self, at: u32, bytes: &[u8]) -> Result<(), String> {
        match self.ask(&format!("M{at:x},{:x}:{}", bytes.len(), hex(bytes)))?.as_str() {
            "OK" => Ok(()),
            _ => Err(format!("the GDB server did not write {} bytes at {at:#010x}", bytes.len())),
        }
    }

    /// r0 to r12, sp, lr and pc of an Arm core.
    pub(crate) fn registers(&mut self) -> Result<[u32; 16], String> {
        let t = self.ask("g")?;
        let b = t.get(..128).and_then(unhex).ok_or("the GDB server gave no core registers of an Arm core")?;
        let mut out = [0u32; 16];
        for (r, w) in out.iter_mut().zip(b.chunks_exact(4)) {
            *r = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        }
        Ok(out)
    }

    pub(crate) fn set_register(&mut self, n: usize, v: u32) -> Result<(), String> {
        match self.ask(&format!("P{n:x}={}", hex(&v.to_le_bytes())))?.as_str() {
            "OK" => Ok(()),
            _ => Err(format!("the GDB server did not set r{n}")),
        }
    }

    /// `monitor TEXT`, a command of the server itself.
    pub(crate) fn monitor(&mut self, text: &str) -> Result<(), String> {
        match self.ask(&format!("qRcmd,{}", hex(text.as_bytes())))? {
            t if t == "OK" => Ok(()),
            t if t.is_empty() => Err(format!("the GDB server does not take \"monitor {text}\"")),
            // The text of the answer can come as the answer itself.
            t => match unhex(&t) {
                Some(b) if !t.starts_with('E') => {
                    self.console.extend(b);
                    Ok(())
                }
                _ => Err(format!("the GDB server refused \"monitor {text}\" ({t})")),
            },
        }
    }

    /// Lets the core go on.
    pub(crate) fn go(&mut self) -> Result<(), String> {
        self.send("c")
    }

    /// Why the core stopped, or nothing when it still runs at `until`.
    pub(crate) fn stopped(&mut self, until: Instant) -> Result<Option<String>, String> {
        loop {
            self.s.set_read_timeout(Some(Duration::from_millis(100))).map_err(|e| e.to_string())?;
            let mut b = [0u8];
            let got = self.s.read(&mut b);
            self.s.set_read_timeout(Some(ANSWER)).map_err(|e| e.to_string())?;
            match got {
                Ok(0) => return self.kept(Err("the GDB server closed the connection".into())),
                Ok(_) if b[0] == b'$' => {
                    let t = self.rest();
                    let t = self.kept(t)?;
                    if let Some(t) = self.printed(t) {
                        return Ok(Some(t));
                    }
                }
                Ok(_) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(e) => return self.kept(Err(format!("the GDB server did not answer: {e}"))),
            }
            if Instant::now() >= until {
                return Ok(None);
            }
        }
    }

    /// Stops a core that runs, and says why it stopped.
    pub(crate) fn halt(&mut self) -> Result<String, String> {
        let r = self.s.write_all(&[3]).map_err(|e| e.to_string());
        self.kept(r)?;
        let r = self.stopped(Instant::now() + ANSWER)?.ok_or_else(|| "the GDB server did not stop the core".into());
        self.kept(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that says twice that the core stopped, and then gives four bytes. The second stop is not taken for them.
    #[test]
    fn a_stop_that_is_told_twice_is_no_answer_and_a_closed_connection_is_seen() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let mut s = l.accept().unwrap().0;
            let mut b = [0u8; 64];
            assert!(s.read(&mut b).unwrap() > 0);
            s.write_all(b"+$T05#b9$2a000000#b3").unwrap();
            while !b.contains(&b'+') {
                assert!(s.read(&mut b).unwrap() > 0);
            }
        });
        let mut s = Server::connect(&at).unwrap();
        assert_eq!(s.all(0x2000_0000, 4), Ok(vec![0x2a, 0, 0, 0]));
        server.join().unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while s.alive() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(s.lost, "a connection that the server closed is lost");
    }
}
