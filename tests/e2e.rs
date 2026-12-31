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
        self.start_with("");
    }

    /// With a pbcopy that keeps the text, and an ssh that logs in to `inner`'s machine: this one.
    fn start_with(&self, words: &str) {
        let (bin, inner) = (self.outer.dir.join("bin"), self.inner.dir.display());
        if !bin.exists() {
            std::fs::create_dir(&bin).unwrap();
            let real = Command::new("sh").args(["-c", "command -v \"$0\"", &ctx_bin()]).output().unwrap();
            let real = String::from_utf8(real.stdout).unwrap();
            let copied = self.outer.dir.join("copied");
            for (name, does) in [
                ("pbcopy", format!("cat >{}", copied.display())),
                (
                    "ssh",
                    format!(
                        "echo \"$@\" >>{}/ssh.log\nfor w; do :; done\nCTX_HOME={inner} HOME={inner}/home PATH={}:$PATH exec sh -c \"$w\"",
                        self.outer.dir.display(),
                        bin.display()
                    ),
                ),
                ("ctx", format!("exec {} \"$@\"", real.trim())),
            ] {
                std::fs::write(bin.join(name), format!("#!/bin/sh\n{does}\n")).unwrap();
                std::fs::set_permissions(bin.join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            }
        }
        if !self.outer.ctx(&["list", "tabs"]).contains("\"T\"") {
            self.outer.ctx(&["open", "tab", "named", "T"]);
        }
        let run = format!(
            "env -u CTX_TAB -u SSH_CONNECTION PATH={}:$PATH CTX_BIN={} CTX_HOME={} {} {words}",
            bin.display(),
            // Over ssh nothing here needs a ctx, or knows where the other machine keeps its own.
            if words.starts_with("on ") { "/none".into() } else { ctx_bin() },
            if words.starts_with("on ") { self.outer.dir.join("tui").display().to_string() } else { inner.to_string() },
            env!("CARGO_BIN_EXE_ctx-tui")
        );
        self.outer.ctx(&["run", "in", "T", &run, "without", "waiting"]);
        self.sees("Tabs ctrl-]");
    }

    fn copied(&self) -> String {
        std::fs::read_to_string(self.outer.dir.join("copied")).unwrap()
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
            inner.resize(ROWS - 1, String::new());
            both = (self.screen()[..ROWS - 1].to_vec(), inner);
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
    t.sees("Dev server  /");
    t.enter("sleep 321");
    t.sees("Dev server  sleep 321");

    // Back and forth, by key and by button. Terminals say ctrl-> in two ways.
    t.press("ctrl->");
    t.draws("first-42");
    t.type_in("\x1b[44;6u");
    t.sees("Dev server  sleep 321");
    t.click("‹");
    t.draws("first-42");
    t.click("›");
    t.sees("Dev server  sleep 321");

    // Terminals without those keys: ctrl-], then < or > or an arrow.
    t.press("ctrl-]");
    t.sees("Search");
    t.type_in("<");
    t.draws("first-42");
    t.press("ctrl-]");
    t.sees("Search");
    t.press("right");
    t.sees("Dev server  sleep 321");

    // The list: by search, and by clicking.
    t.click("Tabs");
    t.sees("Search");
    t.press("escape");
    t.sees("Dev server  sleep 321");
    t.press("ctrl-]");
    t.sees("Search");
    t.press("up");
    t.press("enter");
    t.draws("first-42");
    t.press("ctrl-]");
    t.type_in("321");
    t.press("enter");
    t.sees("Dev server  sleep 321");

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

    // Killed, it leaves the terminal as it was: the shell's screen is back.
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
    t.sees("% env -u");
    t.start();
    t.draws("first-42");

    // A shell that ends leads to the list; the last one ends ctx-tui, as a logout does.
    t.enter("exit");
    t.sees("Search");
    t.sees("ended.");
    t.press("enter");
    t.sees("Other  /");
    t.enter("exit");
    t.outer.ctx(&["wait", "until", "T", "is", "idle"]);
    t.enter("echo back-$((1+1))");
    t.sees("back-2");
}

#[test]
fn programs_get_their_keys_and_mouse_and_text_can_be_copied() {
    let t = Tui::new("b");
    t.start();

    // Scrolling up with nothing above doesn't stop the tab from being shown.
    t.enter("clear; printf '\\033[3J'; echo no''thing");
    t.sees("nothing");
    t.mouse(64, (5, 5), 'M');
    t.inner.ctx(&["run", "in", "tab", "1", "echo still li''ve"]);
    t.sees("still live");

    // Scrollback, wide characters and colours: what's drawn is what the tab has.
    t.enter("clear; seq 1 300; echo '漢字 é 🎉 end'; printf '\\033[31mred\\033[0m │%s│\\n' ──");
    t.draws("│──│");
    t.mouse(64, (5, 5), 'M');
    t.sees("3 lines up");
    t.type_in("\x1b[5;2~\x1b[5;2~");
    t.sees("79 lines up");
    t.sees("200");
    // Output that comes meanwhile doesn't move what's being read.
    t.inner.ctx(&["run", "in", "tab", "1", "echo moved"]);
    t.sees("79 lines up");
    t.type_in("x");
    t.draws("% x");
    t.press("backspace");

    // Dragging copies, across lines.
    t.enter("clear; echo alpha beta; echo gamma");
    t.draws("gamma");
    let y = t.screen().iter().position(|l| l == "alpha beta").unwrap();
    t.mouse(0, (6, y), 'M');
    t.mouse(32, (2, y + 1), 'M');
    t.mouse(0, (2, y + 1), 'm');
    t.sees("Copied 8 characters.");
    if cfg!(target_os = "macos") {
        assert_eq!(t.copied(), "beta\ngam");
    }

    // Every byte typed reaches the program; ctrl-] does when pressed twice.
    t.enter("clear; cat -v");
    t.sees("cat -v");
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
    t.click("Tabs");
    t.sees("Search");
    t.press("escape");
    t.press("ctrl-c");
    t.enter("printf '\\033[?1000l'");

    // A full-screen program without the mouse: the wheel moves it, and it gives the screen back.
    t.enter("clear; seq 1 200 | less");
    t.draws("38");
    t.mouse(65, (5, 5), 'M');
    t.draws("41");
    t.press("q");
    t.enter("echo after-$((1+1))");
    t.draws("after-2");
}

#[test]
fn another_machines_tabs_are_shown_and_copied_from_here() {
    let t = Tui::new("c");
    t.start_with("on box");
    t.enter("clear; echo 'it'\\''s é here'");
    t.draws("it's é here");
    if cfg!(target_os = "macos") {
        let y = t.screen().iter().position(|l| l == "it's é here").unwrap();
        t.mouse(0, (0, y), 'M');
        t.mouse(32, (10, y), 'M');
        t.mouse(0, (10, y), 'm');
        t.sees("Copied 11 characters.");
        assert_eq!(t.copied(), "it's é here");
        // What a program there copies comes here too.
        t.enter("clear; printf '\\033]52;c;ZnJvbSBpdA==\\a'; echo so''nt");
        t.sees("sont");
        wait("the program's text", || t.copied() == "from it");
    }
    // A name with a space gets there whole.
    t.press("ctrl-]");
    t.sees("Search");
    t.enter("Dev server");
    wait("the tab", || t.inner.ctx(&["list", "tabs"]).contains("Dev server"));
    let log = std::fs::read_to_string(t.outer.dir.join("ssh.log")).unwrap();
    assert!(log.lines().all(|l| l.contains(" box ")), "{log}");
    assert!(log.lines().skip(1).all(|l| l.contains("BatchMode=yes")), "{log}");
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
