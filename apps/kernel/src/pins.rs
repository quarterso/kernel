//! Every pin in the code against the board (row 79): `kernel-cli pins --repo FOLDER`. It reads the KiCad board or
//! schematic and the `#define` and `const` lines of the code. Pins named GPIOn, IOn or GPn are numbers in the code. Pins
//! named as a port and a number (STM32) are `X_Pin` with `X_GPIO_Port`, as CubeMX writes them, or a name for `PA5`.

use std::path::Path;

use crate::field::{self, Line, Out, answer, verdict};

pub const USAGE: &str = "kernel-cli pins --repo FOLDER [--json]\n\nExit 0 every pin agrees, 3 one differs, 5 something is not checked, 2 bad input.";

pub fn cli(args: &[String]) -> (String, String, i32) {
    field::wrap(run(args))
}

/// The pins of the code held against the board: how many agree, those that differ, and what was not checked.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Checked {
    pub agree: usize,
    /// Where in the code, and what differs.
    pub differ: Vec<(String, String)>,
    /// What was not checked, and why.
    pub open: Vec<(String, String)>,
}

impl Checked {
    /// One line for the top of a page. It says that all agree only when nothing differs and nothing was left unchecked.
    pub fn headline(&self) -> String {
        match (self.differ.len(), self.open.len(), self.agree) {
            (0, 0, 0) => "Not checked: no pin was compared".to_string(),
            (0, 0, n) => format!("All {n} pins that were compared agree with the board"),
            (0, o, n) => format!("Not all checked: {n} agree, {o} not checked"),
            (d, o, n) => format!("{d} {} from the board, {n} agree, {o} not checked", if d == 1 { "differs" } else { "differ" }),
        }
    }
}

/// Reads the KiCad board or schematic and the code of one folder.
pub fn check(repo: &Path) -> Result<Checked, String> {
    if !repo.is_dir() {
        return Err(format!("{} is not a folder", repo.display()));
    }
    let all = crate::files::Files::of(repo, None)?;
    let known = crate::known::Known::read(&all);
    let (mut wrong, mut right, left, mut unsure) = known.pins(&all);
    let ported = known.port_pins(&all);
    wrong.extend(ported.wrong);
    right += ported.right;
    unsure.extend(ported.unsure);
    let mut open = vec![];
    for u in unsure {
        open.push(("Pin".to_string(), u));
    }
    for n in known.unnamed_pins(&all).into_iter().chain(ported.unnamed) {
        open.push((format!("Net {n}"), "on a pin of a chip, and no name in the code stands for it".to_string()));
    }
    for f in left.iter().chain(&known.unread) {
        open.push((f.clone(), "could not be read".to_string()));
    }
    if all.is_capped() {
        open.push(("Pins".to_string(), format!("the folder has more files than the {} that are looked at, so pins can be in the others", crate::files::MOST)));
    }
    if wrong.is_empty() && right == 0 {
        open.push(("Pins".to_string(), "no pin name in the code matched a numbered pin of the board".to_string()));
    }
    Ok(Checked { agree: right, differ: wrong.into_iter().map(|w| (w.at(), w.text)).collect(), open })
}

/// What a person has to know before they believe an answer.
pub const LIMITS: &str = "a pin written as a bare number in a call is not seen; every #ifdef branch is read";

fn run(args: &[String]) -> Result<(String, i32), String> {
    let o = field::opts(args, &["repo"], &["json"], USAGE)?;
    o.files(0, USAGE)?;
    let c = check(Path::new(o.need("repo", USAGE)?))?;
    let mut lines = vec![];
    for (at, text) in &c.differ {
        lines.push(Line::new(verdict(at, None, text.clone(), None, None, "", answer(false)), ""));
    }
    for (what, why) in &c.open {
        lines.push(Line::open(what, why.clone()));
    }
    if lines.is_empty() {
        lines.push(Line::new(verdict("Pins", None, format!("{} agree with the board", c.agree), None, None, "", answer(true)), ""));
    }
    let out = Out { title: "Pins in the code against the board".into(), head: vec![], facts: vec![("agree".into(), c.agree.to_string()), ("differ".into(), c.differ.len().to_string())], lines, notes: vec![LIMITS.into()], differs: false };
    Ok(field::finish(&out, o.flag("json")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_headline_never_says_that_all_agree_when_something_was_not_checked() {
        let c = Checked { agree: 2, differ: vec![], open: vec![("Net LED".into(), "no name".into())] };
        assert!(c.headline().starts_with("Not all checked"), "{}", c.headline());
        assert!(Checked::default().headline().starts_with("Not checked"));
        assert_eq!(Checked { agree: 3, ..Checked::default() }.headline(), "All 3 pins that were compared agree with the board");
    }

    /// The board and header of the built-in example: one pin is wrong on purpose.
    #[test]
    fn the_example_board_has_one_wrong_pin() {
        let d = std::env::temp_dir().join(format!("kernel-pins-example-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let root = crate::crash::sample::create(&d).unwrap();
        let c = check(&root).unwrap();
        assert_eq!((c.agree, c.differ.len(), c.open.len()), (2, 1, 0), "{c:#?}");
        assert!(c.differ[0].1.contains("SENSOR_CS is PB7 here, and PB6 of U1 on the board"), "{c:#?}");
        std::fs::remove_dir_all(d).unwrap();
    }
}
