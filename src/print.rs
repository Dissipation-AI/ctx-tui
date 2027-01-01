//! The tab, printed into the terminal as a shell's output is: lines that leave the tab's screen go
//! up into the terminal's own scrollback. So scrolling, selecting and copying are the terminal's.

use crate::rows::{self, Row};
use crate::view::HistoryLines;

/// How much scrollback is printed when a tab is brought up.
const LINES: u64 = 5000;
/// Lines asked for at a time.
const CHUNK: u64 = 1000;

#[derive(Default)]
pub struct Printed {
    /// What's on the terminal's screen, a row each.
    shown: Vec<Row>,
    /// Nothing is right yet: print from the start.
    fresh: bool,
    /// Clear the terminal first: something else has been printed.
    clear: bool,
    /// The next line of scrollback to print, and how many rows of the one before have been. (A
    /// line goes up a row at a time, so the last one may still grow.)
    next: u64,
    tail: usize,
    asked: Option<u64>,
    /// Nothing has changed since the scrollback was asked for.
    settled: bool,
}

/// `rows` as the last `height` of them, or with blank ones after.
pub fn fit(rows: &[Row], height: usize) -> Vec<Row> {
    let mut out = rows[rows.len().saturating_sub(height)..].to_vec();
    out.resize(height, Row::default());
    out
}

impl Printed {
    /// Another tab, or another size.
    pub fn again(&mut self) {
        *self = Printed { fresh: true, clear: self.clear || !self.shown.is_empty(), ..Printed::default() };
    }

    /// The tab's screen has changed.
    pub fn changed(&mut self) {
        self.settled = false;
    }

    /// Lines of scrollback to ask for before the screen can be drawn: `(from, count)`.
    pub fn need(&mut self, screen: &[Row], (first, end): (u64, u64)) -> Option<(u64, u32)> {
        if self.asked.is_some() || self.settled {
            return None;
        }
        if !self.fresh && end < self.next {
            // A taller screen took lines back.
            self.again();
        }
        if self.fresh && self.next == 0 {
            self.next = end.saturating_sub(LINES).max(first);
        }
        self.next = self.next.max(first);
        let moved = self.next < end || self.shown.first() != screen.first();
        if end == first || !(self.fresh || moved) {
            self.settled = true;
            return None;
        }
        let from = if self.tail > 0 { self.next.saturating_sub(1).max(first) } else { self.next };
        Some((from, end.saturating_sub(from).clamp(1, CHUNK) as u32))
    }

    pub fn asked(&mut self, request: u64) {
        self.asked = Some(request);
        self.settled = true;
    }

    pub fn is_reply(&self, request: u64) -> bool {
        self.asked == Some(request)
    }

    /// Whether an answer is still to come, without which drawing would lose lines.
    pub fn waiting(&self) -> bool {
        self.asked.is_some()
    }

    /// Print the lines that came (none, if the server had none) and the screen under them.
    pub fn arrived(&mut self, out: &mut String, h: Option<HistoryLines>, screen: Vec<Row>, width: usize, end: u64) {
        self.asked = None;
        let mut up: Vec<Row> = Vec::new();
        let (from, lines) = h.map_or((0, Vec::new()), |h| (h.from, h.lines));
        for (i, l) in (from..).zip(&lines) {
            let rows = rows::wrap(&l.runs, width);
            let had = if i + 1 == self.next { self.tail } else { 0 };
            (self.next, self.tail) = (i + 1, rows.len());
            up.extend(rows.into_iter().skip(had));
        }
        // A line that goes on in the screen's first row.
        if let (Some(last), Some(on)) = (up.last_mut(), screen.first()) {
            last.wraps = rows::width(last) == width && rows::width(on) > 0;
        }
        if !lines.is_empty() && self.next < end {
            self.settled = false; // There's more.
        }
        self.print(out, &up, screen, width);
    }

    /// `up` goes into the scrollback, and the screen becomes `screen`.
    pub fn print(&mut self, out: &mut String, up: &[Row], screen: Vec<Row>, width: usize) {
        let height = screen.len();
        out.push_str("\x1b[0m");
        let scrolls = !self.fresh
            && self.shown.len() == height
            && up.len() <= height
            && up.iter().zip(&self.shown).all(|(a, b)| rows::same(a, b));
        if scrolls {
            // They're on the screen as they are: the terminal moves them up itself, and what's
            // selected in it stays selected.
            if !up.is_empty() {
                out.push_str(&format!("\x1b[{height};1H{}", "\n".repeat(up.len())));
                self.shown.drain(..up.len());
                self.shown.resize(height, Row::default());
            }
            draw(out, &self.shown, &screen, width);
        } else {
            match (self.fresh, self.clear) {
                (true, true) => out.push_str("\x1b[H\x1b[2J\x1b[3J"),
                (true, false) => out.push('\r'),
                // Not by clearing the screen: some terminals keep a copy of it in the scrollback.
                _ => {
                    (1..=height).for_each(|y| out.push_str(&format!("\x1b[{y};1H\x1b[2K")));
                    out.push_str("\x1b[H");
                }
            }
            let mut all = up.iter().chain(&screen).peekable();
            while let Some(row) = all.next() {
                rows::print(out, width, row);
                match all.peek() {
                    Some(next) if !goes_on(row, next, width) => out.push_str("\r\n"),
                    _ => {}
                }
            }
        }
        (self.shown, self.fresh, self.clear) = (screen, false, false);
    }

    /// The last line with something on it, for the cursor to be under when leaving.
    pub fn bottom(&self) -> usize {
        self.shown.iter().rposition(|r| rows::width(r) > 0).map_or(0, |y| y + 1)
    }
}

/// Whether the terminal itself goes on to `next` after `row`, and so knows that they're one line.
fn goes_on(row: &Row, next: &Row, width: usize) -> bool {
    row.wraps && rows::width(row) == width && rows::width(next) > 0
}

/// Draw the rows that differ from what's there.
pub fn draw(out: &mut String, there: &[Row], screen: &[Row], width: usize) {
    let mut drawn: Vec<bool> = screen.iter().enumerate().map(|(y, row)| there.get(y) != Some(row)).collect();
    // A row that goes on in one that's drawn is drawn again with it, so the terminal joins them.
    for y in (1..screen.len()).rev() {
        drawn[y - 1] |= drawn[y] && goes_on(&screen[y - 1], &screen[y], width);
    }
    // Cleared first: in some terminals a row that went on in the next still does when it's only
    // drawn over.
    for y in (0..screen.len()).filter(|y| drawn[*y]) {
        out.push_str(&format!("\x1b[{};1H\x1b[2K", y + 1));
    }
    for (y, row) in screen.iter().enumerate().filter(|(y, _)| drawn[*y]) {
        if y == 0 || !goes_on(&screen[y - 1], row, width) {
            out.push_str(&format!("\x1b[{};1H", y + 1));
        }
        rows::print(out, width, row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rows::tests::row;
    use crate::view::HistoryLine;

    fn lines(from: u64, l: &[&str]) -> Option<HistoryLines> {
        let lines = l.iter().map(|t| HistoryLine { runs: row(t).runs }).collect();
        Some(HistoryLines { first: 0, from, lines })
    }
    fn screen(l: &[&str]) -> Vec<Row> {
        l.iter().map(|t| row(t)).collect()
    }

    #[test]
    fn a_line_that_goes_up_a_row_at_a_time_is_printed_once() {
        let mut p = Printed::default();
        p.again();
        let mut out = String::new();
        assert_eq!(p.need(&screen(&["a", "b"]), (0, 0)), None);
        p.print(&mut out, &[], screen(&["a", "bbbb"]), 4);
        assert!(!out.contains("\x1b[3J"), "what was there before stays");
        // The first row of a longer line has gone up.
        p.changed();
        let now = screen(&["bbbb", "cc"]);
        assert_eq!(p.need(&now, (0, 1)), Some((0, 1)));
        p.asked(1);
        out.clear();
        p.arrived(&mut out, lines(0, &["a"]), now, 4, 1);
        assert!(out.contains("\x1b[2;1H\n") && !out.contains('a'), "{out:?}");
        p.changed();
        let now = screen(&["cc", "d"]);
        assert_eq!(p.need(&now, (0, 2)), Some((0, 2)));
        p.asked(2);
        p.arrived(&mut out, lines(0, &["a", "bbbb"]), now, 4, 2);
        p.changed();
        // It has grown by a row, with no new line.
        let now = screen(&["d", ""]);
        assert_eq!(p.need(&now, (0, 2)), Some((1, 1)));
        p.asked(3);
        out.clear();
        p.arrived(&mut out, lines(1, &["bbbbcc"]), now.clone(), 4, 2);
        assert!(out.contains("\x1b[2;1H\n") && !out.contains('b'), "{out:?}");
        p.changed();
        assert_eq!(p.need(&now, (0, 2)), None);
        // Another tab clears.
        p.again();
        assert_eq!(p.need(&now, (0, 9000)), Some((4000, 1000)));
        out.clear();
        p.asked(4);
        p.arrived(&mut out, lines(4000, &["x"]), now, 4, 9000);
        assert!(out.contains("\x1b[3J") && out.contains('x'));
    }
}
