//! The terminal ctx-tui runs in: its modes, and what it says about itself.

use crate::view::Look;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers as Mods};
use std::io::Write;
use std::time::{Duration, Instant};

pub struct Term {
    /// It speaks the kitty keyboard protocol, so ctrl-< and shift-enter exist.
    pub kitty: bool,
    /// It's known to take text for the clipboard, so ctx-tui can have the mouse and copy what's
    /// dragged over. Any other (Terminal.app) keeps its mouse, and selects and copies by itself.
    pub copies: bool,
    /// Its colours, when it says: tabs are drawn with them.
    pub look: Option<Look>,
    /// What was typed before it had answered, such as while ssh was still connecting.
    pub early: Vec<KeyEvent>,
}

/// Alternate screen, no wrapping, mouse reports as SGR once there are any, bracketed paste, focus.
const ENTER: &str = "\x1b[?1049h\x1b[?7l\x1b[?1006h\x1b[?2004h\x1b[?1004h";
const LEAVE: &str =
    "\x1b[?2026l\x1b[?1004l\x1b[?2004l\x1b[?1003l\x1b[?1002l\x1b[?1006l\x1b[?7h\x1b[0 q\x1b[0m\x1b[?25h";

pub fn write(bytes: &[u8]) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

/// Which mouse reports are asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    /// None: the terminal selects text itself.
    Terminals,
    /// Buttons, wheel and dragging.
    Buttons,
    /// Every movement too.
    All,
}

impl Mouse {
    pub fn modes(self) -> &'static str {
        // Turning 1003 off turns all mouse reports off in some terminals.
        match self {
            Mouse::Terminals => "\x1b[?1003l\x1b[?1002l",
            Mouse::Buttons => "\x1b[?1003l\x1b[?1002h",
            Mouse::All => "\x1b[?1003h",
        }
    }
}

impl Term {
    /// Who has the mouse: `list` when the list of tabs is open, `program` when the tab's program
    /// asks for it, `scrolled` when what's shown is above that.
    pub fn mouse(&self, list: bool, program: bool, scrolled: bool) -> Mouse {
        match (list, program) {
            (false, true) if self.copies || !scrolled => Mouse::All,
            (false, _) if !self.copies => Mouse::Terminals,
            _ => Mouse::Buttons,
        }
    }

    pub fn enter() -> std::io::Result<Term> {
        crossterm::terminal::enable_raw_mode()?;
        let answers = ask();
        let kitty = find(&answers, "\x1b[?", "u").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        write(ENTER.as_bytes());
        if kitty {
            write(b"\x1b[>1u");
        }
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |p| {
            leave(kitty);
            hook(p);
        }));
        Ok(Term { kitty, copies: copies(&answers, kitty), look: look(&answers), early: typed(&answers) })
    }
}

pub fn leave(kitty: bool) {
    if kitty {
        write(b"\x1b[<u");
    }
    write(LEAVE.as_bytes());
    write(b"\x1b[?1049l");
    let _ = crossterm::terminal::disable_raw_mode();
}

/// Ask for its colours and keyboard protocol. Every terminal answers the last question (what it
/// is), so there's no waiting for ones it doesn't know; the limit is for a very slow line.
fn ask() -> String {
    let mut q = String::from("\x1b]10;?\x1b\\\x1b]11;?\x1b\\");
    for i in 0..16 {
        q.push_str(&format!("\x1b]4;{i};?\x1b\\"));
    }
    q.push_str("\x1b[?u\x1b[c");
    write(q.as_bytes());
    let (mut got, mut buf) = (Vec::new(), [0u8; 1024]);
    let end = Instant::now() + Duration::from_secs(3);
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut p, 1, left.as_millis() as i32) } <= 0 {
            break;
        }
        // SAFETY: buf is valid for its length. (Not std's stdin, which would buffer ahead.)
        let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
        if n <= 0 {
            break;
        }
        got.extend_from_slice(&buf[..n as usize]);
        if find(&String::from_utf8_lossy(&got), "\x1b[?", "c").is_some() {
            break;
        }
    }
    String::from_utf8_lossy(&got).into_owned()
}

/// Nothing answers a copy (OSC 52), so go by what the terminal is: a 52 in what it says it can do,
/// or the kitty keyboard protocol, whose terminals all have it.
fn copies(answers: &str, kitty: bool) -> bool {
    kitty || find(answers, "\x1b[?", "c").is_some_and(|n| n.split(';').skip(1).any(|p| p == "52"))
}

/// What's between `start` and `end` in an answer (parameters only, so not across answers).
fn find<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    s.match_indices(start).find_map(|(i, _)| {
        let rest = &s[i + start.len()..];
        let n = rest.find(|c: char| !c.is_ascii_digit() && c != ';')?;
        rest[n..].starts_with(end).then_some(&rest[..n])
    })
}

/// The keys among the answers. Ones that are sequences themselves (arrows) are dropped with the answers.
fn typed(answers: &str) -> Vec<KeyEvent> {
    let (mut keys, mut chars) = (Vec::new(), answers.chars());
    while let Some(c) = chars.next() {
        let (code, mods) = match c {
            '\x1b' => {
                match chars.next() {
                    Some('[') => drop(chars.find(|c| ('@'..='~').contains(c))),
                    // Ends with BEL or ESC \.
                    Some(']') if chars.find(|c| matches!(c, '\x07' | '\x1b')) == Some('\x1b') => drop(chars.next()),
                    Some('O') => drop(chars.next()),
                    _ => {}
                }
                continue;
            }
            '\r' | '\n' => (KeyCode::Enter, Mods::NONE),
            '\t' => (KeyCode::Tab, Mods::NONE),
            '\x7f' => (KeyCode::Backspace, Mods::NONE),
            '\x01'..='\x1a' => (KeyCode::Char((c as u8 - 1 + b'a') as char), Mods::CONTROL),
            c if c.is_control() => continue,
            c => (KeyCode::Char(c), Mods::NONE),
        };
        keys.push(KeyEvent::new(code, mods));
    }
    keys
}

/// `rgb:ffff/8080/00` → its colour.
fn color(s: &str, which: &str) -> Option<[u8; 3]> {
    let at = s.find(&format!("\x1b]{which};rgb:"))? + which.len() + 7;
    let end = s[at..].find(['\x1b', '\x07'])? + at;
    let mut parts = s[at..end].split('/').map(|h| {
        let v = u32::from_str_radix(h, 16).ok()?;
        let max = (1u32 << (4 * h.len().min(4))) - 1;
        Some((v * 255 / max) as u8)
    });
    Some([parts.next()??, parts.next()??, parts.next()??])
}

/// What a colour is when the terminal won't say: xterm's sixteen.
const ANSI: [[u8; 3]; 16] = [
    [0, 0, 0],
    [153, 0, 0],
    [0, 166, 0],
    [153, 153, 0],
    [0, 0, 178],
    [178, 0, 178],
    [0, 166, 178],
    [191, 191, 191],
    [102, 102, 102],
    [229, 0, 0],
    [0, 217, 0],
    [229, 229, 0],
    [0, 0, 255],
    [229, 0, 229],
    [0, 229, 229],
    [229, 229, 229],
];

fn look(answers: &str) -> Option<Look> {
    let (foreground, background) = (color(answers, "10")?, color(answers, "11")?);
    let palette = (0..16).map(|i| color(answers, &format!("4;{i}")).unwrap_or(ANSI[i])).collect();
    let light = |c: [u8; 3]| c[0] as u32 * 3 + c[1] as u32 * 6 + c[2] as u32;
    Some(Look { palette, foreground, background, dark: light(background) < light(foreground) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_understood() {
        let a = "\x1b]10;rgb:ffff/ffff/ffff\x1b\\\x1b]11;rgb:1e1e/20/0000\x07\x1b]4;1;rgb:ff/00/00\x1b\\\x1b[?0u\x1b[?62;22c";
        let l = look(a).unwrap();
        assert_eq!((l.foreground, l.background, l.palette[1]), ([255; 3], [30, 32, 0], [255, 0, 0]));
        assert!(l.dark);
        assert_eq!(find(a, "\x1b[?", "u"), Some("0"));
        assert_eq!(find(a, "\x1b[?", "c"), Some("62;22"));
        assert!(look("\x1b[?1;2c").is_none());
        // Terminal.app says the first; the second has a clipboard.
        assert!(!copies("\x1b[?1;2c", false));
        assert!(copies("\x1b[?62;22;52c", false));
        assert!(copies("\x1b[?0u\x1b[?62;22c", true));
    }

    #[test]
    fn a_terminal_that_copies_by_itself_keeps_its_mouse() {
        let term = |copies| Term { kitty: copies, copies, look: None, early: Vec::new() };
        let (own, takes) = (term(false), term(true));
        assert_eq!(own.mouse(false, false, false), Mouse::Terminals);
        assert_eq!(own.mouse(false, true, true), Mouse::Terminals);
        // The list, and a program that asks (as without ctx-tui).
        assert_eq!(own.mouse(true, true, false), Mouse::Buttons);
        assert_eq!(own.mouse(false, true, false), Mouse::All);
        assert_eq!(takes.mouse(false, false, false), Mouse::Buttons);
        assert_eq!(takes.mouse(false, true, true), Mouse::All);
    }

    #[test]
    fn whats_typed_among_the_answers_is_kept() {
        let a = "ls\n\x1b]10;rgb:ff/ff/ff\x1b\\é\x1b]4;1;rgb:ff/00/00\x07\x1b[A\x03\x1b[?0u\x1b[?62;22cx\x1b]11;rg";
        let key = |c| KeyEvent::new(c, Mods::NONE);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), Mods::CONTROL);
        let c = |c| key(KeyCode::Char(c));
        assert_eq!(typed(a), [c('l'), c('s'), key(KeyCode::Enter), c('é'), ctrl_c, c('x')]);
    }
}
