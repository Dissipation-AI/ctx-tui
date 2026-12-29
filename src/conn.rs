//! The connection that shows a tab: its drawn rows come in and keys, mouse and size go out, the
//! way CTX.app does it. ctx's server is the terminal emulator, so there's none here.

use crate::Event;
use crate::ctx::TabId;
use ctx_protocol::*;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::SyncSender;
use std::time::Duration;

pub struct Conn {
    stream: UnixStream,
    pub tab: u64,
    next_id: u64,
}

fn open(id: &TabId, socket: &str) -> Result<UnixStream, String> {
    let stream = match &id.owner {
        None => UnixStream::connect(socket).map_err(|e| format!("No ctx server at {socket}: {e}"))?,
        Some(name) => {
            let a = peer::account_named(name).ok_or(format!("There's no account \"{name}\"."))?;
            peer::connect(&a).map_err(|e| format!("Couldn't reach {name}'s tabs: {e:?}"))?
        }
    };
    let set = |r: std::io::Result<()>| r.map_err(|e| e.to_string());
    set(stream.set_read_timeout(Some(Duration::from_secs(5))))?;
    set(stream.set_write_timeout(Some(Duration::from_secs(5))))?;
    let hello = Hello {
        protocol: PROTOCOL_VERSION,
        client_version: format!("ctx-tui {}", env!("CARGO_PKG_VERSION")),
        kind: ClientKind::App,
        folder: std::env::var("HOME").unwrap_or_else(|_| "/".into()),
        in_tab: None,
        declared_name: None,
        interactive: true,
    };
    let mut s = &stream;
    write_message(&mut s, &hello).map_err(|e| e.to_string())?;
    match read_message::<Welcome>(&mut s).map_err(|e| e.to_string())? {
        Some(Welcome::Accepted { .. }) => {}
        Some(Welcome::VersionMismatch { server_protocol, .. }) => {
            let older = if server_protocol < PROTOCOL_VERSION { "ctx" } else { "ctx-tui" };
            return Err(format!(
                "The ctx server speaks protocol {server_protocol} and ctx-tui {PROTOCOL_VERSION}: update {older}."
            ));
        }
        None => return Err("The ctx server closed the connection.".into()),
    }
    set(stream.set_read_timeout(None))?;
    Ok(stream)
}

impl Conn {
    /// `serial` marks this connection's events, so that ones of an earlier one still queued can be told.
    pub fn open(
        id: &TabId,
        socket: &str,
        serial: u64,
        look: Option<&Look>,
        size: (u16, u16),
        events: &SyncSender<Event>,
    ) -> Result<Conn, String> {
        let stream = open(id, socket)?;
        let mut reader = peer::Reader::new(stream.try_clone().map_err(|e| e.to_string())?);
        let tx = events.clone();
        std::thread::spawn(move || {
            let why = loop {
                match reader.message::<StreamOut>() {
                    Ok(Some(m)) => {
                        // Not used, but a file handed over comes with a descriptor to close.
                        drop(reader.take_fd());
                        if tx.send(Event::Server(serial, m)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => break "The ctx server stopped.".to_string(),
                    Err(e) => break format!("Lost the ctx server: {e}"),
                }
            };
            let _ = tx.send(Event::Down(serial, why));
        });
        let mut c = Conn { stream, tab: id.number, next_id: 1 };
        if let Some(l) = look {
            c.request(Request::SetLook { tab: id.number, look: l.clone() });
        }
        // Sized first, so the first full screen is already the right one.
        c.resize(size);
        c.request(Request::Subscribe { tabs: vec![id.number] });
        c.input(AppInput::Focus(true));
        Ok(c)
    }

    fn send(&mut self, m: &StreamIn) {
        if write_message(&mut self.stream, m).is_err() {
            // Perhaps half a message went out. The reader notices, and says the server is gone.
            let _ = self.stream.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Returns the id its reply will carry.
    pub fn request(&mut self, request: Request) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&StreamIn::Request { id, envelope: Envelope { sentence: String::new(), request } });
        id
    }

    pub fn input(&mut self, input: AppInput) {
        self.request(Request::Input { tab: self.tab, input });
    }

    pub fn resize(&mut self, (columns, rows): (u16, u16)) {
        self.input(AppInput::Resize { columns, rows });
    }

    pub fn handed(&mut self, id: u64, result: Result<String, String>) {
        self.send(&StreamIn::Handed { id, result });
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}
