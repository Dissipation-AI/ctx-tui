//! `ctx view as json`: the tab's drawn rows come in as lines of JSON, and keys, mouse and size go
//! out (ctx's docs/view.md). ctx's server is the terminal emulator, so there's none here.

use crate::Event;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::SyncSender;

/// The version of the format this reads.
const FORMAT: u32 = 1;

/// What a line from ctx says.
#[derive(Debug)]
pub enum Said {
    Tabs(TabList),
    Screen(ScreenUpdate),
    Reply(Reply),
    /// A tab to bring to the front.
    Show(u64),
    Clipboard(Clipboard),
}

/// A line from ctx has one of these. Kinds not named here, now or later, are passed over.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Line {
    hello: Option<Hello>,
    tabs: Option<TabList>,
    screen: Option<ScreenUpdate>,
    reply: Option<Reply>,
    show: Option<Show>,
    clipboard: Option<Clipboard>,
    ended: Option<Ended>,
}

impl Line {
    fn said(self) -> Option<Said> {
        let screen = self.screen.map(Said::Screen);
        screen
            .or(self.tabs.map(Said::Tabs))
            .or(self.reply.map(Said::Reply))
            .or(self.show.map(|s| Said::Show(s.tab)))
            .or(self.clipboard.map(Said::Clipboard))
    }
}

#[derive(Deserialize)]
struct Show {
    tab: u64,
}

#[derive(Deserialize, Debug)]
pub struct Clipboard {
    pub tab: u64,
    pub text: String,
}

#[derive(Deserialize)]
struct Ended {
    message: String,
}

#[derive(Deserialize)]
struct Hello {
    format: u32,
}

#[derive(Deserialize, Debug)]
pub struct Reply {
    pub id: Option<u64>,
    pub ok: Option<Answer>,
}

/// Lines of scrollback are the only answer that's used.
#[derive(Deserialize, Debug)]
#[serde(untagged)]
pub enum Answer {
    Lines(HistoryLines),
    Done {},
}

#[derive(Deserialize, Debug)]
pub struct TabList {
    pub windows: Vec<WindowInfo>,
}

#[derive(Deserialize, Debug)]
pub struct WindowInfo {
    pub number: u64,
    pub name: Option<String>,
    pub tabs: Vec<TabInfo>,
}

#[derive(Deserialize, Debug)]
pub struct TabInfo {
    pub number: u64,
    pub name: Option<String>,
    pub folder: String,
    pub window: u64,
    pub owner: Option<String>,
    pub title: Option<String>,
    pub state: String,
    pub running: Option<String>,
    pub unread_lines: u64,
    pub parent: Option<u64>,
}

#[derive(Deserialize, Debug)]
pub struct ScreenUpdate {
    pub tab: u64,
    pub columns: u16,
    pub rows: u16,
    pub changed: Vec<RowUpdate>,
    pub cursor: Option<[u16; 2]>,
    pub cursor_visible: bool,
    pub cursor_shape: String,
    pub cursor_blink: bool,
    pub full_screen: bool,
    pub mouse_tracking: bool,
    pub history_first: u64,
    pub history_end: u64,
}

#[derive(Deserialize, Debug)]
pub struct RowUpdate {
    pub row: u16,
    pub runs: Vec<Run>,
    #[serde(default)]
    pub wraps: bool,
}

#[derive(Deserialize, Debug)]
pub struct HistoryLines {
    pub first: u64,
    pub from: u64,
    pub lines: Vec<HistoryLine>,
}

#[derive(Deserialize, Debug)]
pub struct HistoryLine {
    pub runs: Vec<Run>,
}

/// Text in one style.
#[derive(Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub text: String,
    /// Where each cell's text starts, and how many columns it takes. Empty: a cell a character.
    #[serde(default)]
    pub cells: Vec<[u16; 2]>,
    #[serde(flatten)]
    pub style: Style,
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Style {
    pub foreground: Option<[u8; 3]>,
    pub background: Option<[u8; 3]>,
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub underline: bool,
    pub inverse: bool,
    pub strikethrough: bool,
    pub invisible: bool,
    pub blink: bool,
    pub wide: bool,
}

/// The colours to draw the tab in.
#[derive(Clone, Debug)]
pub struct Look {
    pub palette: Vec<[u8; 3]>,
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub dark: bool,
}

/// What the person does in a tab.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key(String),
    Text(String),
    Paste(String),
    Focus(bool),
    Mouse(Mouse),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mouse {
    /// `press`, `release` or `motion`.
    pub action: &'static str,
    pub button: u8,
    pub column: u16,
    pub row: u16,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

pub struct View {
    child: Child,
    to: ChildStdin,
    pub tab: u64,
    next_id: u64,
}

impl View {
    /// Start one, and wait until it says hello or why it can't. `serial` marks its events, so that
    /// ones of an earlier view still queued can be told.
    pub fn open(serial: u64, events: &SyncSender<Event>) -> Result<View, String> {
        let program = crate::ctx::program();
        let mut child = crate::ctx::command(&crate::ctx::sentence(&["view", "as", "json"]))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| crate::ctx::no_ctx(&program, &e))?;
        let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else { unreachable!("both are piped") };
        let mut from = BufReader::with_capacity(64 * 1024, from);
        let v = View { child, to, tab: 0, next_id: 0 };
        match next(&mut from) {
            Ok(Some(Line { hello: Some(Hello { format }), .. })) if format == FORMAT => {}
            Ok(Some(Line { hello: Some(Hello { format }), .. })) => {
                return Err(format!("ctx writes format {format} for viewers and ctx-tui reads {FORMAT}: {UPDATE}"));
            }
            Ok(Some(Line { ended: Some(e), .. })) => return Err(e.message),
            _ => {
                return Err(match crate::remote::get() {
                    Some(r) => format!("ctx on {} is missing or too old for this ctx-tui: {UPDATE}", r.host),
                    None => format!("{} is too old for this ctx-tui: {UPDATE}", program.display()),
                });
            }
        }
        let tx = events.clone();
        std::thread::spawn(move || {
            let why = loop {
                match next(&mut from) {
                    Ok(Some(Line { ended: Some(e), .. })) => break e.message,
                    Ok(Some(l)) => {
                        if let Some(m) = l.said()
                            && tx.send(Event::Server(serial, m)).is_err()
                        {
                            return;
                        }
                    }
                    Ok(None) => break "The ctx server stopped.".to_string(),
                    Err(e) => break format!("Lost the ctx server: {e}"),
                }
            };
            let _ = tx.send(Event::Down(serial, why));
        });
        Ok(v)
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Show this tab, and no other. The number its reply will carry: a list of tabs from after
    /// this comes just before it.
    pub fn show(&mut self, tab: u64, look: Option<&Look>, size: (u16, u16)) -> u64 {
        self.tab = tab;
        if let Some(l) = look {
            self.tell(json!({ "look": {
                "tab": tab, "palette": l.palette, "foreground": l.foreground, "background": l.background,
                "cursor": l.foreground, "dark": l.dark,
            } }));
        }
        // Sized first, so the first full screen is already the right one.
        self.resize(size);
        let id = self.id();
        self.tell(json!({ "id": id, "watch": { "tabs": [tab] } }));
        self.input(Input::Focus(true));
        id
    }

    /// (When this fails the reading thread notices too, and says that ctx is gone.)
    fn tell(&mut self, line: Value) {
        let _ = self.to.write_all(format!("{line}\n").as_bytes());
    }

    pub fn input(&mut self, i: Input) {
        let tab = self.tab;
        self.tell(match i {
            Input::Key(key) => json!({ "key": { "tab": tab, "key": key } }),
            Input::Text(text) => json!({ "text": { "tab": tab, "text": text } }),
            Input::Paste(text) => json!({ "paste": { "tab": tab, "text": text } }),
            Input::Focus(on) => json!({ "focus": { "tab": tab, "focused": on } }),
            Input::Mouse(m) => json!({ "mouse": {
                "tab": tab, "action": m.action, "button": m.button, "column": m.column, "row": m.row,
                "shift": m.shift, "alt": m.alt, "ctrl": m.ctrl,
            } }),
        });
    }

    pub fn resize(&mut self, (columns, rows): (u16, u16)) {
        self.tell(json!({ "size": { "tab": self.tab, "columns": columns, "rows": rows } }));
    }

    /// Ask for lines above the screen; the number the reply will carry.
    pub fn history(&mut self, from: u64, count: u32) -> u64 {
        let id = self.id();
        self.tell(json!({ "id": id, "history": { "tab": self.tab, "from": from, "count": count } }));
        id
    }
}

const UPDATE: &str = "`sudo ctx update` puts them on versions that work together.";

fn next(from: &mut impl BufRead) -> Result<Option<Line>, String> {
    let mut line = Vec::new();
    match from.read_until(b'\n', &mut line) {
        Ok(0) => Ok(None),
        Ok(_) => serde_json::from_slice(&line).map(Some).map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    }
}

impl Drop for View {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_read_as_ctx_documents_them() {
        let read = |s: &str| serde_json::from_str::<Line>(s).unwrap().said();
        let Some(Said::Screen(u)) = read(
            r#"{"screen": {"tab": 3, "columns": 80, "rows": 24, "changed": [{"row": 0, "runs": [
                {"text": "é", "foreground": [205, 49, 49], "bold": true, "cells": [[0, 1]]}, {"text": "x"}]}],
                "cursor": [2, 0], "cursor_visible": true, "cursor_shape": "block", "cursor_blink": false,
                "title": null, "full_screen": false, "foreground": [0, 0, 0], "background": [255, 255, 255],
                "mouse_tracking": false, "at_prompt": true, "password_input": false, "history_first": 0,
                "history_end": 120, "something_new": 1}}"#,
        ) else {
            panic!()
        };
        let run = &u.changed[0].runs[0];
        assert!(run.style.bold && !run.style.faint && run.style.foreground == Some([205, 49, 49]));
        assert_eq!((run.cells.len(), &u.changed[0].runs[1]), (1, &Run { text: "x".into(), ..Run::default() }));
        assert!(read(r#"{"weather": {"sunny": true}}"#).is_none());
        assert!(matches!(
            read(r#"{"reply": {"id": 4, "error": {"error": "failed", "message": "no"}}}"#),
            Some(Said::Reply(Reply { id: Some(4), ok: None }))
        ));
    }
}
