//! The functions of an ELF file by address, for samples and fault records.

use object::{Object, ObjectSymbol, SymbolKind};

use crate::field;

pub(crate) struct Names {
    /// (start, end, name), sorted by start.
    at: Vec<(u64, u64, String)>,
}

impl Names {
    pub(crate) fn read(path: &str) -> Result<Names, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
        let file = object::File::parse(&*bytes).map_err(|e| format!("{}: not an ELF file ({e})", field::name_of(path)))?;
        let arm = file.architecture() == object::Architecture::Arm;
        let all: Vec<(u64, u64, bool, String)> = file
            .symbols()
            .filter(|s| s.kind() == SymbolKind::Text && s.is_definition())
            .filter_map(|s| {
                let start = if arm { s.address() & !1 } else { s.address() };
                let name = s.name().ok().filter(|n| !n.is_empty() && !n.starts_with('$'))?;
                Some((start, s.size(), s.is_weak(), rustc_demangle::demangle(name).to_string()))
            })
            .collect();
        if all.is_empty() {
            return Err(format!("{} has no function symbols (stripped?)", field::name_of(path)));
        }
        Ok(Names::of(all))
    }

    /// From (start, size, weak, name) of each symbol. Of several names for one function the one that is not weak comes first,
    /// as on the crash page, and the others are said behind it: nobody can tell by which of them it was called.
    pub(crate) fn of(mut all: Vec<(u64, u64, bool, String)>) -> Names {
        // A name without a size stands behind the one that has it.
        all.sort_by(|a, b| (a.0, b.1, a.2, &a.3).cmp(&(b.0, a.1, b.2, &b.3)));
        all.dedup();
        let mut at: Vec<(u64, u64, String)> = vec![];
        for same in all.chunk_by(|a, b| a.0 == b.0) {
            let (start, size, _, name) = &same[0];
            let also: Vec<&str> = same[1..].iter().filter(|s| (s.1 == *size || s.1 == 0) && s.3 != *name).map(|s| s.3.as_str()).collect();
            let more = if also.len() > 3 { format!(" and {} more", also.len() - 3) } else { String::new() };
            let name = if also.is_empty() { name.clone() } else { format!("{name} (also {}{more})", also[..also.len().min(3)].join(", ")) };
            at.push((*start, start.saturating_add(*size), name));
        }
        Names { at }
    }

    /// The function that holds the address. A function without a size holds nothing: it is not guessed.
    pub(crate) fn find(&self, address: u64) -> Option<(&str, u64)> {
        let i = self.at.partition_point(|f| f.0 <= address).checked_sub(1)?;
        let f = &self.at[i];
        (address < f.1).then(|| (f.2.as_str(), address - f.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(all: &[(u64, u64, bool, &str)], at: u64) -> Option<String> {
        Names::of(all.iter().map(|s| (s.0, s.1, s.2, s.3.to_string())).collect()).find(at).map(|f| f.0.to_string())
    }

    #[test]
    fn of_two_names_the_one_that_is_not_weak_comes_first() {
        let stuck = [(0x100, 2, true, "ADC_IRQHandler"), (0x100, 2, false, "Default_Handler"), (0x100, 2, true, "CAN_IRQHandler"), (0x102, 4, false, "main")];
        assert_eq!(found(&stuck, 0x100).as_deref(), Some("Default_Handler (also ADC_IRQHandler, CAN_IRQHandler)"));
        assert_eq!(found(&stuck, 0x104).as_deref(), Some("main"));
        // The aliases that Kernel's own fault handler makes: none is weak, so all of them are said.
        let own = [(0x100, 40, false, "HardFault_Handler"), (0x100, 40, false, "BusFault_Handler")];
        assert_eq!(found(&own, 0x110).as_deref(), Some("BusFault_Handler (also HardFault_Handler)"));
    }

    #[test]
    fn a_name_without_a_size_does_not_hide_the_one_that_has_it() {
        let v = [(0x100, 0, false, "entry"), (0x100, 8, false, "start")];
        assert_eq!(found(&v, 0x104).as_deref(), Some("start (also entry)"));
        assert_eq!(found(&[(0x100, 0, false, "entry")], 0x100), None);
    }
}
