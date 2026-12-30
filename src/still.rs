//! A still of the tab: what's drawn while scrolled back or selecting, so new output doesn't move
//! what's being read. Rows count up from the bottom of the screen, 0 being the last one, so they
//! keep their places as older lines are fetched above.

use crate::rows::{self, Row};
use ctx_protocol::HistoryLines;
use std::ops::Range;

/// Lines of scrollback asked for at a time.
const CHUNK: u64 = 500;

pub struct Still {
    screen: Vec<Row>,
    /// Scrollback above the screen, newest first.
    above: Vec<Row>,
    /// Oldest line the server has, and the oldest one fetched.
    first: u64,
    fetched: u64,
    asked: Option<u64>,
    /// How far up, and how far up it should be once the lines are here.
    pub offset: usize,
    wanted: usize,
    /// Where a selection started and where it is, as (row, column).
    pub selection: Option<[(usize, usize); 2]>,
}

impl Still {
    pub fn new(screen: Vec<Row>, first: u64, end: u64) -> Still {
        Still { screen, above: Vec::new(), first, fetched: end, asked: None, offset: 0, wanted: 0, selection: None }
    }

    /// The row number shown on screen line `y`.
    pub fn at(&self, y: usize) -> usize {
        self.offset + (self.screen.len().saturating_sub(1)).saturating_sub(y)
    }

    fn row(&self, n: usize) -> Option<&Row> {
        match self.screen.len() {
            h if n < h => self.screen.get(h - 1 - n),
            h => self.above.get(n - h),
        }
    }

    pub fn line(&self, y: usize) -> Option<&Row> {
        self.row(self.at(y))
    }

    pub fn scroll(&mut self, up: isize) {
        self.wanted = self.wanted.saturating_add_signed(up);
        self.settle();
    }

    fn settle(&mut self) {
        if self.fetched <= self.first {
            self.wanted = self.wanted.min(self.above.len());
        }
        self.offset = self.wanted.min(self.above.len());
    }

    /// Lines to ask for: `(from, count)`. A screenful more than needed, so scrolling doesn't wait.
    pub fn need(&self) -> Option<(u64, u32)> {
        let short = self.above.len() < self.wanted + self.screen.len();
        (short && self.asked.is_none() && self.fetched > self.first).then(|| {
            let from = self.fetched.saturating_sub(CHUNK).max(self.first);
            (from, (self.fetched - from) as u32)
        })
    }

    pub fn asked(&mut self, request: u64) {
        self.asked = Some(request);
    }

    pub fn waiting(&self) -> bool {
        self.asked.is_some()
    }

    pub fn arrived(&mut self, request: u64, h: HistoryLines, width: usize) -> bool {
        if self.asked != Some(request) {
            return false;
        }
        self.asked = None;
        for l in h.lines.iter().rev() {
            self.above.extend(rows::wrap(&l.runs, width).into_iter().rev());
        }
        // Lines dropped meanwhile, or none sent: there's nothing older.
        self.first = self.first.max(h.first);
        self.fetched = if h.lines.is_empty() { self.first } else { h.from };
        self.settle();
        true
    }

    /// The selection from its top left to its bottom right.
    fn ordered(&self) -> Option<[(usize, usize); 2]> {
        let [a, b] = self.selection?;
        Some(if (a.0, std::cmp::Reverse(a.1)) >= (b.0, std::cmp::Reverse(b.1)) { [a, b] } else { [b, a] })
    }

    fn columns(&self, n: usize) -> Range<usize> {
        let Some([a, b]) = self.ordered().filter(|[a, b]| (b.0..=a.0).contains(&n)) else { return 0..0 };
        let start = if n == a.0 { a.1 } else { 0 };
        let end = if n == b.0 { b.1 + 1 } else { usize::MAX };
        start..end
    }

    pub fn selected(&self, y: usize) -> Range<usize> {
        self.columns(self.at(y))
    }

    pub fn copy(&self) -> String {
        let Some([a, b]) = self.ordered() else { return String::new() };
        let mut out = String::new();
        for n in (b.0..=a.0).rev() {
            let Some(row) = self.row(n) else { continue };
            let text = rows::text(row, self.columns(n));
            if row.wraps && n != b.0 {
                out.push_str(&text);
            } else {
                out.push_str(text.trim_end());
                if n != b.0 {
                    out.push('\n');
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rows::tests::row;
    use ctx_protocol::{HistoryLine, StyledRun};

    fn lines(first: u64, from: u64, texts: &[&str]) -> HistoryLines {
        let line = |t: &&str| HistoryLine {
            runs: vec![StyledRun { text: t.to_string(), ..Default::default() }],
            event: false,
        };
        HistoryLines { tab: 1, first, end: 99, from, lines: texts.iter().map(line).collect() }
    }

    #[test]
    fn scrolling_fetches_what_it_needs_and_stops_at_the_top() {
        let mut s = Still::new(vec![row("x"), row("y")], 0, 3);
        s.scroll(4);
        assert_eq!(s.offset, 0);
        assert_eq!(s.need(), Some((0, 3)));
        s.asked(9);
        assert_eq!(s.need(), None);
        assert!(!s.arrived(8, lines(0, 0, &["old"]), 10));
        assert!(s.arrived(9, lines(0, 0, &["one", "two", "threefour"]), 5));
        assert_eq!(s.offset, 4);
        assert_eq!(rows::text(s.line(0).unwrap(), 0..9), "one");
        s.scroll(50);
        assert_eq!((s.offset, s.need()), (4, None));
        s.scroll(-1);
        assert_eq!(s.offset, 3);
    }

    #[test]
    fn copying_joins_wrapped_rows_and_trims_the_rest() {
        let mut s = Still::new(vec![row("first   "), row("second"), row("third")], 0, 0);
        s.screen[1].wraps = true;
        s.selection = Some([(2, 1), (0, 2)]);
        assert_eq!(s.copy(), "irst\nsecondthi");
        s.selection = Some([(0, 2), (2, 1)]);
        assert_eq!(s.copy(), "irst\nsecondthi");
        s.selection = Some([(1, 3), (1, 1)]);
        assert_eq!(s.copy(), "eco");
    }
}
