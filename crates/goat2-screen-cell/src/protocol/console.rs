//! A cell's console: whole lines, the first and the last of them when they do not all fit.
use std::collections::VecDeque;

/// Lines kept beside the shown ones, for the host to save. Counted as JSON, so a result frame
/// always has room for them.
const ALL_BYTES: usize = 384 * 1024;

#[derive(Default)]
pub(super) struct Console {
    max_bytes: usize,
    max_lines: usize,
    head: Vec<String>,
    head_bytes: usize,
    tail: VecDeque<String>,
    tail_bytes: usize,
    left_out: usize,
    left_out_bytes: usize,
    all: Option<Vec<String>>,
    all_bytes: usize,
}

impl Console {
    pub(super) fn new(max_bytes: usize, max_lines: usize, keep_all: bool) -> Self {
        Self {
            max_bytes,
            max_lines,
            all: keep_all.then(Vec::new),
            ..Self::default()
        }
    }

    pub(super) fn push(&mut self, line: String) {
        if let Some(all) = &mut self.all {
            let bytes = serde_json::to_string(&line).map_or(usize::MAX, |s| s.len() + 1);
            if bytes <= ALL_BYTES - self.all_bytes {
                self.all_bytes += bytes;
                all.push(line.clone());
            } else {
                // Later lines may be shorter, but the saved text has no holes.
                self.all_bytes = ALL_BYTES;
            }
        }
        let head_open = self.tail.is_empty() && self.left_out == 0;
        if head_open
            && self.head.len() < self.max_lines.div_ceil(2)
            && self.head_bytes + line.len() <= self.max_bytes.div_ceil(2)
        {
            self.head_bytes += line.len();
            self.head.push(line);
            return;
        }
        self.tail_bytes += line.len();
        self.tail.push_back(line);
        while self.tail_bytes > self.max_bytes - self.head_bytes
            || self.tail.len() > self.max_lines - self.head.len()
        {
            let Some(old) = self.tail.pop_front() else {
                break;
            };
            self.tail_bytes -= old.len();
            self.left_out += 1;
            self.left_out_bytes += old.len();
        }
    }

    pub(super) fn truncated(&self) -> bool {
        self.left_out > 0
    }

    /// The lines to show, with one that says what is missing.
    pub(super) fn lines(&self) -> Vec<String> {
        let gap = self.truncated().then(|| {
            format!(
                "[... {} lines, {} bytes left out ...]",
                self.left_out, self.left_out_bytes
            )
        });
        let tail = self.tail.iter().cloned();
        self.head.iter().cloned().chain(gap).chain(tail).collect()
    }

    /// Every line, when some are not shown, and whether later ones did not fit here either.
    pub(super) fn all(&self) -> Option<(&[String], bool)> {
        let all = self.all.as_deref().filter(|_| self.truncated())?;
        Some((all, self.all_bytes == ALL_BYTES))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_that_fits_is_shown_in_order() {
        let mut console = Console::new(100, 10, true);
        let lines: Vec<String> = (0..10).map(|n| format!("line {n:05}")).collect();
        lines.iter().for_each(|l| console.push(l.clone()));
        assert_eq!(console.lines(), lines);
        assert!(!console.truncated() && console.all().is_none());
    }

    #[test]
    fn a_long_console_keeps_its_first_and_last_lines_whole() {
        let mut console = Console::new(200, 64, true);
        (0..100).for_each(|n| console.push(format!("line {n:05}")));
        let shown = console.lines();
        assert_eq!(shown[0], "line 00000");
        assert_eq!(shown[shown.len() - 1], "line 00099");
        assert_eq!(shown.len(), 21);
        assert_eq!(shown[10], "[... 80 lines, 800 bytes left out ...]");
        assert_eq!(
            console.all().map(|(all, cut)| (all.len(), cut)),
            Some((100, false))
        );
        (0..500).for_each(|_| console.push("y".repeat(1024)));
        assert!(
            console
                .all()
                .is_some_and(|(all, cut)| cut && all.len() < 600)
        );
        // One line longer than the room is left out, never cut.
        let mut console = Console::new(50, 4, false);
        console.push("a".into());
        console.push("x".repeat(60));
        console.push("b".into());
        assert_eq!(
            console.lines(),
            ["a", "[... 1 lines, 60 bytes left out ...]", "b"]
        );
    }
}
