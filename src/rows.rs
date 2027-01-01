//! Rows of styled text: written to the terminal, wrapped, and compared. Which columns a character
//! takes is what the server says, never what this terminal might think.

use crate::view::{Run, Style};
use std::fmt::Write;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub runs: Vec<Run>,
    /// It goes on in the next row (they're one line).
    pub wraps: bool,
}

/// A run's cells: text and width in columns.
fn cells(run: &Run) -> impl Iterator<Item = (&str, usize)> {
    let wide = if run.style.wide { 2 } else { 1 };
    let listed = run.cells.iter().enumerate().map(|(i, [start, width])| {
        let end = run.cells.get(i + 1).map_or(run.text.len(), |c| c[0] as usize);
        (run.text.get(*start as usize..end).unwrap_or("?"), (*width).clamp(1, 2) as usize)
    });
    let plain = run.text.char_indices().map(move |(i, c)| (&run.text[i..i + c.len_utf8()], wide));
    let (a, b) = if run.cells.is_empty() { (None, Some(plain)) } else { (Some(listed), None) };
    a.into_iter().flatten().chain(b.into_iter().flatten())
}

fn sgr(out: &mut String, s: &Style) {
    out.push_str("\x1b[0");
    for (on, code) in [
        (s.bold, 1),
        (s.faint, 2),
        (s.italic, 3),
        (s.underline, 4),
        (s.blink, 5),
        (s.inverse, 7),
        (s.invisible, 8),
        (s.strikethrough, 9),
    ] {
        if on {
            let _ = write!(out, ";{code}");
        }
    }
    for (base, c) in [(38, s.foreground), (48, s.background)] {
        if let Some([r, g, b]) = c {
            let _ = write!(out, ";{base};2;{r};{g};{b}");
        }
    }
    out.push('m');
}

/// Characters every terminal draws one column wide: nothing to correct after them.
fn certain(s: &str) -> bool {
    let mut c = s.chars();
    matches!((c.next(), c.next()), (Some(a), None) if a < '\u{300}' || ('\u{2010}'..'\u{2600}').contains(&a))
}

/// Print a row where the cursor is, at a line's start, and clear the rest of that line.
pub fn print(out: &mut String, width: usize, row: &Row) {
    let mut col = 0;
    let mut sure = true;
    'row: for run in &row.runs {
        sgr(out, &run.style);
        for (text, w) in cells(run) {
            if col + w > width {
                break 'row;
            }
            if !sure {
                let _ = write!(out, "\x1b[{}G", col + 1);
            }
            out.extend(text.chars().map(|c| if c.is_control() { ' ' } else { c }));
            sure = w == 1 && certain(text);
            col += w;
        }
    }
    out.push_str("\x1b[0m");
    if col < width {
        // The cursor is where the text ends only if this terminal agrees about its width.
        if !sure {
            let _ = write!(out, "\x1b[{}G", col + 1);
        }
        out.push_str("\x1b[K");
    }
}

/// The columns it takes.
pub fn width(row: &Row) -> usize {
    row.runs.iter().flat_map(cells).map(|c| c.1).sum()
}

/// Whether they look the same, however they're cut into runs and whether blank ends are there.
pub fn same(a: &Row, b: &Row) -> bool {
    let all = |r: &Row| {
        let mut c: Vec<(String, usize, Style)> =
            r.runs.iter().flat_map(|run| cells(run).map(|(t, w)| (t.to_string(), w, run.style))).collect();
        while c.last().is_some_and(|(t, _, s)| t.trim().is_empty() && *s == Style::default()) {
            c.pop();
        }
        c
    };
    all(a) == all(b)
}

/// A line of scrollback, wrapped to `width`.
pub fn wrap(runs: &[Run], width: usize) -> Vec<Row> {
    let width = width.max(2);
    let mut rows = vec![Row::default()];
    let mut col = 0;
    for run in runs {
        let fresh = || Run { text: String::new(), style: run.style, cells: Vec::new() };
        let mut part = fresh();
        for (text, w) in cells(run) {
            if col + w > width {
                let last = rows.last_mut().unwrap();
                last.runs.push(std::mem::replace(&mut part, fresh()));
                last.wraps = true;
                rows.push(Row::default());
                col = 0;
            }
            if !run.cells.is_empty() {
                part.cells.push([part.text.len() as u16, w as u16]);
            }
            part.text.push_str(text);
            col += w;
        }
        rows.last_mut().unwrap().runs.push(part);
    }
    rows
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn row(text: &str) -> Row {
        Row { runs: vec![Run { text: text.into(), ..Default::default() }], wraps: false }
    }

    fn row_of(text: &str, cells: Vec<[u16; 2]>) -> Row {
        Row { runs: vec![Run { text: text.into(), cells, ..Default::default() }], wraps: false }
    }

    #[test]
    fn a_row_is_cut_to_the_width_and_cleaned() {
        let mut out = String::new();
        print(&mut out, 4, &row("ab\x1bcdef"));
        assert_eq!(out, "\x1b[0mab c\x1b[0m");
        out.clear();
        print(&mut out, 4, &row("abc"));
        assert_eq!(out, "\x1b[0mabc\x1b[0m\x1b[K");
    }

    #[test]
    fn wide_text_wraps_whole_and_is_placed_by_column() {
        let run = Run { text: "a漢字b".into(), cells: vec![[0, 1], [1, 2], [4, 2], [7, 1]], ..Default::default() };
        let rows = wrap(std::slice::from_ref(&run), 4);
        assert_eq!(rows.len(), 2);
        assert!(same(&rows[0], &row_of("a漢", vec![[0, 1], [1, 2]])));
        assert!(same(&rows[1], &row_of("字b  ", vec![[0, 2], [3, 1], [4, 1], [5, 1]])));
        assert!(!same(&rows[0], &rows[1]));
        assert!(rows[0].wraps && !rows[1].wraps);
        let mut out = String::new();
        print(&mut out, 9, &rows[1]);
        assert_eq!(out, "\x1b[0m字\x1b[3Gb\x1b[0m\x1b[K");
        assert_eq!(wrap(&[], 4).len(), 1);
    }

    #[test]
    fn bad_cells_from_a_server_do_no_harm() {
        let run = Run { text: "漢".into(), cells: vec![[1, 9], [900, 0]], ..Default::default() };
        let mut out = String::new();
        print(&mut out, 9, &Row { runs: vec![run], wraps: false });
        assert!(out.contains('?'));
    }
}
