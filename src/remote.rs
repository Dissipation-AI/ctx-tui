//! `ctx-tui on HOST`: the tabs of another machine, with the screen, mouse and clipboard of this one.
//! Everything ctx-tui does is a `ctx` command, so there it's the same commands through ssh, over one
//! connection. That's how copying works in terminals that take nothing from programs (Terminal.app).

use std::process::{Command, Stdio};
use std::sync::OnceLock;

pub struct Remote {
    pub host: String,
    /// The home folder there.
    pub home: String,
}

static REMOTE: OnceLock<Remote> = OnceLock::new();

/// The machine the tabs are on, when it isn't this one.
pub fn get() -> Option<&'static Remote> {
    REMOTE.get()
}

/// Log in, before the screen changes: ssh may have something to ask. The connection is shared by
/// what follows, and closes itself a minute after the last of it.
pub fn connect(host: &str) -> Result<(), String> {
    if host.is_empty() || host.starts_with('-') {
        return Err(format!("{host:?} isn't a machine's name."));
    }
    let out = ssh()
        .args(["-o", "ControlPersist=60", host, "echo \"home=$HOME\""])
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("Couldn't run ssh: {e}"))?;
    let said = String::from_utf8_lossy(&out.stdout);
    // (Its shell's startup files may print too.)
    let home = said.lines().rev().find_map(|l| l.strip_prefix("home="));
    let Some(home) = home.filter(|_| out.status.success()) else { return Err(format!("Couldn't log in to {host}.")) };
    let _ = REMOTE.set(Remote { host: host.into(), home: home.into() });
    Ok(())
}

fn ssh() -> Command {
    let mut c = Command::new("ssh");
    // In ~/.ssh, which is private and short: a socket's path has a small limit.
    let at = std::env::var("HOME").unwrap_or_default() + "/.ssh/ctx-tui-%C";
    // A lost line is noticed in 20 seconds.
    c.args(["-T", "-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=4", "-o", "ConnectTimeout=15"]);
    c.args(["-o", "ControlMaster=auto", "-o"]).arg(format!("ControlPath={at}"));
    c
}

/// `ctx` with these words, there.
pub fn ctx(r: &Remote, words: &[String]) -> Command {
    let mut c = ssh();
    // A Mac's sshd leaves /usr/local/bin out of the PATH.
    let mut line = String::from("PATH=$PATH:/usr/local/bin ctx");
    for w in words {
        line.push(' ');
        line.push_str(&quoted(w));
    }
    // No questions now: the screen is in use.
    c.args(["-o", "BatchMode=yes", &r.host]).arg(line);
    c
}

/// As one word for a shell.
fn quoted(w: &str) -> String {
    format!("'{}'", w.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_stay_words_in_the_other_shell() {
        for w in ["Dev server", "it's; rm -rf $HOME `x` \"\\\n", "", "-x"] {
            let o = Command::new("sh").arg("-c").arg(format!("printf %s {}", quoted(w))).output();
            assert_eq!(String::from_utf8(o.unwrap().stdout).unwrap(), w);
        }
        assert!(connect("-oProxyCommand=x").is_err());
    }
}
