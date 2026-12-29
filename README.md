# ctx-tui

[ctx](https://github.com/Dissipation-AI/ctx) in a terminal, for machines you reach over ssh. One tab fills the screen, with a line of buttons under it. The tabs belong to the ctx server, so they keep running when the connection drops, and the next login is back in the tab you were in.

```
 ‹ ctrl-<  › ctrl->  Dev server  npm run dev  ~/code/site                  New  Tabs ctrl-]
```

It is to a headless machine what CTX.app is to a Mac: only a viewer. There are no panes, no modes and nothing to configure.

## Using it

One key to know: **ctrl-]** opens the list of tabs. Everything else is written on the screen, and can be clicked.

| | |
|---|---|
| ctrl-] | the list of tabs: type to search names, commands and folders, enter to open one |
| ctrl-< and ctrl-> | the previous and next tab (cmd works too, where the terminal passes it on) |
| wheel, shift-pageup, shift-pagedown | scroll back; typing returns to the end |
| drag | copy, to the clipboard of the computer you're sitting at |

In the list, enter on a search that finds nothing opens a new tab with that name. ctrl-n opens a tab beside the selected one, ctrl-x closes the selected one, ctrl-c leaves. Every other key goes to the program in the tab, and so does the mouse when the program asks for it (Claude Code's full-screen mode, vim, btop). Pressing ctrl-] twice sends the program a ctrl-].

ctrl-< and ctrl-> exist only in terminals with the [kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) (Ghostty, kitty, WezTerm, iTerm2 and others). In the rest, use the buttons or the list; the line shows the keys only when they work. Copying needs a terminal that accepts OSC 52. Without it, hold shift (fn in Terminal.app) while dragging to use the terminal's own selection.

`ctx show "Dev server"`, typed anywhere on the machine, brings that tab up here. A tab has one size, so when two logins show the same tab it takes the size of whoever types.

## Installing

Needs Rust 1.99 and an installed ctx of the same protocol version (`ctx-tui --version`, `ctx status`):

```sh
cargo install --locked --git https://github.com/Dissipation-AI/ctx-tui
```

Each [CI run](https://github.com/Dissipation-AI/ctx-tui/actions) on main also keeps an x86-64 Linux build.

### At login

To start in ctx on every ssh login, put this at the end of `~/.bashrc` or `~/.zshrc` on that machine:

```sh
if [[ $- == *i* && -n $SSH_TTY && -z $CTX_TAB ]] && command -v ctx-tui >/dev/null; then
    ctx-tui && exit
fi
```

Leaving ctx-tui, or ending the last tab's shell, then logs out. If ctx-tui fails, you get the ordinary shell. scp, sftp and `ssh host command` are not affected.

## How it works

Each button and key runs a `ctx` sentence: `ctx list tabs`, `ctx open tab in window 1 at ~/code/site`, `ctx close tab 4`. The tab's screen comes over the ctx server's socket as rows already drawn, as it does for CTX.app, and keys go back by name. The server is the terminal emulator, so ctx-tui doesn't contain one, which keeps it to about 3 MB of memory.

It is Rust, with crossterm for reading keys and no UI framework: the server decides how wide each character is, and a framework would decide again.

```sh
cargo test      # also runs ctx-tui inside one throwaway ctx server, showing the tabs of another
```

The end-to-end tests need `ctx` on the PATH, or `CTX_BIN`. When ctx's protocol changes, `cargo update -p ctx-protocol` and a rebuild bring this up to it.
