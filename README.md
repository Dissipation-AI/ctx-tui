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
| ctrl-< and ctrl-> | the previous and next tab. In Terminal.app and others without these keys: ctrl-], then < or > |
| wheel, shift-pageup, shift-pagedown | scroll back; typing returns to the end |
| drag | copy, to the clipboard of the computer you're sitting at |

In the list, enter on a search that finds nothing opens a new tab with that name. ctrl-n opens a tab beside the selected one, ctrl-x closes the selected one, ctrl-c leaves. Every other key goes to the program in the tab, and so does the mouse when the program asks for it (Claude Code's full-screen mode, vim, btop). Pressing ctrl-] twice sends the program a ctrl-].

ctrl-< and ctrl-> exist only in terminals with the [kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) (CTX.app, Ghostty, kitty, WezTerm, iTerm2 and others). The line shows whichever keys work in yours.

### From your own computer

```sh
ctx-tui on slopslinger                 # any name `ssh` knows
ctx-tui on slopslinger "Dev server"
```

This runs ctx-tui where you sit and only the `ctx` commands over ssh, so on a Mac dragging copies to your clipboard in every terminal. When ctx-tui runs at the far end of an ssh login instead, it can only ask your terminal to copy (OSC 52). CTX.app does, and so do most newer terminals; Terminal.app ignores it, and ctx-tui then says that nothing was copied.

The other machine needs ctx, yours only ctx-tui and ssh. If the line drops, ctx-tui ends and the tabs keep running.

`ctx show "Dev server"`, typed anywhere on the machine, brings that tab up here. A tab has one size, so when two logins show the same tab it takes the size of whoever types.

It shows your own account's tabs: the ones in the ctx server you're connected to. To use another account's, log in as it.

## Installing

`sudo ctx update` installs it with the rest of ctx, and on CTXOS it's in the ctx package. To build it by hand (Rust 1.99):

```sh
git clone https://github.com/Dissipation-AI/ctx-tui.git
cd ctx-tui && cargo build --release      # target/release/ctx-tui
```

It runs the `ctx` in its own folder, else the one on the PATH, or `CTX_BIN`. If there's none, or one too old for it, it says so.

### At login

To start in ctx on every ssh login, put this at the end of `~/.profile` (bash) or `~/.zprofile` (zsh) on that machine:

```sh
# ssh logins start in ctx; leaving it logs out. If it fails, this goes on to the ordinary shell.
if [ -n "$SSH_TTY" ] && [ -z "$CTX_TAB" ] && command -v ctx-tui >/dev/null; then
    ctx-tui && exit
fi
```

scp, sftp and `ssh host command` are not affected. `ssh -t host bash` gets a shell without it.

## How it works

Each button and key runs a `ctx` sentence: `ctx list tabs`, `ctx open tab in window 1 at ~/code/site`, `ctx close tab 4`. The tab's screen comes from one `ctx view as json`, which writes a line of JSON with the rows that changed, already drawn, and reads the keys by name ([the format](https://github.com/Dissipation-AI/ctx/blob/main/docs/view.md)). ctx's server is the terminal emulator, so ctx-tui doesn't contain one, nor any other part of ctx.

It is Rust, with crossterm for reading keys and no UI framework: the server decides how wide each character is, and a framework would decide again.

```sh
cargo test      # also runs ctx-tui inside one throwaway ctx server, showing the tabs of another
```

The end-to-end tests need a `ctx` that has `ctx view`: on the PATH, or `CTX_BIN`.
