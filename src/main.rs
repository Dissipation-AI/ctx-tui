//! ctx-tui: ctx in a terminal, for machines without CTX.app. One tab fills the screen, with a line
//! of buttons under it; a list switches between tabs. There's nothing to attach to or detach from:
//! the tabs are the ctx server's, and this shows them.

mod ctx;
mod keys;
mod remote;
mod rows;
mod still;
mod term;
mod ui;
mod view;

use crossterm::event::{
    self, Event as Input, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ctx::Tab;
use rows::Row;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};
use still::Still;
use term::Term;
use ui::{Action, List, Theme};
use view::{Answer, Input as Typed, Reply, Said, ScreenUpdate, View};

pub enum Event {
    Input(Input),
    /// The terminal is gone, or it's told to end.
    Hangup,
    Server(u64, Said),
    Down(u64, String),
    /// What `ctx list tabs` said, and what it was asked for.
    Tabs(For, Result<Vec<Tab>, String>),
    Opened(Result<u64, String>),
    Closed(u64, Result<(), String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum For {
    /// Keeping the open list up to date.
    List,
    /// The tab this many places on.
    Step(isize),
    /// The tab shown is gone: the list, or leaving when no tab is left.
    Gone(String),
    /// Which tab to show first: the one with this name, else the last one shown.
    Start(Option<String>),
}

/// The tab's screen, as the server last drew it.
#[derive(Default)]
struct Screen {
    lines: Vec<Row>,
    columns: u16,
    cursor: Option<[u16; 2]>,
    shape: u8,
    mouse: bool,
    full_screen: bool,
    history: (u64, u64),
}

/// A press of the left button that hasn't been let go.
#[derive(Clone, PartialEq)]
enum Press {
    /// On a button, which acts when let go over it (so that a last report doesn't come after
    /// ctx-tui has left, and end up typed at a shell).
    Button(Action),
    /// On the tab, at this row (counted from the bottom) and column: dragging selects.
    Select(usize, usize),
    /// Handed to the program, which gets the rest too.
    Program,
}

struct App {
    term: Term,
    theme: Theme,
    events: SyncSender<Event>,
    size: (u16, u16),
    /// The way to the server, until that goes away.
    view: Option<View>,
    serial: u64,
    shown: Option<u64>,
    /// The request that showed it, until a list of tabs has it: earlier lists may still come.
    showing: Option<u64>,
    screen: Screen,
    still: Option<Still>,
    press: Option<Press>,
    list: Option<List>,
    tabs: Vec<Tab>,
    listing: bool,
    listed: Instant,
    notice: Option<(String, Instant)>,
    buttons: Vec<ui::Button>,
    /// What to draw again: everything, or these rows of the tab, or the bar.
    all: bool,
    dirty: Vec<bool>,
    bar: bool,
    /// Whether every mouse movement is being reported (only when the program wants it).
    motion: bool,
    /// A tab is being opened: what's typed meanwhile is for it.
    opening: bool,
    typed: Vec<Input>,
    leave: Option<Result<(), String>>,
}

impl App {
    /// Rows for the tab: all but the bar's.
    fn tab_size(&self) -> (u16, u16) {
        (self.size.0, self.size.1.saturating_sub(1).max(1))
    }

    fn say(&mut self, s: impl Into<String>) {
        self.notice = Some((s.into(), Instant::now()));
        self.bar = true;
    }

    /// Run something that takes a while (a `ctx` sentence) and hear what came of it as an event.
    fn later(&self, f: impl FnOnce() -> Event + Send + 'static) {
        let tx = self.events.clone();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
    }

    fn list_tabs(&mut self, why: For) {
        if why == For::List {
            if self.listing {
                return;
            }
            self.listing = true;
        }
        self.later(|| Event::Tabs(why, ctx::list_tabs()));
    }

    fn info(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| Some(t.number) == self.shown)
    }

    fn show(&mut self, tab: u64) {
        self.list = None;
        self.all = true;
        if self.shown == Some(tab) && self.view.is_some() {
            return;
        }
        self.still = None;
        self.press = None;
        self.screen = Screen::default();
        if self.view.is_none() {
            self.serial += 1;
            match View::open(self.serial, &self.events) {
                Ok(v) => self.view = Some(v),
                Err(e) => {
                    self.shown = None;
                    self.say(e);
                    return self.open_list();
                }
            }
        }
        let size = self.tab_size();
        if let Some(v) = &mut self.view {
            self.showing = Some(v.show(tab, self.term.look.as_ref(), size));
        }
        remember(tab);
        self.shown = Some(tab);
    }

    fn open_list(&mut self) {
        self.still = None;
        self.list = Some(List { selected: self.shown, ..List::default() });
        self.all = true;
        self.list_tabs(For::List);
    }

    /// The tab shown isn't in the server's list.
    fn ended(&mut self) {
        let name = self.info().map(|t| t.name.clone()).unwrap_or("The tab".into());
        self.gone(format!("{name} ended."));
    }

    fn gone(&mut self, why: String) {
        self.shown = None;
        self.list_tabs(For::Gone(why));
    }

    fn new_tab(&mut self, name: Option<String>) {
        let beside = match &self.list {
            Some(l) => l.current(&self.tabs).or(self.info()),
            None => self.info(),
        }
        .cloned();
        self.say("Opening a tab…");
        self.opening = true;
        self.later(move || Event::Opened(ctx::open_tab(beside.as_ref(), name.as_deref())));
    }

    fn opened(&mut self) {
        self.opening = false;
        for i in std::mem::take(&mut self.typed) {
            self.on(Event::Input(i));
        }
    }

    fn act(&mut self, a: Action) {
        match a {
            Action::Previous => self.list_tabs(For::Step(-1)),
            Action::Next => self.list_tabs(For::Step(1)),
            Action::Tabs => self.open_list(),
            Action::New => self.new_tab(None),
            Action::Back => {
                if self.shown.is_some() {
                    self.list = None;
                    self.notice = None;
                    self.all = true;
                }
            }
            Action::Open(id) => self.show(id),
            Action::Close => {
                let Some(l) = &self.list else { return };
                let Some(id) = l.current(&self.tabs).map(|t| t.number) else { return };
                let anyway = l.refused == Some(id);
                self.later(move || {
                    let r = ctx::close_tab(id, anyway);
                    Event::Closed(id, r)
                });
            }
            Action::Leave => self.leave = Some(Ok(())),
        }
    }

    fn on(&mut self, e: Event) {
        match e {
            Event::Input(i @ (Input::Key(_) | Input::Paste(_))) if self.opening => self.typed.push(i),
            Event::Input(i) => self.on_input(i),
            Event::Hangup => self.leave = Some(Ok(())),
            Event::Server(serial, m) if serial == self.serial => self.on_server(m),
            Event::Down(serial, why) if serial == self.serial => {
                self.view = None;
                if self.shown.is_some() {
                    self.gone(why);
                }
            }
            Event::Server(..) | Event::Down(..) => {}
            Event::Tabs(why, r) => self.on_tabs(why, r),
            Event::Opened(Ok(id)) => {
                self.notice = None;
                self.list_tabs(For::List);
                self.show(id);
                self.opened();
            }
            // Not even a first tab: there's nothing to show it over.
            Event::Opened(Err(e)) if self.list.is_none() && self.shown.is_none() => self.leave = Some(Err(e)),
            Event::Opened(Err(e)) => {
                self.typed.clear();
                self.opened();
                self.say(e);
            }
            Event::Closed(id, r) => {
                match r {
                    // (Closing the tab shown is noticed as its end.)
                    Ok(()) => self.notice = None,
                    Err(e) => {
                        self.say(format!("Again to close it anyway. {e}"));
                        if let Some(l) = &mut self.list {
                            l.refused = Some(id);
                        }
                    }
                }
                self.all = true;
                self.list_tabs(For::List);
            }
        }
    }

    fn on_tabs(&mut self, why: For, r: Result<Vec<Tab>, String>) {
        if why == For::List {
            self.listing = false;
            self.listed = Instant::now();
        }
        let tabs = match (r, &why) {
            (Ok(t), _) => t,
            // With no tab to show and none to choose, there's nothing left to do here.
            (Err(e), For::Gone(_) | For::Start(_)) => {
                self.leave = Some(Err(e));
                return;
            }
            (Err(e), _) => return self.say(e),
        };
        if self.tabs != tabs {
            self.tabs = tabs;
            self.bar = true;
            self.all |= self.list.is_some();
        }
        match why {
            For::List => {}
            For::Step(by) => {
                let Some(at) = self.tabs.iter().position(|t| Some(t.number) == self.shown) else { return };
                let to = (at as isize + by).rem_euclid(self.tabs.len() as isize) as usize;
                if to == at {
                    return self.say("This is the only tab.");
                }
                let id = self.tabs[to].number;
                self.show(id);
            }
            For::Gone(_) if self.tabs.is_empty() => self.leave = Some(Ok(())),
            For::Gone(why) => {
                self.say(why);
                if self.list.is_none() {
                    self.open_list();
                }
                self.all = true;
            }
            For::Start(name) => {
                let wanted = |t: &&Tab| match &name {
                    Some(n) => t.name.eq_ignore_ascii_case(n) || t.number.to_string() == *n,
                    None => remembered() == Some(t.number),
                };
                match (self.tabs.iter().find(wanted).map(|t| t.number), name) {
                    (Some(id), _) => {
                        self.show(id);
                        self.opened();
                    }
                    (None, Some(n)) => self.leave = Some(Err(format!("No open tab is named \"{n}\"."))),
                    (None, None) if self.tabs.is_empty() => self.new_tab(None),
                    (None, None) => {
                        self.open_list();
                        self.opened();
                    }
                }
            }
        }
    }

    fn on_server(&mut self, m: Said) {
        match m {
            // `ctx show`: whoever asked wants this tab looked at. (Not another account's, whose
            // places are above 32 bits.)
            Said::Show(tab) if tab >> 32 == 0 => return self.show(tab),
            _ => {}
        }
        let Some(shown) = self.shown else { return };
        match m {
            Said::Screen(u) if u.tab == shown => self.on_screen(u),
            Said::Reply(Reply { id, .. }) if id.is_some() && id == self.showing => self.ended(),
            Said::Reply(Reply { id: Some(id), ok: Some(Answer::Lines(h)) }) => {
                let width = self.size.0 as usize;
                if self.still.as_mut().is_some_and(|s| s.arrived(id, h, width)) {
                    self.scroll(0);
                }
            }
            Said::Tabs(list) => {
                let own = list.windows.iter().flat_map(|w| w.tabs.iter().map(move |t| (w, t)));
                let Some((w, t)) = own.into_iter().find(|(_, t)| t.number == shown) else {
                    if self.showing.is_none() {
                        self.ended();
                    }
                    return;
                };
                self.showing = None;
                let mut new = ctx::tab_from(t, w.name.as_deref(), 0);
                new.window = w.number;
                match self.tabs.iter_mut().find(|t| t.number == new.number) {
                    Some(old) => {
                        new.depth = old.depth;
                        self.bar |= *old != new;
                        *old = new;
                    }
                    None => {
                        self.tabs.push(new);
                        self.bar = true;
                    }
                }
            }
            // Programs may set the clipboard: the one of the terminal this runs in.
            Said::Clipboard(c) if c.tab == shown => drop(copy(&c.text, &self.term)),
            _ => {}
        }
    }

    fn on_screen(&mut self, u: ScreenUpdate) {
        let s = &mut self.screen;
        let rows = (u.rows as usize).min(1000);
        s.lines.resize(rows, Row::default());
        self.dirty.resize(rows, true);
        for r in u.changed {
            if let Some(line) = s.lines.get_mut(r.row as usize) {
                *line = Row { runs: r.runs, wraps: r.wraps };
                self.dirty[r.row as usize] = true;
            }
        }
        self.all |= s.columns != u.columns;
        s.columns = u.columns;
        s.cursor = u.cursor.filter(|_| u.cursor_visible);
        s.shape = match &u.cursor_shape[..] {
            "underline" => 4,
            "bar" => 6,
            _ => 2,
        } - u.cursor_blink as u8;
        s.mouse = u.mouse_tracking;
        s.full_screen = u.full_screen;
        s.history = (u.history_first, u.history_end);
    }

    fn on_input(&mut self, i: Input) {
        match i {
            Input::Resize(w, h) => {
                self.size = (w.max(1), h.max(2));
                self.still = None;
                self.all = true;
                let size = self.tab_size();
                if let Some(c) = &mut self.view {
                    c.resize(size);
                }
            }
            Input::Key(k) if self.list.is_some() => self.on_list_key(k),
            Input::Key(k) => self.on_key(k),
            Input::Mouse(m) => self.on_mouse(m),
            Input::Paste(p) => match &mut self.list {
                Some(l) => {
                    l.search.push_str(ctx::plain(&p).trim());
                    l.searched(&self.tabs);
                    self.all = true;
                }
                None => self.type_in(Typed::Paste(p)),
            },
            Input::FocusGained => self.pass(Typed::Focus(true)),
            Input::FocusLost => self.pass(Typed::Focus(false)),
        }
    }

    fn pass(&mut self, input: Typed) {
        if let Some(c) = &mut self.view {
            c.input(input);
        }
    }

    /// Something typed: it goes to the tab as it is now, so out of the scrollback first.
    fn type_in(&mut self, input: Typed) {
        if self.still.take().is_some() {
            self.all = true;
        }
        // Another viewer (CTX.app, another login) may have sized the tab for itself. A tab has one
        // size: that of whoever types.
        let size = self.tab_size();
        if (self.screen.columns, self.screen.lines.len() as u16) != size
            && let Some(c) = &mut self.view
        {
            c.resize(size);
        }
        self.pass(input);
    }

    fn on_key(&mut self, k: KeyEvent) {
        let page = self.tab_size().1 as isize - 1;
        // A full-screen program has no scrollback, and may have a use for these.
        let scrolls = !self.screen.full_screen;
        match keys::own(&k, self.term.kitty) {
            Some(keys::Own::Tabs) => self.act(Action::Tabs),
            Some(keys::Own::Previous) => self.act(Action::Previous),
            Some(keys::Own::Next) => self.act(Action::Next),
            Some(keys::Own::PageUp) if scrolls => self.scroll(page),
            Some(keys::Own::PageDown) if scrolls => self.scroll(-page),
            _ => {
                if let Some(i) = keys::input(&k, self.term.kitty) {
                    self.type_in(i);
                }
            }
        }
    }

    fn on_list_key(&mut self, k: KeyEvent) {
        // The list's own key again is for the program.
        if keys::own(&k, self.term.kitty) == Some(keys::Own::Tabs) {
            if self.shown.is_some() {
                self.act(Action::Back);
                self.type_in(Typed::Text("\x1d".into()));
            }
            return;
        }
        let page = self.size.1.saturating_sub(4) as isize;
        let Some(l) = &mut self.list else { return };
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        self.all = true;
        match k.code {
            KeyCode::Char('c' | 'd') if ctrl => self.act(Action::Leave),
            KeyCode::Char('n') if ctrl => self.act(Action::New),
            KeyCode::Char('x') if ctrl => self.act(Action::Close),
            KeyCode::Char('u') if ctrl => {
                l.search.clear();
                l.searched(&self.tabs);
            }
            // The tabs before and after, for terminals that can't send ctrl-< and ctrl->: a name
            // can't have < or > in it, so there's nothing to look for with them.
            KeyCode::Char('<') | KeyCode::Left if l.search.is_empty() => self.act(Action::Previous),
            KeyCode::Char('>') | KeyCode::Right if l.search.is_empty() => self.act(Action::Next),
            KeyCode::Char(c) if !ctrl && !k.modifiers.contains(KeyModifiers::ALT) => {
                l.search.push(c);
                l.searched(&self.tabs);
            }
            KeyCode::Backspace => {
                l.search.pop();
                l.searched(&self.tabs);
            }
            KeyCode::Esc => self.act(Action::Back),
            KeyCode::Up => l.step(&self.tabs, -1),
            KeyCode::Down => l.step(&self.tabs, 1),
            KeyCode::PageUp => l.step(&self.tabs, -page),
            KeyCode::PageDown => l.step(&self.tabs, page),
            KeyCode::Enter => match l.current(&self.tabs).map(|t| t.number) {
                Some(id) => self.act(Action::Open(id)),
                None => {
                    let name = Some(l.search.trim().to_string()).filter(|s| !s.is_empty());
                    self.new_tab(name);
                }
            },
            _ => {}
        }
    }

    fn on_mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column as usize, m.row as usize);
        let down = m.kind == MouseEventKind::Down(MouseButton::Left);
        let wheel = match m.kind {
            MouseEventKind::ScrollUp => 3,
            MouseEventKind::ScrollDown => -3,
            _ => 0,
        };
        if let Some(l) = &mut self.list
            && wheel != 0
        {
            l.step(&self.tabs, -wheel / 3);
            self.all = true;
            return;
        }
        let button = self.buttons.iter().find(|(by, bx, _)| *by == y && bx.contains(&x)).map(|b| b.2.clone());
        if down && let Some(a) = button {
            self.press = Some(Press::Button(a));
            return;
        }
        if let Some(Press::Button(a)) = &self.press {
            if m.kind == MouseEventKind::Up(MouseButton::Left) {
                let hit = button.as_ref() == Some(a);
                self.press = None;
                if let (true, Some(a)) = (hit, button) {
                    self.act(a);
                }
            }
            return;
        }
        let rows = self.tab_size().1 as usize;
        if self.list.is_some() || (y >= rows && self.press.is_none()) {
            return;
        }
        let y = y.min(rows - 1);
        // Shift is how terminals select text in spite of a program that uses the mouse.
        let programs = self.screen.mouse && self.still.is_none() && !m.modifiers.contains(KeyModifiers::SHIFT);
        if self.press == Some(Press::Program) || (programs && self.press.is_none()) {
            self.press = match m.kind {
                MouseEventKind::Down(_) => Some(Press::Program),
                MouseEventKind::Up(_) => None,
                _ => self.press.take(),
            };
            if let Some(mut i) = keys::mouse(&m) {
                i.row = y as u16;
                self.pass(Typed::Mouse(i));
            }
            return;
        }
        match m.kind {
            _ if wheel != 0 && self.screen.full_screen && self.still.is_none() => {
                // What terminals do for full-screen programs that don't use the mouse (less, man).
                let key = if wheel > 0 { "up" } else { "down" };
                for _ in 0..3 {
                    self.pass(Typed::Key(key.into()));
                }
            }
            _ if wheel != 0 => self.scroll(wheel),
            MouseEventKind::Down(MouseButton::Left) => {
                let row = match &self.still {
                    Some(s) => s.at(y),
                    None => self.screen.lines.len().saturating_sub(1).saturating_sub(y),
                };
                self.press = Some(Press::Select(row, x));
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let Some(Press::Select(row, col)) = self.press else { return };
                let still = self.still.get_or_insert_with(|| still_of(&self.screen));
                still.selection = Some([(row, col), (still.at(y), x)]);
                self.all = true;
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.press = None;
                let Some(s) = self.still.as_mut().filter(|s| s.selection.is_some()) else { return };
                let text = s.copy();
                s.selection = None;
                if s.offset == 0 {
                    self.still = None;
                }
                self.all = true;
                if !text.trim().is_empty() {
                    self.say(if copy(&text, &self.term) {
                        format!("Copied {} characters.", text.chars().count())
                    } else {
                        // Nothing here reaches that clipboard; ctx-tui run beside it does.
                        format!("Not copied. Run at your end: ctx-tui on {}", hostname())
                    });
                }
            }
            _ => {}
        }
    }

    fn scroll(&mut self, up: isize) {
        let still = self.still.get_or_insert_with(|| still_of(&self.screen));
        still.scroll(up);
        if let (Some((from, count)), Some(c)) = (still.need(), &mut self.view) {
            let id = c.history(from, count);
            still.asked(id);
        }
        // Back at the bottom, or there's nothing above: live again.
        if still.offset == 0 && still.selection.is_none() && (up < 0 || !still.waiting()) {
            self.still = None;
        }
        self.all = true;
    }

    fn draw(&mut self) {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let rows = height - 1;
        let any = self.all || self.bar || (self.list.is_none() && self.still.is_none());
        if !any {
            return;
        }
        let mut out = String::from("\x1b[?2026h\x1b[?25l");
        let notice = self.notice.as_ref().map(|n| &n.0[..]);
        if let Some(l) = &mut self.list {
            self.buttons.clear();
            let size = (width, height);
            l.draw(&mut out, &self.theme, size, &self.tabs, self.shown, notice, &mut self.buttons);
            out.push_str("\x1b[6 q\x1b[?25h");
        } else {
            for y in 0..rows {
                if !self.all && (self.still.is_some() || !self.dirty.get(y).is_some_and(|d| *d)) {
                    continue;
                }
                let blank = Row::default();
                let (row, selected) = match &self.still {
                    Some(s) => (s.line(y), s.selected(y)),
                    None => (self.screen.lines.get(y), 0..0),
                };
                rows::draw(&mut out, y, width, row.unwrap_or(&blank), selected);
            }
            if self.still.is_none() {
                self.dirty.fill(false);
            }
            if self.all || self.bar {
                self.buttons.clear();
                let tab = self.tabs.iter().find(|t| Some(t.number) == self.shown);
                let up = self.still.as_ref().map_or(0, |s| s.offset);
                let at = (width, rows);
                ui::bar(&mut out, &self.theme, at, tab, notice, up, self.term.kitty, &mut self.buttons);
                if let Some(t) = tab {
                    out.push_str(&format!("\x1b]2;{}\x1b\\", t.name));
                }
            }
            if let (Some([x, y]), None) = (self.screen.cursor, &self.still)
                && (y as usize) < rows
            {
                let x = (x as usize).min(width - 1);
                out.push_str(&format!("\x1b[{};{}H\x1b[{} q\x1b[?25h", y + 1, x + 1, self.screen.shape));
            }
        }
        let motion = self.list.is_none() && self.screen.mouse;
        if motion != self.motion {
            self.motion = motion;
            // Turning 1003 off turns all mouse reports off in some terminals.
            out.push_str(if motion { "\x1b[?1003h" } else { "\x1b[?1003l\x1b[?1002h" });
        }
        out.push_str("\x1b[?2026l");
        term::write(out.as_bytes());
        (self.all, self.bar) = (false, false);
    }

    fn run(&mut self, events: &Receiver<Event>) -> Result<(), String> {
        loop {
            // Nothing happens between events, except a notice going away and the list's refresh.
            let wait = match (&self.list, &self.notice) {
                (None, None) => Duration::from_secs(3600),
                _ => Duration::from_millis(500),
            };
            if let Ok(e) = events.recv_timeout(wait) {
                self.on(e);
                // Everything that's already here, so that only the latest screen is drawn. Not
                // without end: a busy tab always has more.
                let until = Instant::now() + Duration::from_millis(30);
                while self.leave.is_none()
                    && Instant::now() < until
                    && let Ok(e) = events.try_recv()
                {
                    self.on(e);
                }
            }
            if let Some(r) = self.leave.take() {
                return r;
            }
            if self.notice.as_ref().is_some_and(|n| n.1.elapsed() > Duration::from_secs(4)) {
                self.notice = None;
                (self.bar, self.all) = (true, self.all || self.list.is_some());
            }
            if self.list.is_some() && self.listed.elapsed() > Duration::from_secs(1) {
                self.list_tabs(For::List);
            }
            self.draw();
        }
    }
}

fn still_of(s: &Screen) -> Still {
    // A full-screen program's screen isn't the end of the scrollback.
    let (first, end) = if s.full_screen { (0, 0) } else { s.history };
    Still::new(s.lines.clone(), first, end)
}

/// Whether this runs on the Mac someone is sitting at, whose clipboard is then right here.
fn on_a_mac() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("SSH_CONNECTION").is_none()
}

/// Onto the clipboard of the computer the person is sitting at, and whether it got there: with
/// pbcopy, else by asking the terminal, however many ssh hops away (OSC 52).
fn copy(text: &str, term: &Term) -> bool {
    if on_a_mac() && pbcopy(text).is_ok_and(|ok| ok) {
        return true;
    }
    let mut out = String::new();
    if crossterm::Command::write_ansi(&crossterm::clipboard::CopyToClipboard::to_clipboard_from(text), &mut out).is_ok()
    {
        term::write(out.as_bytes());
    }
    term.copies
}

fn pbcopy(text: &str) -> std::io::Result<bool> {
    use std::process::{Command, Stdio};
    let quiet = Stdio::null;
    // Without a UTF-8 locale it would take the text for Mac Roman.
    let mut c = Command::new("pbcopy")
        .env("LC_ALL", "en_US.UTF-8")
        .stdin(Stdio::piped())
        .stdout(quiet())
        .stderr(quiet())
        .spawn()?;
    if let Some(mut to) = c.stdin.take() {
        std::io::Write::write_all(&mut to, text.as_bytes())?;
    }
    Ok(c.wait()?.success())
}

fn hostname() -> String {
    let mut b = [0u8; 256];
    // SAFETY: b is valid for its length, and its last byte stays 0.
    unsafe { libc::gethostname(b.as_mut_ptr().cast(), b.len() - 1) };
    let name = String::from_utf8_lossy(b.split(|c| *c == 0).next().unwrap_or(&[])).into_owned();
    name.split('.').next().unwrap_or_default().to_string()
}

/// Where the last tab shown is kept, so the next login starts in it.
fn memory() -> Option<PathBuf> {
    let var = |v: &str| std::env::var_os(v).filter(|s| !s.is_empty()).map(PathBuf::from);
    let dir = var("CTX_HOME")
        .or_else(|| var("XDG_STATE_HOME").map(|d| d.join("ctx-tui")))
        .or_else(|| var("HOME").map(|h| h.join(".local/state/ctx-tui")))?;
    // Each machine has its own.
    let of = remote::get().map(|r| format!("-on-{}", r.host.replace('/', "_"))).unwrap_or_default();
    Some(dir.join(format!("last-tab{of}")))
}

fn remember(tab: u64) {
    let Some(p) = memory() else { return };
    let _ = p.parent().map(std::fs::create_dir_all);
    let _ = std::fs::write(p, format!("{tab}\n"));
}

fn remembered() -> Option<u64> {
    std::fs::read_to_string(memory()?).ok()?.trim().parse().ok()
}

/// Being killed, or losing the line, ends it like leaving does: with the terminal as it was.
/// (Called before other threads start, so that they leave these signals to this one.)
fn hear_signals(events: SyncSender<Event>) {
    // SAFETY: a set that's initialised before it's used, and valid pointers.
    let set = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGHUP);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    };
    std::thread::spawn(move || {
        let mut signal = 0;
        // SAFETY: as above.
        unsafe { libc::sigwait(&set, &mut signal) };
        let _ = events.send(Event::Hangup);
    });
}

const HELP: &str = "\
ctx-tui: ctx tabs in this terminal.

  ctx-tui                 the tab you were last in
  ctx-tui \"Dev server\"    that tab
  ctx-tui on HOST         the tabs of another machine, through ssh; also: on HOST \"Dev server\"

ctrl-] opens the list of tabs; everything else is on the screen. Set it as what
an ssh login starts: https://github.com/Dissipation-AI/ctx-tui#at-login";

fn start(name: Option<String>) -> Result<(), String> {
    // Before the screen changes, so that what's wrong with ctx is said in plain sight.
    let (tx, rx) = sync_channel(256);
    let view = View::open(0, &tx)?;
    let mut term = Term::enter().map_err(|e| format!("ctx-tui needs a terminal: {e}"))?;
    let kitty = term.kitty;
    let early = std::mem::take(&mut term.early);
    hear_signals(tx.clone());
    let keys = tx.clone();
    std::thread::spawn(move || {
        while let Ok(e) = event::read() {
            if keys.send(Event::Input(e)).is_err() {
                return;
            }
        }
        let _ = keys.send(Event::Hangup);
    });
    let (w, h) = crossterm::terminal::size().unwrap_or((80, 24));
    let mut app = App {
        theme: Theme::new(term.look.as_ref()),
        term,
        events: tx,
        size: (w.max(1), h.max(2)),
        view: Some(view),
        serial: 0,
        shown: None,
        showing: None,
        screen: Screen::default(),
        still: None,
        press: None,
        list: None,
        tabs: Vec::new(),
        listing: false,
        listed: Instant::now(),
        notice: None,
        buttons: Vec::new(),
        all: true,
        dirty: Vec::new(),
        bar: true,
        motion: false,
        opening: true,
        typed: early.into_iter().map(Input::Key).collect(),
        leave: None,
    };
    app.list_tabs(For::Start(name));
    let r = app.run(&rx);
    term::leave(kitty);
    r
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let name = match args.iter().map(|a| &a[..]).collect::<Vec<_>>()[..] {
        ["--help" | "-h" | "help"] => return println!("{HELP}"),
        ["--version" | "version"] => {
            // As every piece of ctx says it, for `ctx update` and `ctx status`.
            let me = concat!(env!("CARGO_PKG_VERSION"), "+", env!("CTX_TUI_COMMIT"));
            let with = ctx::version().map(|v| format!(" {v}")).unwrap_or_default();
            return println!("ctx-tui {me}{with}");
        }
        [] => None,
        ["on", host] | ["on", host, _] => {
            if let Err(e) = remote::connect(host) {
                eprintln!("{e}");
                std::process::exit(1);
            }
            args.get(2).cloned()
        }
        [name] => Some(name.to_string()),
        _ => {
            eprintln!("{HELP}");
            std::process::exit(1);
        }
    };
    if let Err(e) = start(name) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
