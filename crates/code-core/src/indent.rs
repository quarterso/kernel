/// How one level of indent is typed in this file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indent {
    pub tabs: bool,
    /// Columns per level. With tabs on it is how wide a tab is drawn.
    pub width: usize,
}

impl Default for Indent {
    fn default() -> Self {
        Indent { tabs: false, width: 4 }
    }
}

impl Indent {
    /// Reads the style from the text, or gives `None` when no line is indented.
    ///
    /// Tabs win when more lines start with a tab than with spaces. With spaces the width is the step between one
    /// line and the next that occurs most often, so a file nested three levels deep does not read as width 12.
    pub fn detect(text: &str) -> Option<Indent> {
        let (mut tabs, mut spaces, mut steps) = (0usize, 0usize, [0usize; 9]);
        let mut before = 0;
        // The first lines decide. A whole 10 MB file says nothing more.
        for line in text.lines().take(10_000) {
            let rest = line.trim_start_matches(' ');
            if rest.trim().is_empty() {
                continue;
            }
            let lead = line.len() - rest.len();
            if rest.starts_with('\t') {
                tabs += 1;
                continue;
            }
            spaces += (lead > 1) as usize;
            let step = lead.abs_diff(before);
            if (2..=8).contains(&step) {
                steps[step] += 1;
            }
            before = lead;
        }
        if tabs > spaces {
            return Some(Indent { tabs: true, width: 4 });
        }
        let best = (2..=8).rev().max_by_key(|&w| steps[w])?;
        (steps[best] > 0).then_some(Indent { tabs: false, width: best })
    }

    /// The text of one level.
    pub fn unit(&self) -> String {
        if self.tabs { "\t".into() } else { " ".repeat(self.width()) }
    }

    /// A width of 0 would divide by zero, and the field is public.
    pub(crate) fn width(&self) -> usize {
        self.width.clamp(1, 64)
    }
}
