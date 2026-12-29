//! What this version of Kernel does not do yet, said plainly in Settings, About, and the feedback a person can send.
//! Nothing is sent by Kernel: feedback opens the person's own mail with the text in it, or copies it, and they decide.

/// The address feedback goes to: Quarter's public contact.
/// The person's own mail program sends it, after they read it. Empty would make Send feedback copy the text instead.
pub const FEEDBACK_TO: &str = "hello@quarterfi.com";

/// What a tester meets that is not finished, as of this version. Each line says what to expect.
pub const KNOWN: &[&str] = &[
    "Put back on Windows: when two file names differ only in upper and lower case, the list may name the same file as put back and as left alone. The fix is made and not packed into this build yet.",
    "A second agent opens in its own copy of the project, in a new window. Its work comes back by merging its branch, by hand.",
    "Sign in reaches only an account service on this computer. No Quarter account service is online yet.",
    "Stepping through code was tried on Linux with gdb, not yet on Windows or on a chip.",
    "Working on another computer over SSH is on the command line (kernel-cli remote), not in the window yet.",
    "Completion and errors while typing need the language's own server on this computer; Kernel says which one is missing.",
];

/// The feedback as the person will see it before sending: what they wrote, then the facts that help, with nothing
/// from their files. The last crash report is added only when the person chose to include it.
pub fn feedback_text(written: &str, version: &str, engine: &str, crash: Option<&str>) -> String {
    let mut t = String::new();
    t += written.trim();
    t += "\n\n---\n";
    t += &format!("Kernel {version}\nCheckpoint engine: {engine}\nSystem: {} {}\n", std::env::consts::OS, std::env::consts::ARCH);
    if let Some(c) = crash {
        // A crash report holds the program's own lines, not the person's files; still only its first 80 lines.
        t += "\nLast crash report:\n";
        t += &c.lines().take(80).collect::<Vec<_>>().join("\n");
        t += "\n";
    }
    t
}

/// The same feedback for a computer with no mail program: the address and the subject above it, to paste into any mail.
pub fn copy_text(report: &str) -> String {
    format!("To: {FEEDBACK_TO}\nSubject: Kernel feedback\n\n{report}")
}

/// A mailto: address with the subject and the text in it, encoded so any mail program reads it whole.
pub fn mailto(to: &str, subject: &str, body: &str) -> String {
    let enc = |s: &str| {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect::<String>()
    };
    format!("mailto:{to}?subject={}&body={}", enc(subject), enc(body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_holds_what_was_written_and_the_version_and_a_crash_only_when_chosen() {
        let t = feedback_text("The bar came twice.", "0.1.9", "58", None);
        assert!(t.starts_with("The bar came twice."));
        assert!(t.contains("Kernel 0.1.9") && t.contains("Checkpoint engine: 58"));
        assert!(!t.contains("crash"));
        let long: String = (0..200).map(|i| format!("line {i}\n")).collect();
        let c = feedback_text("x", "0.1.9", "58", Some(&long));
        assert!(c.contains("Last crash report") && c.contains("line 79") && !c.contains("line 80"));
    }

    #[test]
    fn a_mailto_carries_line_breaks_and_signs_whole() {
        let m = mailto("hello@example.com", "Kernel feedback", "a & b\nc=d?");
        assert_eq!(m, "mailto:hello@example.com?subject=Kernel%20feedback&body=a%20%26%20b%0Ac%3Dd%3F");
    }

    #[test]
    fn every_known_gap_is_a_plain_sentence() {
        assert!(!KNOWN.is_empty());
        for g in KNOWN {
            assert!(g.ends_with('.') && !g.contains('—'), "{g}");
        }
    }

}
