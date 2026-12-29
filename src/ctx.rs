//! The `ctx` command. Everything a button or key does is a `ctx` sentence, run here; only the
//! current tab's screen and keys go over the socket (`conn.rs`).

use ctx_protocol::TabInfo;
use serde::Deserialize;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub number: u64,
    pub window: u64,
    pub window_name: Option<String>,
    /// How many tabs up the tree it is (`open tab under`).
    pub depth: usize,
    pub name: String,
    /// What it's running, else empty.
    pub running: String,
    /// As shown (`~/code`), and in full.
    pub folder: String,
    pub path: String,
    pub busy: bool,
    pub unread: u64,
}

impl Tab {
    /// Every word typed must be somewhere in what the list shows of the tab.
    pub fn matches(&self, search: &str) -> bool {
        let all = format!(
            "{} {} {} {} {}",
            self.name,
            self.running,
            self.folder,
            self.window_name.as_deref().unwrap_or(""),
            self.number
        )
        .to_lowercase();
        search.to_lowercase().split_whitespace().all(|w| all.contains(w))
    }
}

// The part of `ctx list tabs as json` that's used (ctx's docs/output.md).
#[derive(Deserialize)]
struct ListJson {
    windows: Vec<WindowJson>,
}
#[derive(Deserialize)]
struct WindowJson {
    number: u64,
    name: Option<String>,
    tabs: Vec<TabInfo>,
}
#[derive(Deserialize)]
struct OpenedJson {
    tab: Option<u64>,
}
#[derive(Deserialize)]
struct StatusJson {
    socket: String,
}

/// A program's text can hold anything, escape sequences too: only what can be shown stays.
pub fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// `~` for the home folder.
fn short_folder(f: &str) -> String {
    match std::env::var("HOME") {
        Ok(h) if h.len() > 1 && (f == h || f.starts_with(&format!("{h}/"))) => format!("~{}", &f[h.len()..]),
        _ => f.to_string(),
    }
}

pub fn tab_from(t: &TabInfo, window_name: Option<&str>, depth: usize) -> Tab {
    let some = |s: &Option<String>| s.as_deref().map(plain).filter(|s| !s.trim().is_empty());
    let running = some(&t.running).unwrap_or_default();
    let folder = short_folder(&plain(&t.folder));
    let place = folder.rsplit('/').find(|p| !p.is_empty()).unwrap_or("/").to_string();
    let name = some(&t.name).or_else(|| some(&t.title)).unwrap_or(place);
    Tab {
        number: t.number,
        window: t.window,
        window_name: window_name.map(plain),
        depth,
        name,
        running,
        folder,
        path: t.folder.clone(),
        busy: t.state == "busy",
        unread: t.unread_lines,
    }
}

fn parse_tabs(json: &str) -> Result<Vec<Tab>, String> {
    let list: ListJson =
        serde_json::from_str(json).map_err(|e| format!("ctx's list of tabs didn't make sense: {e}"))?;
    // Not the tab this runs in: it would be showing itself.
    let own: Option<u64> = std::env::var("CTX_TAB").ok().and_then(|t| t.parse().ok());
    let mut out: Vec<Tab> = Vec::new();
    for w in &list.windows {
        for t in &w.tabs {
            // (An older ctx also lists other accounts' tabs. This is for your own server's.)
            if t.owner.is_some() || Some(t.number) == own {
                continue;
            }
            let parent = t.parent.and_then(|p| out.iter().find(|o| o.number == p));
            let depth = parent.map_or(0, |p| p.depth + 1);
            let mut tab = tab_from(t, w.name.as_deref(), depth);
            tab.window = w.number;
            out.push(tab);
        }
    }
    Ok(out)
}

/// Run one sentence; what it printed, or the reason it gives for not doing it.
fn ctx(words: &[String]) -> Result<String, String> {
    let program = std::env::var("CTX_BIN").unwrap_or_else(|_| "ctx".into());
    let out = Command::new(&program).args(words).stdin(Stdio::null()).output().map_err(|e| {
        format!("Couldn't run {program}: {e}. ctx-tui needs ctx: https://github.com/Dissipation-AI/ctx")
    })?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    let why = if why.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { why };
    Err(plain(why.trim()))
}

fn sentence(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

pub fn list_tabs() -> Result<Vec<Tab>, String> {
    parse_tabs(&ctx(&sentence(&["list", "tabs", "as", "json"]))?)
}

/// Where the server listens. (Asking starts it if it isn't running.)
pub fn socket() -> Result<String, String> {
    let s: StatusJson =
        serde_json::from_str(&ctx(&sentence(&["status", "as", "json"]))?).map_err(|e| format!("ctx status: {e}"))?;
    Ok(s.socket)
}

fn open_words(beside: Option<&Tab>, name: Option<&str>) -> Vec<String> {
    let mut s = sentence(&["open", "tab"]);
    if let Some(t) = beside {
        s.extend(["in".into(), "window".into(), t.window.to_string(), "at".into(), t.path.clone()]);
    }
    if let Some(n) = name {
        s.extend(["named".into(), n.into()]);
    }
    s.extend(sentence(&["as", "json"]));
    s
}

/// A new tab, in the same window and folder as `beside`; its number.
pub fn open_tab(beside: Option<&Tab>, name: Option<&str>) -> Result<u64, String> {
    let o: OpenedJson =
        serde_json::from_str(&ctx(&open_words(beside, name))?).map_err(|e| format!("ctx open tab: {e}"))?;
    o.tab.ok_or("ctx didn't say which tab it opened.".into())
}

/// ctx refuses when something is running in the tab, unless `anyway`.
pub fn close_tab(number: u64, anyway: bool) -> Result<(), String> {
    let mut s = sentence(&["close", "tab", &number.to_string()]);
    if anyway {
        s.extend(sentence(&["without", "asking"]));
    }
    ctx(&s).map(|_| ())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn tab(number: u64, name: &str) -> Tab {
        Tab {
            number,
            window: 1,
            window_name: None,
            depth: 0,
            name: name.into(),
            running: String::new(),
            folder: "~/code/site".into(),
            path: "/home/me/code/site".into(),
            busy: false,
            unread: 0,
        }
    }

    #[test]
    fn search_needs_every_word_somewhere() {
        let mut t = tab(7, "Dev server");
        t.running = "npm run dev".into();
        for yes in ["", "dev", "NPM site", "server npm", "7"] {
            assert!(t.matches(yes), "{yes}");
        }
        assert!(!t.matches("dev python"));
    }

    #[test]
    fn a_new_tab_goes_beside_the_current_one() {
        let t = tab(7, "Dev server");
        assert_eq!(
            open_words(Some(&t), Some("Logs")).join(" "),
            "open tab in window 1 at /home/me/code/site named Logs as json"
        );
        assert_eq!(open_words(None, None).join(" "), "open tab as json");
    }

    #[test]
    fn names_cannot_carry_escape_sequences() {
        assert_eq!(plain("a\x1b]0;b\x07"), "a ]0;b ");
    }
}
