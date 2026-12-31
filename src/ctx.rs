//! The `ctx` command. Everything a button or key does is a `ctx` sentence, run here; only the
//! current tab's screen and keys go through `ctx view` (`view.rs`).

use crate::view::{TabInfo, TabList};
use serde::Deserialize;
use std::path::{Path, PathBuf};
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

#[derive(Deserialize)]
struct OpenedJson {
    tab: Option<u64>,
}

/// A program's text can hold anything, escape sequences too: only what can be shown stays.
pub fn plain(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// `~` for the home folder.
fn short_folder(f: &str) -> String {
    let home = match crate::remote::get() {
        Some(r) => Ok(r.home.clone()),
        None => std::env::var("HOME"),
    };
    match home {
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
    let list: TabList = serde_json::from_str(json).map_err(|e| format!("ctx's list of tabs didn't make sense: {e}"))?;
    // Not the tab this runs in: it would be showing itself.
    let own: Option<u64> =
        std::env::var("CTX_TAB").ok().filter(|_| crate::remote::get().is_none()).and_then(|t| t.parse().ok());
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

/// The `ctx` to run: `CTX_BIN`, else the one installed with this, else the one on the PATH.
pub fn program() -> PathBuf {
    if let Some(p) = std::env::var_os("CTX_BIN").filter(|p| !p.is_empty()) {
        return p.into();
    }
    let beside = std::env::current_exe().ok().map(|p| p.with_file_name("ctx")).filter(|p| p.is_file());
    beside.unwrap_or_else(|| "ctx".into())
}

pub fn no_ctx(program: &Path, e: &std::io::Error) -> String {
    let p = program.display();
    format!("Couldn't run {p}: {e}. ctx-tui needs ctx: https://github.com/Dissipation-AI/ctx")
}

/// Which ctx this works with, as `ctx --version` has it: `(ctx 90c74a4349a6, protocol 15)`.
pub fn version() -> Option<String> {
    let o = Command::new(program()).arg("--version").stdin(Stdio::null()).output().ok()?;
    let said = String::from_utf8_lossy(&o.stdout).trim().to_string();
    said.find(" (ctx ").map(|at| said[at + 1..].to_string())
}

/// This sentence, ready to run: here, or on the machine the tabs are on.
pub fn command(words: &[String]) -> Command {
    match crate::remote::get() {
        Some(r) => crate::remote::ctx(r, words),
        None => {
            let mut c = Command::new(program());
            c.args(words);
            c
        }
    }
}

/// Run one sentence; what it printed, or the reason it gives for not doing it.
fn ctx(words: &[String]) -> Result<String, String> {
    let out = command(words).stdin(Stdio::null()).output().map_err(|e| no_ctx(&program(), &e))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&out.stderr);
    let why = if why.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { why };
    Err(plain(why.trim()))
}

pub fn sentence(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

pub fn list_tabs() -> Result<Vec<Tab>, String> {
    parse_tabs(&ctx(&sentence(&["list", "tabs", "as", "json"]))?)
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
