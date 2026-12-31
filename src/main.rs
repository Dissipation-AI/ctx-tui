//! ctx-tui: ctx in a terminal, for machines without CTX.app. The terminal is the tab's, as if the
//! shell ran in it, and a key opens a list to switch to another. There's nothing to attach to or detach from:
//! the tabs are the ctx server's, and this shows them.

mod ctx;
mod keys;
mod print;
mod rows;
mod term;
mod ui;
mod view;

use crossterm::event::{
    self, Event as Input, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ctx::Tab;
use print::Printed;
use rows::Row;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};
use term::{Mouse, Term};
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
    /// The server has sent it.
    here: bool,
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
    printed: Printed,
    /// A full-screen program's screen, as drawn.
    drawn: Vec<Row>,
    /// When the terminal's size last changed: a drag changes it all the time.
    resized: Option<Instant>,
    /// What the left button went down on. It acts when let go over it (so that a last report
    /// doesn't come after ctx-tui has left, and end up typed at a shell).
    press: Option<Action>,
    list: Option<List>,
    tabs: Vec<Tab>,
    listing: bool,
    listed: Instant,
    notice: Option<(String, Instant)>,
    buttons: Vec<ui::Button>,
    /// What to draw again: the list or the tab, and the title.
    all: bool,
    title: bool,
    /// The mouse reports being asked for.
    mouse: Mouse,
    /// A tab is being opened: what's typed meanwhile is for it.
    opening: bool,
    typed: Vec<Input>,
    leave: Option<Result<(), String>>,
}

impl App {
    fn say(&mut self, s: impl Into<String>) {
        self.notice = Some((s.into(), Instant::now()));
        self.title = true;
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
        self.press = None;
        self.screen = Screen::default();
        self.printed.again();
        self.title = true;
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
        let size = self.size;
        if let Some(v) = &mut self.view {
            self.showing = Some(v.show(tab, self.term.look.as_ref(), size));
        }
        remember(tab);
        self.shown = Some(tab);
    }

    fn open_list(&mut self) {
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
            self.title = true;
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
                self.scrollback(id, Some(h));
            }
            Said::Reply(Reply { id: Some(id), .. }) => self.scrollback(id, None),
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
                        self.title |= *old != new;
                        *old = new;
                    }
                    None => {
                        self.tabs.push(new);
                        self.title = true;
                    }
                }
            }
            // Programs may set the clipboard: the one of the terminal this runs in.
            Said::Clipboard(c) if c.tab == shown => copy(&c.text),
            _ => {}
        }
    }

    fn on_screen(&mut self, u: ScreenUpdate) {
        let s = &mut self.screen;
        let rows = (u.rows as usize).min(1000);
        s.lines.resize(rows, Row::default());
        for r in u.changed {
            if let Some(line) = s.lines.get_mut(r.row as usize) {
                *line = Row { runs: r.runs, wraps: r.wraps };
            }
        }
        s.columns = u.columns;
        s.cursor = u.cursor.filter(|_| u.cursor_visible);
        s.shape = match &u.cursor_shape[..] {
            "underline" => 4,
            "bar" => 6,
            _ => 2,
        } - u.cursor_blink as u8;
        s.mouse = u.mouse_tracking;
        s.full_screen = u.full_screen;
        // (A full-screen program's screen isn't the end of the scrollback.)
        s.history = (u.history_first, u.history_end);
        s.here = true;
        self.printed.changed();
        self.all = true;
    }

    /// The lines that went up from the tab's screen: they go into the terminal's scrollback.
    fn scrollback(&mut self, request: u64, h: Option<view::HistoryLines>) {
        if !self.printed.is_reply(request) {
            return;
        }
        let mut out = String::from(BEGIN);
        self.term.other_screen(&mut out, false);
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let screen = print::fit(&self.screen.lines, height);
        self.printed.arrived(&mut out, h, screen, width, self.screen.history.1);
        out.push_str(END);
        term::write(out.as_bytes());
        self.all = true;
    }

    fn on_input(&mut self, i: Input) {
        match i {
            Input::Resize(w, h) => {
                self.size = (w.max(1), h.max(2));
                self.resized = Some(Instant::now());
                self.drawn.clear();
                self.printed.again();
                self.all = true;
                let size = self.size;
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

    fn type_in(&mut self, input: Typed) {
        // Another viewer (CTX.app, another login) may have sized the tab for itself. A tab has one
        // size: that of whoever types.
        let size = self.size;
        if (self.screen.columns, self.screen.lines.len() as u16) != size
            && let Some(c) = &mut self.view
        {
            c.resize(size);
        }
        self.pass(input);
    }

    fn on_key(&mut self, k: KeyEvent) {
        match keys::own(&k, self.term.kitty) {
            Some(keys::Own::Tabs) => self.act(Action::Tabs),
            Some(keys::Own::Previous) => self.act(Action::Previous),
            Some(keys::Own::Next) => self.act(Action::Next),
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

    /// The list's, or a program's that asked for the mouse; else the terminal keeps it.
    fn on_mouse(&mut self, m: MouseEvent) {
        let Some(l) = &mut self.list else {
            if let Some(i) = keys::mouse(&m).filter(|_| self.screen.mouse) {
                self.pass(Typed::Mouse(i));
            }
            return;
        };
        let (x, y) = (m.column as usize, m.row as usize);
        let on = || self.buttons.iter().find(|b| b.0 == y && b.1.contains(&x)).map(|b| b.2.clone());
        match m.kind {
            MouseEventKind::ScrollUp => l.step(&self.tabs, -1),
            MouseEventKind::ScrollDown => l.step(&self.tabs, 1),
            MouseEventKind::Down(MouseButton::Left) => self.press = on(),
            MouseEventKind::Up(MouseButton::Left) => {
                let on = on();
                if let Some(a) = self.press.take().filter(|p| Some(p) == on.as_ref()) {
                    self.act(a);
                }
            }
            _ => return,
        }
        self.all = true;
    }

    fn draw(&mut self) {
        if self.title {
            self.title = false;
            let name = self.info().map_or("ctx", |t| &t.name);
            let note = self.notice.as_ref().map_or("ctrl-] for tabs", |n| &n.0);
            term::write(format!("\x1b]2;{} - {}\x1b\\", ctx::plain(name), ctx::plain(note)).as_bytes());
        }
        if !self.all {
            return;
        }
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let mut out = String::from(BEGIN);
        if let Some(l) = &mut self.list {
            self.term.other_screen(&mut out, true);
            self.drawn.clear();
            self.buttons.clear();
            let notice = self.notice.as_ref().map(|n| &n.0[..]);
            l.draw(&mut out, &self.theme, (width, height), &self.tabs, self.shown, notice, &mut self.buttons);
            out.push_str("\x1b[6 q\x1b[?25h");
        } else {
            if !self.screen.here || self.waits_for_size() {
                return;
            }
            let screen = print::fit(&self.screen.lines, height);
            if self.screen.full_screen {
                self.term.other_screen(&mut out, true);
                print::draw(&mut out, &self.drawn, &screen, width);
                self.drawn = screen;
            } else {
                if let (Some((from, count)), Some(v)) =
                    (self.printed.need(&screen, self.screen.history), &mut self.view)
                {
                    self.printed.asked(v.history(from, count));
                }
                if self.printed.waiting() {
                    return;
                }
                self.drawn.clear();
                self.term.other_screen(&mut out, false);
                self.printed.print(&mut out, &[], screen, width);
            }
            let above = self.screen.lines.len().saturating_sub(height);
            if let Some([x, y]) = self.screen.cursor
                && let Some(y) = (y as usize).checked_sub(above)
                && y < height
            {
                let x = (x as usize).min(width - 1);
                out.push_str(&format!("\x1b[{};{}H\x1b[{} q\x1b[?25h", y + 1, x + 1, self.screen.shape));
            }
        }
        let mouse = match (&self.list, self.screen.mouse) {
            (Some(_), _) => Mouse::Buttons,
            (None, true) => Mouse::All,
            (None, false) => Mouse::Terminals,
        };
        if mouse != self.mouse {
            self.mouse = mouse;
            out.push_str(mouse.modes());
        }
        out.push_str(END);
        term::write(out.as_bytes());
        self.all = false;
    }

    /// After a new size: until it has settled and the tab has it, printing would be for nothing.
    fn waits_for_size(&mut self) -> bool {
        let Some(at) = self.resized else { return false };
        let has = (self.screen.columns, self.screen.lines.len() as u16) == self.size;
        let wait = Duration::from_millis(if has { 100 } else { 500 });
        if at.elapsed() < wait {
            return true;
        }
        self.resized = None;
        false
    }

    fn run(&mut self, events: &Receiver<Event>) -> Result<(), String> {
        loop {
            // Nothing happens between events, except a notice going away and the list's refresh.
            let wait = match (&self.list, &self.notice) {
                _ if self.resized.is_some() => Duration::from_millis(50),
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
                (self.title, self.all) = (true, self.all || self.list.is_some());
            }
            if self.list.is_some() && self.listed.elapsed() > Duration::from_secs(1) {
                self.list_tabs(For::List);
            }
            self.draw();
        }
    }
}

/// Around what's drawn: at once, where the terminal can, and with no cursor meanwhile.
const BEGIN: &str = "\x1b[?2026h\x1b[?25l";
const END: &str = "\x1b[?2026l";

/// Onto the clipboard of the terminal this runs in, however many ssh hops away (OSC 52).
fn copy(text: &str) {
    let mut out = String::new();
    if crossterm::Command::write_ansi(&crossterm::clipboard::CopyToClipboard::to_clipboard_from(text), &mut out).is_ok()
    {
        term::write(out.as_bytes());
    }
}

/// Where the last tab shown is kept, so the next login starts in it.
fn memory() -> Option<PathBuf> {
    let var = |v: &str| std::env::var_os(v).filter(|s| !s.is_empty()).map(PathBuf::from);
    let dir = var("CTX_HOME")
        .or_else(|| var("XDG_STATE_HOME").map(|d| d.join("ctx-tui")))
        .or_else(|| var("HOME").map(|h| h.join(".local/state/ctx-tui")))?;
    Some(dir.join("last-tab"))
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
ctx-tui: the ctx tabs of this machine, in this terminal.

  ctx-tui                 the tab you were last in
  ctx-tui \"Dev server\"    that tab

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
        printed: Printed::default(),
        drawn: Vec::new(),
        resized: None,
        press: None,
        list: None,
        tabs: Vec::new(),
        listing: false,
        listed: Instant::now(),
        notice: None,
        buttons: Vec::new(),
        all: true,
        title: true,
        mouse: Mouse::Terminals,
        opening: true,
        typed: early.into_iter().map(Input::Key).collect(),
        leave: None,
    };
    app.list_tabs(For::Start(name));
    let r = app.run(&rx);
    let bottom = app.printed.bottom();
    term::leave(kitty);
    // What follows goes under the tab's text.
    term::write(format!("\x1b[{};1H{}\x1b[J", bottom.max(1), if bottom > 0 { "\r\n" } else { "" }).as_bytes());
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
