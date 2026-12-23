//! Sync websocket transport (ws:// only, no TLS in M0) that pumps server frames through a
//! [`Session`].
//!
//! tungstenite 0.30 (<https://docs.rs/tungstenite/0.30.0>): `client(request, stream)` does the
//! handshake over a stream we own, so the read timeout set on the `TcpStream` surfaces from
//! `WebSocket::read` as `Error::Io` (`WouldBlock`/`TimedOut`); partial frames stay buffered, so the
//! read can be retried. Pings are answered by tungstenite on the next read/flush.

use std::io::ErrorKind;
use std::net::TcpStream;
use std::time::Duration;

use tungstenite::{Message, WebSocket};

use super::protocol::{ClientMessage, encode_frame};
use super::session::{HandlerEvent, Session};

/// How long to wait for any frame before the slot is connected (RoomInfo, DataPackage, Connected).
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Client {
    ws: WebSocket<TcpStream>,
}

impl Client {
    /// Connects to `host:port` over plain `ws://`.
    pub fn connect(server: &str) -> Result<Self, String> {
        if server.contains('/') || server.contains('@') {
            return Err(format!(
                "server must be host:port (ws:// only), got {server:?}"
            ));
        }
        let stream = TcpStream::connect(server).map_err(|e| format!("connect {server}: {e}"))?;
        let (ws, _) = tungstenite::client(format!("ws://{server}/"), stream)
            .map_err(|e| format!("websocket handshake with {server}: {e}"))?;
        Ok(Client { ws })
    }

    pub fn send(&mut self, msgs: &[ClientMessage]) -> Result<(), String> {
        if msgs.is_empty() {
            return Ok(());
        }
        self.ws
            .send(Message::text(encode_frame(msgs)))
            .map_err(|e| format!("send: {e}"))
    }

    /// Reads frames, feeds them to `session`, sends what it answers and hands each event to
    /// `on_event`. Returns once the slot is connected and no frame arrived for `quiet`.
    /// A `HandlerEvent::Error` (connection refused) ends the pump with that message.
    pub fn run_until_quiet(
        &mut self,
        session: &mut Session,
        quiet: Duration,
        mut on_event: impl FnMut(&HandlerEvent),
    ) -> Result<(), String> {
        self.run_frames_until_quiet(session, quiet, |s, text| {
            s.handle_frame(text, |_, e| on_event(e))
        })
    }

    /// Like [`Self::run_until_quiet`], but hands each raw server text frame to `on_frame`, which
    /// processes it (normally via [`Session::handle_frame`]) and returns the packets to send.
    pub fn run_frames_until_quiet(
        &mut self,
        session: &mut Session,
        quiet: Duration,
        mut on_frame: impl FnMut(&mut Session, &str) -> Result<Vec<ClientMessage>, String>,
    ) -> Result<(), String> {
        loop {
            let timeout = if session.slot().is_some() {
                quiet
            } else {
                HANDSHAKE_TIMEOUT
            };
            self.ws
                .get_mut()
                .set_read_timeout(Some(timeout))
                .map_err(|e| format!("set read timeout: {e}"))?;
            let text = match self.ws.read() {
                Ok(Message::Text(t)) => t,
                Ok(Message::Close(f)) => {
                    return Err(format!("server closed the connection: {f:?}"));
                }
                Ok(_) => continue,
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    return if session.slot().is_some() {
                        Ok(())
                    } else {
                        Err(format!("no Connected within {}s", timeout.as_secs()))
                    };
                }
                Err(e) => return Err(format!("read: {e}")),
            };
            let out = on_frame(session, text.as_str())?;
            self.send(&out)?;
        }
    }

    /// Best-effort close handshake.
    pub fn close(mut self) {
        let _ = self.ws.close(None);
        let _ = self.ws.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::net::TcpListener;
    use std::thread;

    /// One-connection mock server: answers each client packet from `reply`, then goes silent.
    fn mock_server(
        reply: fn(&Value) -> Vec<Value>,
        first: Value,
    ) -> (String, thread::JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(stream).unwrap();
            ws.send(Message::text(json!([first]).to_string())).unwrap();
            let mut seen = Vec::new();
            while let Ok(Message::Text(t)) = ws.read() {
                let packets: Vec<Value> = serde_json::from_str(t.as_str()).unwrap();
                let mut out = Vec::new();
                for p in packets {
                    out.extend(reply(&p));
                    seen.push(p);
                }
                if !out.is_empty() {
                    ws.send(Message::text(Value::Array(out).to_string()))
                        .unwrap();
                }
            }
            seen
        });
        (addr, handle)
    }

    fn room_info() -> Value {
        json!({
            "cmd": "RoomInfo", "password": false, "games": ["Pokemon Emerald"], "tags": ["AP"],
            "version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "generator_version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "permissions": {}, "hint_cost": 10, "location_check_points": 1,
            "datapackage_checksums": {"Archipelago": "a1", "Pokemon Emerald": "e1"},
            "seed_name": "1", "time": 1.0
        })
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("amethyst-ws-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn pumps_datapackage_connect_and_items_until_quiet() {
        let (addr, server) = mock_server(
            |p| match p["cmd"].as_str().unwrap() {
                "GetDataPackage" => vec![json!({"cmd": "DataPackage", "data": {"games": {
                    "Archipelago": {"item_name_to_id": {}, "location_name_to_id": {}, "checksum": "a1"},
                    "Pokemon Emerald": {"item_name_to_id": {"Potion": 13},
                        "location_name_to_id": {"Route 101": 1}, "checksum": "e1"}}}})],
                "Connect" => vec![
                    json!({"cmd": "Connected", "team": 0, "slot": 4, "players": [],
                        "missing_locations": [2], "checked_locations": [1],
                        "slot_info": {"4": {"name": "Gravi_Emerald", "game": "Pokemon Emerald", "type": 1}},
                        "slot_data": {"goal": 0}}),
                    json!({"cmd": "ReceivedItems", "index": 0,
                        "items": [{"item": 13, "location": 1, "player": 4}]}),
                ],
                _ => vec![],
            },
            room_info(),
        );
        let mut session = Session::new("Gravi_Emerald", "", "0123", temp_dir("ok"));
        let mut client = Client::connect(&addr).unwrap();
        let mut events = Vec::new();
        client
            .run_until_quiet(&mut session, Duration::from_millis(200), |e| {
                events.push(e.clone())
            })
            .unwrap();
        client.close();

        let slot = session.slot().unwrap();
        assert_eq!(
            (slot.team, slot.slot, slot.game.as_str()),
            (0, 4, "Pokemon Emerald")
        );
        assert!(matches!(&events[0], HandlerEvent::Clear(v) if v["goal"] == 0));
        assert!(
            matches!(&events[1], HandlerEvent::Location { id: 1, name } if name == "Route 101")
        );
        assert_eq!(events[2], HandlerEvent::HintPoints(0));
        assert!(matches!(&events[3], HandlerEvent::Item { name, .. } if name == "Potion"));
        let cmds: Vec<_> = server
            .join()
            .unwrap()
            .iter()
            .map(|p| p["cmd"].clone())
            .collect();
        assert_eq!(cmds, [json!("GetDataPackage"), json!("Connect")]);
    }

    #[test]
    fn refusal_ends_pump_with_reason() {
        let (addr, server) = mock_server(
            |p| match p["cmd"].as_str().unwrap() {
                "GetDataPackage" => vec![json!({"cmd": "DataPackage", "data": {"games": {}}})],
                "Connect" => vec![json!({"cmd": "ConnectionRefused", "errors": ["InvalidSlot"]})],
                _ => vec![],
            },
            room_info(),
        );
        let mut session = Session::new("Nobody", "", "0123", temp_dir("refused"));
        let mut client = Client::connect(&addr).unwrap();
        let err = client
            .run_until_quiet(&mut session, Duration::from_millis(200), |_| {})
            .unwrap_err();
        assert!(err.contains("InvalidSlot"), "{err}");
        client.close();
        server.join().unwrap();
    }

    #[test]
    fn rejects_urls() {
        assert!(Client::connect("ws://localhost:38281").is_err());
        assert!(Client::connect("wss://example.com:1/x").is_err());
    }
}
