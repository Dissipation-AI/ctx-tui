//! Rows of styled text: written to the terminal, wrapped, and copied. Which columns a character
//! takes is what the server says, never what this terminal might think.

use ctx_protocol::{CellStyle, StyledRun};
use std::fmt::Write;
use std::ops::Range;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub runs: Vec<StyledRun>,
    /// It goes on in the next row (copying joins them).
    pub wraps: bool,
}

/// A run's cells: text and width in columns.
fn cells(run: &StyledRun) -> impl Iterator<Item = (&str, usize)> {
    let wide = if run.style.flags & 256 != 0 { 2 } else { 1 };
    let listed = run.cells.iter().enumerate().map(|(i, [start, width])| {
        let end = run.cells.get(i + 1).map_or(run.text.len(), |c| c[0] as usize);
        (run.text.get(*start as usize..end).unwrap_or("?"), (*width).clamp(1, 2) as usize)
    });
    let plain = run.text.char_indices().map(move |(i, c)| (&run.text[i..i + c.len_utf8()], wide));
    let (a, b) = if run.cells.is_empty() { (None, Some(plain)) } else { (Some(listed), None) };
    a.into_iter().flatten().chain(b.into_iter().flatten())
}

fn sgr(out: &mut String, s: &CellStyle, selected: bool) {
    out.push_str("\x1b[0");
    let inverse = (s.flags & 16 != 0) != selected;
    for (on, code) in [
        (s.flags & 1 != 0, 1),
        (s.flags & 4 != 0, 2),
        (s.flags & 2 != 0, 3),
        (s.flags & 8 != 0, 4),
        (s.flags & 128 != 0, 5),
        (inverse, 7),
        (s.flags & 64 != 0, 8),
        (s.flags & 32 != 0, 9),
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

/// Draw a row on screen line `y`, `width` columns wide, with the columns `selected` inverted.
pub fn draw(out: &mut String, y: usize, width: usize, row: &Row, selected: Range<usize>) {
    let _ = write!(out, "\x1b[{};1H", y + 1);
    let mut col = 0;
    let mut sure = true;
    'row: for run in &row.runs {
        let mut inverted = None;
        for (text, w) in cells(run) {
            if col + w > width {
                break 'row;
            }
            let now = selected.contains(&col);
            if inverted != Some(now) {
                sgr(out, &run.style, now);
                inverted = Some(now);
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
        let _ = write!(out, "\x1b[{}G\x1b[K", col + 1);
    }
}

/// A line of scrollback, wrapped to `width`.
pub fn wrap(runs: &[StyledRun], width: usize) -> Vec<Row> {
    let width = width.max(2);
    let mut rows = vec![Row::default()];
    let mut col = 0;
    for run in runs {
        let fresh = || StyledRun { text: String::new(), style: run.style, cells: Vec::new() };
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

/// The text in these columns.
pub fn text(row: &Row, columns: Range<usize>) -> String {
    let mut out = String::new();
    let mut col = 0;
    for (text, w) in row.runs.iter().flat_map(cells) {
        if columns.contains(&col) {
            out.push_str(text);
        }
        col += w;
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn row(text: &str) -> Row {
        Row { runs: vec![StyledRun { text: text.into(), ..Default::default() }], wraps: false }
    }

    #[test]
    fn a_row_is_cut_to_the_width_and_cleaned() {
        let mut out = String::new();
        draw(&mut out, 2, 4, &row("ab\x1bcdef"), 0..0);
        assert_eq!(out, "\x1b[3;1H\x1b[0mab c\x1b[0m");
        out.clear();
        draw(&mut out, 0, 4, &row("abc"), 1..2);
        assert_eq!(out, "\x1b[1;1H\x1b[0ma\x1b[0;7mb\x1b[0mc\x1b[0m\x1b[4G\x1b[K");
    }

    #[test]
    fn wide_text_wraps_whole_and_is_placed_by_column() {
        let run =
            StyledRun { text: "a漢字b".into(), cells: vec![[0, 1], [1, 2], [4, 2], [7, 1]], ..Default::default() };
        let rows = wrap(std::slice::from_ref(&run), 4);
        assert_eq!(rows.len(), 2);
        assert_eq!((text(&rows[0], 0..9), text(&rows[1], 0..9)), ("a漢".into(), "字b".into()));
        assert!(rows[0].wraps && !rows[1].wraps);
        let mut out = String::new();
        draw(&mut out, 0, 9, &rows[1], 0..0);
        assert_eq!(out, "\x1b[1;1H\x1b[0m字\x1b[3Gb\x1b[0m\x1b[4G\x1b[K");
        assert_eq!(wrap(&[], 4).len(), 1);
    }

    #[test]
    fn bad_cells_from_a_server_do_no_harm() {
        let run = StyledRun { text: "漢".into(), cells: vec![[1, 9], [900, 0]], ..Default::default() };
        let mut out = String::new();
        draw(&mut out, 0, 9, &Row { runs: vec![run], wraps: false }, 0..0);
        assert!(out.contains('?'));
    }
}
