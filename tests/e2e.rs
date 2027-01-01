//! ctx-tui in a real terminal against a real server. ctx is both: ctx-tui runs in a tab of one
//! throwaway server and shows the tabs of another, so `ctx press` is its keyboard and `ctx read`
//! is its screen. Needs an installed ctx, or `CTX_BIN`.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A tab opened by a program is 120 by 40.
const ROWS: usize = 40;

struct Server {
    dir: PathBuf,
    child: Child,
}

impl Server {
    fn start(name: &str) -> Server {
        // Short: a socket's path has a small limit.
        let dir = PathBuf::from(format!("/tmp/ctx-tui-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::write(dir.join("home/.zshrc"), "PS1='%% '\n").unwrap();
        std::fs::write(dir.join("config.toml"), "shell = \"/bin/zsh\"\n").unwrap();
        let mut c = command(&dir);
        let child = c.arg("server").stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("ctx server");
        let s = Server { dir, child };
        wait("the server", || s.dir.join("run/server.sock").exists());
        s
    }

    fn try_ctx(&self, words: &[&str]) -> (bool, String) {
        let o = command(&self.dir).args(words).stdin(Stdio::null()).output().expect("run ctx");
        (o.status.success(), String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned())
    }

    fn ctx(&self, words: &[&str]) -> String {
        let (ok, out) = self.try_ctx(words);
        assert!(ok, "ctx {words:?}: {out}");
        out
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        for _ in 0..5 {
            if std::fs::remove_dir_all(&self.dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn ctx_bin() -> String {
    std::env::var("CTX_BIN").unwrap_or("ctx".into())
}

fn command(dir: &std::path::Path) -> Command {
    let mut c = Command::new(ctx_bin());
    c.env("CTX_HOME", dir).env("HOME", dir.join("home")).env("LANG", "C.UTF-8").current_dir(dir);
    c.env_remove("CTX_TAB").env_remove("CTX_AGENT_NAME");
    c
}

#[track_caller]
fn wait(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(10), "waited 10 seconds for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// ctx-tui, running in the tab "T" of `outer` and showing `inner`'s tabs.
struct Tui {
    outer: Server,
    inner: Server,
}

impl Tui {
    fn new(name: &str) -> Tui {
        Tui { outer: Server::start(&format!("{name}-out")), inner: Server::start(&format!("{name}-in")) }
    }

    fn start(&self) {
        if !self.outer.ctx(&["list", "tabs"]).contains("\"T\"") {
            self.outer.ctx(&["open", "tab", "named", "T"]);
        }
        let run = format!(
            "env -u CTX_TAB CTX_BIN={} CTX_HOME={} {}",
            ctx_bin(),
            self.inner.dir.display(),
            env!("CARGO_BIN_EXE_ctx-tui")
        );
        self.outer.ctx(&["run", "in", "T", &run, "without", "waiting"]);
        self.titled("ctrl-] for tabs");
    }

    fn screen(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.outer.ctx(&["read", "T"]).lines().map(|l| l.trim_end().to_string()).collect();
        lines.resize(ROWS.max(lines.len()), String::new());
        lines
    }

    #[track_caller]
    fn sees(&self, text: &str) {
        let start = Instant::now();
        while !self.screen().iter().any(|l| l.contains(text)) {
            assert!(start.elapsed() < Duration::from_secs(10), "no {text:?} in\n{}", self.screen().join("\n"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The terminal's title, which names the tab.
    #[track_caller]
    fn titled(&self, text: &str) {
        let start = Instant::now();
        while !self.outer.ctx(&["list", "tabs"]).contains(text) {
            assert!(start.elapsed() < Duration::from_secs(10), "no {text:?} in {}", self.outer.ctx(&["list", "tabs"]));
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The terminal has all of the tab in its own scrollback, every line once.
    #[track_caller]
    fn has_all(&self) {
        let read = |s: &Server, tab: &str| -> Vec<String> {
            let all = match tab {
                "T" => s.ctx(&["read", "everything", "in", tab]),
                _ => s.ctx(&["read", "everything", "in", "tab", tab]),
            };
            // ctx keeps what's cleared too, above this line. (The tab has one as well when a program in
            // it cleared, as `clear` does on Linux.)
            let from = all.rfind("saved record]").map_or(0, |i| i + 13);
            let mut l: Vec<String> = all[from..].trim_start().lines().map(|l| l.trim_end().to_string()).collect();
            while l.last().is_some_and(|l| l.is_empty()) {
                l.pop();
            }
            l
        };
        let start = Instant::now();
        loop {
            let (has, tab) = (read(&self.outer, "T"), read(&self.inner, "1"));
            // From where it began: the shell this was started from is above.
            let has = has[has.iter().rposition(|l| *l == tab[0]).unwrap_or(0)..].to_vec();
            if has == tab {
                return;
            }
            if start.elapsed() > Duration::from_secs(8) {
                let at = has.iter().zip(&tab).position(|(a, b)| a != b).unwrap_or(has.len().min(tab.len()));
                let near = |l: &[String]| l[at.saturating_sub(3).min(l.len())..(at + 5).min(l.len())].join("\n");
                panic!(
                    "{} and {} lines, differing at {at}:\n{}\n\nthe tab:\n{}",
                    has.len(),
                    tab.len(),
                    near(&has),
                    near(&tab)
                );
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn press(&self, key: &str) {
        self.outer.ctx(&["press", key, "in", "T"]);
    }

    fn type_in(&self, text: &str) {
        self.outer.ctx(&["type", text, "into", "T"]);
    }

    fn enter(&self, text: &str) {
        if !text.is_empty() {
            self.type_in(text);
        }
        self.press("enter");
    }

    /// A mouse report, as a terminal sends it. Columns and rows from 0.
    fn mouse(&self, button: u8, (x, y): (usize, usize), end: char) {
        self.type_in(&format!("\x1b[<{button};{};{}{end}", x + 1, y + 1));
    }

    #[track_caller]
    fn click(&self, label: &str) {
        let screen = self.screen();
        let hit = |(y, l): (usize, &String)| l.find(label).map(|b| (l[..b].chars().count(), y));
        let at = screen.iter().enumerate().rev().find_map(hit).unwrap_or_else(|| panic!("no {label} to click"));
        self.mouse(0, at, 'M');
        self.mouse(0, at, 'm');
    }

    /// ctx-tui shows tab 1, exactly as the tab's own server has it.
    #[track_caller]
    fn draws(&self, has: &str) {
        self.sees(has);
        let mut both = (Vec::new(), Vec::new());
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let mut inner: Vec<String> =
                self.inner.ctx(&["read", "tab", "1"]).lines().map(|l| l.trim_end().to_string()).collect();
            inner.resize(ROWS, String::new());
            both = (self.screen(), inner);
            if both.0 == both.1 {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("drawn:\n{}\n\nthe tab:\n{}", both.0.join("\n"), both.1.join("\n"));
    }
}

#[test]
fn switching_opening_searching_and_closing() {
    let t = Tui::new("a");
    // Nothing is open: a tab is opened.
    t.start();
    assert_eq!(t.inner.ctx(&["list", "tabs"]).matches("tab ").count(), 1);
    t.enter("echo first-$((40+2))");
    t.draws("first-42");

    // A search that finds nothing names a new tab.
    t.press("ctrl-]");
    t.sees("Search");
    t.type_in("Dev server");
    t.sees("Enter opens a new one named \"Dev server\"");
    t.press("enter");
    t.titled("Dev server - ");
    t.enter("sleep 321");
    t.titled("Dev server - ");
    t.sees("sleep 321");

    // Back and forth. Terminals say ctrl-> in two ways.
    t.press("ctrl->");
    t.draws("first-42");
    t.type_in("\x1b[44;6u");
    t.titled("Dev server - ");
    t.sees("sleep 321");

    // Terminals without those keys: ctrl-], then < or > or an arrow.
    t.press("ctrl-]");
    t.sees("Search");
    t.type_in("<");
    t.draws("first-42");
    t.press("ctrl-]");
    t.sees("Search");
    t.press("right");
    t.titled("Dev server - ");
    t.sees("sleep 321");

    // The list: by search, and with escape back to the same tab.
    t.press("ctrl-]");
    t.sees("Search");
    t.press("escape");
    t.titled("Dev server - ");
    t.sees("sleep 321");
    t.press("ctrl-]");
    t.sees("Search");
    t.press("up");
    t.press("enter");
    t.draws("first-42");
    t.press("ctrl-]");
    t.type_in("321");
    t.press("enter");
    t.titled("Dev server - ");
    t.sees("sleep 321");

    // `ctx show` from elsewhere brings a tab here.
    t.inner.ctx(&["show", "tab", "1"]);
    t.draws("first-42");

    // ctx won't close a tab that's running something; asking again insists.
    t.press("ctrl-]");
    t.type_in("dev");
    t.press("ctrl-x");
    t.sees("Again to close it");
    assert!(t.inner.ctx(&["list", "tabs"]).contains("Dev server"));
    t.press("ctrl-x");
    t.sees("No tab matches");
    assert!(!t.inner.ctx(&["list", "tabs"]).contains("Dev server"));
    t.press("escape");
    t.draws("first-42");

    // Leaving keeps the tabs, and coming back is to the same one.
    t.inner.ctx(&["open", "tab", "named", "Other"]);
    t.press("ctrl-]");
    t.click("Leave");
    t.outer.ctx(&["wait", "until", "T", "is", "idle"]);
    t.start();
    t.draws("first-42");

    // Killed, it leaves a terminal that works, with the tab's text above.
    let me = t.inner.dir.display().to_string();
    let ps = Command::new("ps").args(["-axww", "-o", "pid=,command="]).output().unwrap();
    let ps = String::from_utf8_lossy(&ps.stdout).into_owned();
    let tui = env!("CARGO_BIN_EXE_ctx-tui");
    let of = |pid: &str| Command::new("ps").args(["eww", "-p", pid]).output().map(|o| o.stdout).unwrap();
    let pid = ps
        .lines()
        .filter_map(|l| l.trim().split_once(' '))
        .find(|(pid, c)| c.trim() == tui && String::from_utf8_lossy(&of(pid)).contains(&me))
        .expect("ctx-tui is running")
        .0;
    Command::new("kill").arg(pid).status().unwrap();
    t.outer.ctx(&["wait", "until", "T", "is", "idle"]);
    t.enter("echo shell-$((1+1))");
    t.sees("shell-2");
    t.sees("first-42");
    t.start();
    t.draws("first-42");

    // A shell that ends leads to the list; the last one ends ctx-tui, as a logout does.
    t.enter("exit");
    t.sees("Search");
    t.sees("ended.");
    t.press("enter");
    t.titled("Other - ");
    t.enter("exit");
    t.outer.ctx(&["wait", "until", "T", "is", "idle"]);
    t.enter("echo back-$((1+1))");
    t.sees("back-2");
}

#[test]
fn the_terminal_gets_the_tab_and_programs_their_keys_and_mouse() {
    let t = Tui::new("b");
    t.start();

    // The terminal's own scrollback gets every line, once: with long lines, wide characters, and
    // output that comes faster than it's drawn.
    t.enter("seq 1 300; echo '漢字 é 🎉 end'; printf '\\033[31mred\\033[0m │%s│\\n' ──");
    t.draws("│──│");
    t.has_all();
    t.enter("for i in $(seq 30); do printf 'long %s ' $i $(seq 60); echo; sleep 0.05; done; echo do''ne");
    t.sees("done");
    t.draws("done");
    t.has_all();
    t.enter("seq 1 3000; echo se''qd");
    t.sees("seqd");
    t.has_all();
    // So does what's printed when the tab is brought back.
    t.inner.ctx(&["open", "tab", "named", "Other"]);
    t.inner.ctx(&["show", "Other"]);
    t.titled("Other - ");
    t.enter("echo oth''er");
    t.sees("other");
    t.inner.ctx(&["show", "tab", "1"]);
    t.draws("seqd");
    t.has_all();
    t.press("ctrl-]");
    t.sees("Search");
    t.press("escape");
    t.has_all();
    t.enter("clear; printf '\\033[3J'; echo cle''ared");
    t.draws("cleared");

    // Every byte typed reaches the program; ctrl-] does when pressed twice.
    t.enter("clear; cat -v");
    wait("cat", || t.inner.ctx(&["list", "tabs"]).contains("busy: clear; cat -v"));
    t.type_in("\x02\x01\x1b[A\x1bf\x1b[1;5D\x1b[Z\x1f");
    t.press("ctrl-]");
    t.sees("Search");
    t.press("ctrl-]");
    t.enter("");
    t.sees("^B^A^[[A^[f^[[1;5D^[[Z^_^]");
    t.press("ctrl-c");

    // A program that asks for the mouse gets it, and the line of buttons stays ours.
    t.enter("clear; printf '\\033[?1000h\\033[?1006hmouse-%s\\n' on; cat -v");
    t.sees("mouse-on");
    t.mouse(0, (9, 4), 'M');
    t.mouse(0, (9, 4), 'm');
    t.mouse(64, (9, 4), 'M');
    t.enter("");
    t.sees("^[[<0;10;5M^[[<0;10;5m^[[<64;10;5M");
    t.press("ctrl-]");
    t.sees("Search");
    t.press("escape");
    t.press("ctrl-c");
    t.enter("printf '\\033[?1000l'");

    // A full-screen program is on the other screen, and leaves nothing behind.
    t.enter("clear; seq 1 200 | less");
    t.draws("39");
    t.press("down");
    t.draws("40");
    t.press("q");
    t.enter("echo after-$((1+1))");
    t.draws("after-2");
    t.has_all();
}

/// What ctx-tui says, and that it fails, with this as its ctx.
fn refuses(ctx: &str) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ctx-tui"));
    c.env("CTX_BIN", ctx).env_remove("CTX_TAB").stdin(Stdio::null());
    let o = c.output().unwrap();
    assert!(!o.status.success());
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[test]
fn it_says_so_when_ctx_is_missing_or_too_old() {
    let said = refuses("/nowhere/ctx");
    assert!(said.contains("ctx-tui needs ctx: https://"), "{said}");
    // One without `ctx view` ends at once, as this does.
    let said = refuses("/usr/bin/false");
    assert!(said.contains("/usr/bin/false is too old for this ctx-tui: `sudo ctx update`"), "{said}");
}
