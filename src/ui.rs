//! What ctx-tui draws itself: the bar under a tab, and the list of tabs.

use crate::ctx::{Tab, TabId};
use ctx_protocol::Look;
use std::fmt::Write;
use std::ops::Range;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Previous,
    Next,
    Tabs,
    New,
    Back,
    Open(TabId),
    Close,
    Leave,
}

/// Something to click: a screen line, its columns, and what it does.
pub type Button = (usize, Range<usize>, Action);

/// Colours, as SGR parameters. Mixed from the terminal's own when it says what they are.
pub struct Theme {
    bar: String,
    hint: String,
    selected: String,
    selected_hint: String,
    faint: String,
}

impl Theme {
    pub fn new(look: Option<&Look>) -> Theme {
        let Some(l) = look else {
            let s = String::from;
            return Theme { bar: s("7"), hint: s("7"), selected: s("7"), selected_hint: s("7"), faint: s("2") };
        };
        let mix = |part: u32| {
            let c = |i: usize| (l.foreground[i] as u32 * part + l.background[i] as u32 * (100 - part)) / 100;
            format!("2;{};{};{}", c(0), c(1), c(2))
        };
        Theme {
            bar: format!("48;{}", mix(12)),
            hint: format!("48;{};38;{}", mix(12), mix(60)),
            selected: format!("48;{}", mix(24)),
            selected_hint: format!("48;{};38;{}", mix(24), mix(70)),
            faint: format!("38;{}", mix(60)),
        }
    }
}

/// `s` in at most `width` columns, ending in … if some is missing.
fn fit(s: &str, width: usize) -> String {
    if s.width() <= width {
        return s.to_string();
    }
    let (mut out, mut w) = (String::new(), 1);
    for c in s.chars() {
        w += c.width().unwrap_or(0);
        if w > width {
            break;
        }
        out.push(c);
    }
    if width > 0 {
        out.push('…');
    }
    out
}

/// One screen line, written left to right and never past its end.
struct Line<'a> {
    out: &'a mut String,
    y: usize,
    col: usize,
    width: usize,
}

impl<'a> Line<'a> {
    fn new(out: &'a mut String, y: usize, width: usize) -> Line<'a> {
        let _ = write!(out, "\x1b[{};1H", y + 1);
        Line { out, y, col: 0, width }
    }
    fn put(&mut self, style: &str, s: &str) {
        let s = fit(s, self.width - self.col);
        self.col += s.width();
        let _ = write!(self.out, "\x1b[0;{style}m{s}");
    }
    fn to(&mut self, style: &str, col: usize) {
        let n = col.min(self.width).saturating_sub(self.col);
        self.put(style, &" ".repeat(n));
    }
    /// Text in a column of its own.
    fn cell(&mut self, style: &str, s: &str, end: usize) {
        let room = end.min(self.width).saturating_sub(self.col + 1);
        self.put(style, &fit(s, room));
        self.to(style, end);
    }
    fn button(&mut self, t: &Theme, label: &str, key: &str, action: Action, buttons: &mut Vec<Button>) {
        let from = self.col;
        self.put(&format!("{};1", t.bar), &format!(" {label} "));
        if !key.is_empty() {
            self.put(&t.hint, &format!("{key} "));
        }
        buttons.push((self.y, from..self.col, action));
    }
    fn end(mut self, style: &str) {
        self.to(style, self.width);
        self.out.push_str("\x1b[0m");
    }
}

/// How many columns a button takes.
fn size(label: &str, key: &str) -> usize {
    label.width() + 2 + if key.is_empty() { 0 } else { key.width() + 1 }
}

/// The line under a tab. `keys`: this terminal can send ctrl-< and ctrl->.
#[allow(clippy::too_many_arguments)]
pub fn bar(
    out: &mut String,
    t: &Theme,
    (width, y): (usize, usize),
    tab: Option<&Tab>,
    notice: Option<&str>,
    scrolled: usize,
    keys: bool,
    buttons: &mut Vec<Button>,
) {
    let roomy = width >= 90 && keys;
    let mut l = Line::new(out, y, width);
    l.button(t, "‹", if roomy { "ctrl-<" } else { "" }, Action::Previous, buttons);
    l.button(t, "›", if roomy { "ctrl->" } else { "" }, Action::Next, buttons);
    let right = [("New", "", Action::New), ("Tabs", "ctrl-]", Action::Tabs)];
    let right_at = width.saturating_sub(right.iter().map(|(a, b, _)| size(a, b)).sum());
    l.put(&t.bar, " ");
    if let Some(n) = notice {
        l.cell(&t.bar, n, right_at);
    } else if scrolled > 0 {
        l.cell(&t.bar, &format!("{scrolled} lines up. Type to go back down."), right_at);
    } else if let Some(tab) = tab {
        let who = tab.id.owner.as_ref().map(|o| format!("{o}: ")).unwrap_or_default();
        l.cell(
            &format!("{};1", t.bar),
            &format!("{who}{}", tab.name),
            (l.col + who.width() + tab.name.width() + 1).min(right_at),
        );
        for s in [&tab.running, &tab.folder] {
            // Not again when the name is made of it.
            if !s.is_empty() && *s != tab.name && l.col + 2 < right_at {
                l.put(&t.hint, " ");
                l.cell(&t.hint, s, (l.col + s.width() + 1).min(right_at));
            }
        }
    }
    l.to(&t.bar, right_at);
    for (label, key, action) in right {
        l.button(t, label, key, action, buttons);
    }
    l.end(&t.bar);
}

#[derive(Default)]
pub struct List {
    pub search: String,
    pub selected: Option<TabId>,
    /// The first line in view.
    pub top: usize,
    /// ctx wouldn't close this tab (something is running in it); asking again insists.
    pub refused: Option<TabId>,
}

impl List {
    pub fn found<'a>(&self, tabs: &'a [Tab]) -> Vec<&'a Tab> {
        tabs.iter().filter(|t| t.matches(&self.search)).collect()
    }

    fn position(&self, found: &[&Tab]) -> usize {
        found.iter().position(|t| Some(&t.id) == self.selected.as_ref()).unwrap_or(0)
    }

    /// The selected tab: the first one when the one selected isn't in the list any more.
    pub fn current<'a>(&self, tabs: &'a [Tab]) -> Option<&'a Tab> {
        let found = self.found(tabs);
        found.get(self.position(&found)).copied()
    }

    /// The search changed: select the first tab named like it, else the first one found.
    pub fn searched(&mut self, tabs: &[Tab]) {
        let search = self.search.to_lowercase();
        let found = self.found(tabs);
        let named = |t: &&&Tab| search.split_whitespace().all(|w| t.name.to_lowercase().contains(w));
        self.selected = found.iter().find(named).or(found.first()).map(|t| t.id.clone());
        self.refused = None;
    }

    pub fn step(&mut self, tabs: &[Tab], by: isize) {
        let found = self.found(tabs);
        let to = self.position(&found).saturating_add_signed(by).min(found.len().saturating_sub(1));
        self.selected = found.get(to).map(|t| t.id.clone());
        self.refused = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        out: &mut String,
        t: &Theme,
        (width, height): (usize, usize),
        tabs: &[Tab],
        shown: Option<&TabId>,
        notice: Option<&str>,
        buttons: &mut Vec<Button>,
    ) {
        let found = self.found(tabs);
        let at = self.position(&found);
        let mut l = Line::new(out, 0, width);
        l.put("1", " Search  ");
        l.put("0", &self.search);
        let cursor = l.col;
        if self.search.is_empty() {
            l.put(&t.faint, " type a name, command or folder");
        }
        l.end("0");
        let mut l = Line::new(out, 1, width);
        l.put(&t.faint, &format!(" {}", notice.unwrap_or("")));
        l.end("0");

        // Headings only when there's more than one window to tell apart.
        let group = |t: &Tab| (t.id.owner.clone(), t.window);
        let many = tabs.windows(2).any(|w| group(&w[0]) != group(&w[1]));
        let mut lines: Vec<Result<(usize, &Tab), String>> = Vec::new();
        for (i, tab) in found.iter().enumerate() {
            if many && (i == 0 || group(found[i - 1]) != group(tab)) {
                let window = tab.window_name.clone().unwrap_or(format!("Window {}", tab.window));
                lines.push(Err(match &tab.id.owner {
                    Some(o) => format!("{o}: {window}"),
                    None => window,
                }));
            }
            lines.push(Ok((i, tab)));
        }
        let room = height.saturating_sub(3);
        let line = lines.iter().position(|l| matches!(l, Ok((i, _)) if *i == at)).unwrap_or(0);
        // Its heading too, when it's the first under one.
        let from = if line > 0 && lines[line - 1].is_err() { line - 1 } else { line };
        self.top = self.top.min(from).max((line + 1).saturating_sub(room)).min(lines.len().saturating_sub(room));

        // Three columns when they fit, else the name and what's running.
        let (names, runs) = if width >= 80 { (width * 4 / 10, width * 7 / 10) } else { (width * 6 / 10, width) };
        for y in 0..room {
            let mut l = Line::new(out, y + 2, width);
            match lines.get(self.top + y) {
                Some(Ok((i, tab))) => {
                    let selected = *i == at;
                    let (main, hint) =
                        if selected { (&t.selected[..], &t.selected_hint[..]) } else { ("0", &t.faint[..]) };
                    l.put(main, if shown == Some(&tab.id) { " • " } else { "   " });
                    l.put(main, &"  ".repeat(tab.depth.min(6)));
                    l.cell(&format!("{main};1"), &tab.name, names);
                    let doing = match (&tab.running[..], tab.busy, tab.unread) {
                        ("", false, 0) => String::new(),
                        ("", false, 1) => "1 new line".into(),
                        ("", false, n) => format!("{n} new lines"),
                        ("", true, _) => "busy".into(),
                        (r, ..) => r.into(),
                    };
                    l.cell(if tab.busy { main } else { hint }, &doing, runs);
                    if runs < width {
                        l.cell(hint, &tab.folder, width);
                    }
                    l.end(main);
                    buttons.push((y + 2, 0..width, Action::Open(tab.id.clone())));
                }
                Some(Err(heading)) => {
                    l.put(&t.faint, &format!(" {heading}"));
                    l.end("0");
                }
                None => {
                    if y == 0 && found.is_empty() {
                        l.put(
                            &t.faint,
                            &match self.search.trim() {
                                "" => "   No tabs are open.".to_string(),
                                s => format!("   No tab matches. Enter opens a new one named \"{s}\"."),
                            },
                        );
                    }
                    l.end("0");
                }
            }
        }

        let mut l = Line::new(out, height - 1, width);
        let mut left = vec![("Back", "esc", Action::Back), ("New", "ctrl-n", Action::New)];
        if shown.is_none() {
            left.remove(0);
        }
        if !found.is_empty() {
            left.push(("Close", "ctrl-x", Action::Close));
        }
        let leave = ("Leave", "ctrl-c", Action::Leave);
        let all: usize = left.iter().chain([&leave]).map(|(a, b, _)| size(a, b)).sum();
        let key = |k: &'static str| if all <= width { k } else { "" };
        for (label, k, action) in left {
            l.button(t, label, key(k), action, buttons);
        }
        l.to(&t.bar, width.saturating_sub(size(leave.0, key(leave.1))));
        l.button(t, leave.0, key(leave.1), leave.2, buttons);
        l.end(&t.bar);
        let _ = write!(out, "\x1b[1;{}H", cursor.min(width - 1) + 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::tests::tab;

    /// What's drawn, without colours, a line each.
    fn shown(out: &str) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for part in out.split("\x1b[").skip(1) {
            let end = part.find(|c: char| c.is_ascii_alphabetic()).unwrap();
            if &part[end..end + 1] == "H" {
                lines.push(String::new());
            }
            lines.last_mut().unwrap().push_str(&part[end + 1..]);
        }
        lines
    }

    #[test]
    fn every_line_is_as_wide_as_the_screen() {
        let mut tabs: Vec<Tab> = (1..30).map(|n| tab(n, &format!("Tab with a rather long name 漢字 {n}"))).collect();
        tabs[3].window = 2;
        for width in [20, 34, 60, 80, 200] {
            for keys in [true, false] {
                let (mut out, mut buttons) = (String::new(), Vec::new());
                bar(&mut out, &Theme::new(None), (width, 0), Some(&tabs[0]), None, 0, keys, &mut buttons);
                assert_eq!(shown(&out)[0].width(), width, "{:?}", shown(&out));
            }
            let mut list = List { selected: Some(tabs[20].id.clone()), ..Default::default() };
            let (mut out, mut buttons) = (String::new(), Vec::new());
            list.draw(&mut out, &Theme::new(None), (width, 12), &tabs, None, None, &mut buttons);
            let lines = shown(&out);
            assert!(lines[..12].iter().all(|l| l.width() == width), "{lines:#?}");
            assert!(buttons.iter().any(|b| b.2 == Action::Open(tabs[20].id.clone())), "the selected tab is in view");
        }
    }

    #[test]
    fn moving_stays_in_the_list_and_searching_keeps_a_selection() {
        let tabs = vec![tab(1, "one"), tab(2, "two"), tab(3, "three")];
        let mut l = List { selected: Some(tabs[1].id.clone()), ..Default::default() };
        l.step(&tabs, 9);
        assert_eq!(l.current(&tabs).unwrap().name, "three");
        l.step(&tabs, -9);
        assert_eq!(l.current(&tabs).unwrap().name, "one");
        // Their folder has a t too, but it's a name that's looked for first.
        l.search = "t".into();
        l.searched(&tabs);
        assert_eq!(l.current(&tabs).unwrap().name, "two");
        l.search = "zebra".into();
        l.searched(&tabs);
        assert!(l.current(&tabs).is_none());
    }
}
