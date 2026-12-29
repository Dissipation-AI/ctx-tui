//! Keys, as `ctx press` names them. The server encodes them for whatever the tab's program asked
//! for, so nothing here depends on the program.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers as Mods, MouseButton, MouseEvent, MouseEventKind};
use ctx_protocol::{AppInput, MouseAction, MouseInput};

/// The keys that are ctx-tui's. Every other one is the program's.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Own {
    Tabs,
    Previous,
    Next,
    PageUp,
    PageDown,
}

/// Without the kitty keyboard protocol ctrl-\ ] ^ _ arrive as bytes that crossterm calls
/// ctrl-4 to ctrl-7.
fn control_byte(k: &KeyEvent, kitty: bool) -> Option<u8> {
    match k.code {
        KeyCode::Char(c @ '4'..='7') if !kitty && k.modifiers == Mods::CONTROL => Some(c as u8 - b'4' + 0x1c),
        _ => None,
    }
}

pub fn own(k: &KeyEvent, kitty: bool) -> Option<Own> {
    let m = k.modifiers;
    if control_byte(k, kitty) == Some(0x1d) {
        return Some(Own::Tabs);
    }
    match k.code {
        KeyCode::Char(']') if m == Mods::CONTROL => Some(Own::Tabs),
        KeyCode::PageUp if m == Mods::SHIFT => Some(Own::PageUp),
        KeyCode::PageDown if m == Mods::SHIFT => Some(Own::PageDown),
        // Terminals differ in whether they name the key (`,` with shift) or the character (`<`).
        KeyCode::Char(c) if m.intersects(Mods::CONTROL | Mods::SUPER) && !m.contains(Mods::ALT) => {
            match (c, m.contains(Mods::SHIFT)) {
                ('<', _) | (',', true) => Some(Own::Previous),
                ('>', _) | ('.', true) => Some(Own::Next),
                _ => None,
            }
        }
        _ => None,
    }
}

pub fn input(k: &KeyEvent, kitty: bool) -> Option<AppInput> {
    if let Some(b) = control_byte(k, kitty) {
        return Some(AppInput::Text((b as char).to_string()));
    }
    let m = k.modifiers;
    let mut shift = m.contains(Mods::SHIFT);
    let name = match k.code {
        KeyCode::Char(c) => {
            if !m.intersects(Mods::CONTROL | Mods::ALT | Mods::SUPER) {
                return Some(AppInput::Text(c.to_string()));
            }
            if c.is_uppercase() {
                shift = true;
            }
            // As CTX.app: ctrl-shift-c is ctrl-c.
            if m.contains(Mods::CONTROL) {
                shift = false;
            }
            if c == ' ' { "space".into() } else { c.to_lowercase().to_string() }
        }
        KeyCode::Enter => "enter".into(),
        KeyCode::Esc => "escape".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::BackTab => {
            shift = true;
            "tab".into()
        }
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::Insert => "insert".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::F(n @ 1..=12) => format!("f{n}"),
        _ => return None,
    };
    let mut key = String::new();
    for (on, prefix) in [
        (m.contains(Mods::CONTROL), "ctrl-"),
        (m.contains(Mods::ALT), "alt-"),
        (shift, "shift-"),
        (m.contains(Mods::SUPER), "cmd-"),
    ] {
        if on {
            key.push_str(prefix);
        }
    }
    key.push_str(&name);
    Some(AppInput::Key { key, text: None })
}

pub fn mouse(e: &MouseEvent) -> Option<MouseInput> {
    let n = |b: MouseButton| match b {
        MouseButton::Left => 1,
        MouseButton::Right => 2,
        MouseButton::Middle => 3,
    };
    let (action, button) = match e.kind {
        MouseEventKind::Down(b) => (MouseAction::Press, n(b)),
        MouseEventKind::Up(b) => (MouseAction::Release, n(b)),
        MouseEventKind::Drag(b) => (MouseAction::Motion, n(b)),
        MouseEventKind::Moved => (MouseAction::Motion, 0),
        MouseEventKind::ScrollUp => (MouseAction::Press, 4),
        MouseEventKind::ScrollDown => (MouseAction::Press, 5),
        _ => return None,
    };
    let has = |m| e.modifiers.contains(m);
    Some(MouseInput {
        action,
        button,
        column: e.column,
        row: e.row,
        shift: has(Mods::SHIFT),
        alt: has(Mods::ALT),
        ctrl: has(Mods::CONTROL),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(c: KeyCode, m: Mods) -> KeyEvent {
        KeyEvent::new(c, m)
    }
    fn named(c: KeyCode, m: Mods) -> String {
        match input(&k(c, m), true) {
            Some(AppInput::Key { key, .. }) => key,
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn only_a_few_keys_are_taken() {
        let ctrl = Mods::CONTROL;
        assert_eq!(own(&k(KeyCode::Char('5'), ctrl), false), Some(Own::Tabs));
        assert_eq!(own(&k(KeyCode::Char('5'), ctrl), true), None);
        assert_eq!(own(&k(KeyCode::Char(']'), ctrl), true), Some(Own::Tabs));
        assert_eq!(own(&k(KeyCode::Char('.'), ctrl | Mods::SHIFT), true), Some(Own::Next));
        assert_eq!(own(&k(KeyCode::Char('<'), Mods::SUPER), true), Some(Own::Previous));
        for c in ['.', ',', 'c', 'b', 'a', 'n', 'p'] {
            assert_eq!(own(&k(KeyCode::Char(c), ctrl), true), None, "ctrl-{c}");
        }
        assert_eq!(own(&k(KeyCode::Char('.'), Mods::ALT), true), None);
        assert_eq!(own(&k(KeyCode::Char('>'), Mods::SHIFT), true), None);
    }

    #[test]
    fn keys_are_named_as_ctx_press_names_them() {
        assert_eq!(named(KeyCode::Char('c'), Mods::CONTROL), "ctrl-c");
        assert_eq!(named(KeyCode::Char('F'), Mods::ALT | Mods::SHIFT), "alt-shift-f");
        assert_eq!(named(KeyCode::Enter, Mods::SHIFT), "shift-enter");
        assert_eq!(named(KeyCode::BackTab, Mods::SHIFT), "shift-tab");
        assert_eq!(named(KeyCode::Left, Mods::CONTROL | Mods::ALT), "ctrl-alt-left");
        assert_eq!(input(&k(KeyCode::Char('É'), Mods::SHIFT), true), Some(AppInput::Text("É".into())));
        assert_eq!(input(&k(KeyCode::Char('7'), Mods::CONTROL), false), Some(AppInput::Text("\x1f".into())));
    }
}
