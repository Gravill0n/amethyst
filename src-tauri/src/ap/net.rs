//! Async websocket transport (ws:// and wss://) that pumps server frames through a [`Session`].
//!
//! tokio-tungstenite 0.30 (<https://docs.rs/tokio-tungstenite/0.30.0>): `connect_async` picks TLS
//! from the URL scheme; with `rustls-tls-webpki-roots` it trusts the webpki roots. Its default
//! rustls `ClientConfig` uses the process-default crypto provider, which rustls 0.23 picks from
//! crate features when exactly one of `ring`/`aws_lc_rs` is on
//! (<https://docs.rs/rustls/0.23.49/rustls/crypto/struct.CryptoProvider.html>), hence our
//! direct `rustls` dependency with `ring`. Pings are answered by tungstenite while reading.
//!
//! Address rules follow AP's CommonClient: a bare `host:port` tries `wss://` first, then `ws://`,
//! except with a password: then `wss://` only, so the password never goes out in cleartext unless
//! the user typed `ws://`.

use std::future::Future;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::protocol::{ClientMessage, ServerMessage, encode_frame};
use super::session::{HandlerEvent, Session};

/// No frame at all (pings included) for this long means the connection is dead.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(90);
/// One connect attempt (TCP, TLS and websocket upgrade) taking longer than this fails (`Io`).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Largest websocket message and frame we accept.
const MAX_MESSAGE: usize = 16 << 20;

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A connection's outbound queue of `(epoch, packet)`, and that connection's epoch.
pub type Outbound<'a> = (&'a mut mpsc::UnboundedReceiver<(u64, ClientMessage)>, u64);

#[derive(Debug, Clone, PartialEq)]
pub enum NetError {
    /// `ConnectionRefused` with the server's reasons. Terminal.
    Refused(Vec<String>),
    /// The server address is malformed. Terminal.
    Address(String),
    /// Connect, TLS, read/write or frame error. Retryable.
    Io(String),
    /// The server closed the connection. Retryable.
    Closed,
    /// No frame within the idle timeout. Retryable.
    Idle,
    /// `RoomInfo` names another seed than the session expects (another room on a reused port).
    /// Nothing was sent. Retryable.
    WrongSeed(String),
}

impl NetError {
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            NetError::Io(_) | NetError::Closed | NetError::Idle | NetError::WrongSeed(_)
        )
    }
}

/// Connects to `server`, feeds every server packet to `session`, sends what it answers and hands
/// the events of each server frame, if any, to `on_events` (with the session as it is after the
/// whole frame: one frame can hold thousands of packets). Packets from
/// `outbound` are sent as they come if they carry its epoch; any other is dropped (it was queued
/// for another connection). Runs until the connection ends (an error) or `cancel` completes
/// (`Ok`).
pub async fn run(
    server: &str,
    session: &mut Session,
    outbound: Option<Outbound<'_>>,
    on_events: impl FnMut(&Session, &[HandlerEvent]),
    cancel: impl Future<Output = ()>,
) -> Result<(), NetError> {
    let t = (IDLE_TIMEOUT, CONNECT_TIMEOUT);
    run_with_timeouts(server, session, outbound, t, on_events, cancel).await
}

/// `timeouts`: (idle, connect).
async fn run_with_timeouts(
    server: &str,
    session: &mut Session,
    outbound: Option<Outbound<'_>>,
    timeouts: (Duration, Duration),
    on_events: impl FnMut(&Session, &[HandlerEvent]),
    cancel: impl Future<Output = ()>,
) -> Result<(), NetError> {
    tokio::select! {
        r = pump(server, session, outbound, timeouts, on_events) => r,
        () = cancel => Ok(()),
    }
}

async fn pump(
    server: &str,
    session: &mut Session,
    mut outbound: Option<Outbound<'_>>,
    (idle, connect_timeout): (Duration, Duration),
    mut on_events: impl FnMut(&Session, &[HandlerEvent]),
) -> Result<(), NetError> {
    let mut ws = connect(server, session.has_password(), connect_timeout).await?;
    let mut deadline = tokio::time::Instant::now() + idle;
    loop {
        // Both branches are cancel-safe: `next` and `recv` keep their state in the stream.
        let next = tokio::select! {
            n = tokio::time::timeout_at(deadline, ws.next()) => n,
            Some(msg) = async {
                let Some((rx, epoch)) = outbound.as_mut() else {
                    return std::future::pending().await;
                };
                loop {
                    match rx.recv().await? {
                        (e, msg) if e == *epoch => return Some(msg),
                        _ => {} // another connection's
                    }
                }
            } => {
                ws.send(Message::text(encode_frame(&[msg])))
                    .await
                    .map_err(io)?;
                continue;
            }
        };
        deadline = tokio::time::Instant::now() + idle;
        let text = match next {
            Err(_) => return Err(NetError::Idle),
            Ok(None | Some(Ok(Message::Close(_)))) => return Err(NetError::Closed),
            Ok(Some(Err(e))) => return Err(io(e)),
            Ok(Some(Ok(Message::Text(t)))) => t,
            Ok(Some(Ok(_))) => continue,
        };
        let out = handle_frame(session, text.as_str(), &mut on_events)?;
        if !out.is_empty() {
            ws.send(Message::text(encode_frame(&out)))
                .await
                .map_err(io)?;
        }
    }
}

/// Like [`Session::handle_frame`], but gives all events at once and keeps the refusal reasons as a
/// list.
fn handle_frame(
    session: &mut Session,
    text: &str,
    on_events: &mut impl FnMut(&Session, &[HandlerEvent]),
) -> Result<Vec<ClientMessage>, NetError> {
    let msgs = ServerMessage::parse_frame(text)
        .map_err(|e| NetError::Io(format!("bad server frame: {e}")))?;
    let (mut out, mut events) = (Vec::new(), Vec::new());
    for msg in &msgs {
        match msg {
            ServerMessage::ConnectionRefused(r) => return Err(NetError::Refused(r.errors.clone())),
            ServerMessage::RoomInfo(r) if !session.seed_matches(&r.seed_name) => {
                return Err(NetError::WrongSeed(r.seed_name.clone()));
            }
            _ => {}
        }
        let (o, ev) = session.handle(msg);
        events.extend(ev);
        out.extend(o);
    }
    if !events.is_empty() {
        on_events(session, &events);
    }
    Ok(out)
}

fn io(e: tungstenite::Error) -> NetError {
    match e {
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => {
            NetError::Closed
        }
        e => NetError::Io(e.to_string()),
    }
}

/// Whether something listens at `server`.
pub async fn answers(server: &str) -> bool {
    let address = server.rsplit('/').next().unwrap_or(server);
    let socket = tokio::net::TcpStream::connect(address);
    let answer = tokio::time::timeout(Duration::from_secs(3), socket).await;
    answer.is_ok_and(|socket| socket.is_ok())
}

/// Opens the websocket to `server` (see [`urls`]), first URL that works within `timeout`.
async fn connect(server: &str, secure_only: bool, timeout: Duration) -> Result<Ws, NetError> {
    let config = tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let mut errors = Vec::new();
    for url in urls(server, secure_only)? {
        let attempt =
            tokio_tungstenite::connect_async_with_config(url.as_str(), Some(config), false);
        match tokio::time::timeout(timeout, attempt).await {
            Ok(Ok((ws, _))) => return Ok(ws),
            Ok(Err(e)) => errors.push(format!("{url}: {e}")),
            Err(_) => errors.push(format!("{url}: connect timed out")),
        }
    }
    Err(NetError::Io(errors.join("; ")))
}

/// The URLs to try for `server`, in order. `secure_only` (a password room): a bare host gets
/// `wss://` only.
fn urls(server: &str, secure_only: bool) -> Result<Vec<String>, NetError> {
    let host = server
        .strip_prefix("wss://")
        .or_else(|| server.strip_prefix("ws://"))
        .unwrap_or(server);
    if host.is_empty() || host.contains(['/', '@']) || host.contains(char::is_whitespace) {
        return Err(NetError::Address(format!(
            "server must be host:port, ws://host:port or wss://host:port, got {server:?}"
        )));
    }
    // AP's default port, as its clients use for a host without one.
    let port = if host.contains(':') { "" } else { ":38281" };
    Ok(if host.len() == server.len() {
        let mut v = vec![format!("wss://{host}{port}"), format!("ws://{host}{port}")];
        v.truncate(if secure_only { 1 } else { 2 });
        v
    } else {
        vec![format!("{server}{port}")]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::time::Instant;
    use tokio::net::TcpListener;
    use tokio::task::JoinHandle;

    /// One-connection plain ws mock server: sends `first`, answers each client packet from
    /// `reply` (closing the socket instead when `reply` returns `None`). Failed handshakes (a TLS
    /// attempt) are skipped. Returns the packets it saw.
    async fn mock_server(
        reply: fn(&Value) -> Option<Vec<Value>>,
        first: Value,
    ) -> (String, JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let handle = tokio::spawn(async move {
            let mut ws = loop {
                let (stream, _) = listener.accept().await.unwrap();
                if let Ok(ws) = tokio_tungstenite::accept_async(stream).await {
                    break ws;
                }
            };
            ws.send(Message::text(json!([first]).to_string()))
                .await
                .unwrap();
            let mut seen = Vec::new();
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let packets: Vec<Value> = serde_json::from_str(t.as_str()).unwrap();
                let mut out = Vec::new();
                for p in packets {
                    let r = reply(&p);
                    seen.push(p);
                    match r {
                        Some(r) => out.extend(r),
                        None => {
                            let _ = ws.close(None).await;
                            return seen;
                        }
                    }
                }
                if !out.is_empty() {
                    ws.send(Message::text(Value::Array(out).to_string()))
                        .await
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

    fn connected() -> Value {
        json!({"cmd": "Connected", "team": 0, "slot": 4, "players": [],
            "missing_locations": [2], "checked_locations": [1],
            "slot_info": {"4": {"name": "Test_Slot", "game": "Pokemon Emerald", "type": 1}},
            "slot_data": {"goal": 0}})
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("amethyst-net-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn cmds(seen: &[Value]) -> Vec<Value> {
        seen.iter().map(|p| p["cmd"].clone()).collect()
    }

    #[tokio::test]
    async fn pumps_datapackage_connect_and_items_in_session_order() {
        let (addr, server) = mock_server(
            |p| {
                Some(match p["cmd"].as_str().unwrap() {
                    "GetDataPackage" => vec![json!({"cmd": "DataPackage", "data": {"games": {
                        "Archipelago": {"item_name_to_id": {}, "location_name_to_id": {}, "checksum": "a1"},
                        "Pokemon Emerald": {"item_name_to_id": {"Potion": 13},
                            "location_name_to_id": {"Route 101": 1}, "checksum": "e1"}}}})],
                    "Connect" => vec![
                        connected(),
                        json!({"cmd": "ReceivedItems", "index": 0,
                            "items": [{"item": 13, "location": 1, "player": 4}]}),
                    ],
                    _ => vec![],
                })
            },
            room_info(),
        )
        .await;
        let mut session = Session::new("Test_Slot", "", "0123", temp_dir("ok"));
        let mut events = Vec::new();
        let res = run_with_timeouts(
            &format!("ws://{addr}"),
            &mut session,
            None,
            (Duration::from_millis(300), CONNECT_TIMEOUT),
            |s, e| {
                assert!(s.slot().is_some());
                events.extend_from_slice(e);
            },
            std::future::pending(),
        )
        .await;

        assert_eq!(res, Err(NetError::Idle));
        assert_eq!(events[0], HandlerEvent::Clear);
        assert_eq!(events[1], HandlerEvent::Location(1));
        assert_eq!(events[2], HandlerEvent::HintPoints(0));
        assert_eq!(events[3], HandlerEvent::Item(13));
        assert_eq!(events.len(), 4);
        assert_eq!(session.slot().unwrap().slot, 4);
        let seen = server.await.unwrap();
        assert_eq!(cmds(&seen), [json!("GetDataPackage"), json!("Connect")]);
    }

    #[tokio::test]
    async fn outbound_packets_are_sent_as_they_come() {
        let (addr, server) = mock_server(
            |p| match p["cmd"].as_str().unwrap() {
                "Connect" => Some(vec![connected()]),
                _ => None,
            },
            room_info(),
        )
        .await;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let say = |text: &str| ClientMessage::Say { text: text.into() };
        let mut session = Session::status_only("Test_Slot", "", "0123");
        let err = run(
            &format!("ws://{addr}"),
            &mut session,
            Some((&mut rx, 7)),
            |_, e| {
                if e.contains(&HandlerEvent::Clear) {
                    // Only this connection's epoch goes out.
                    tx.send((6, say("stale"))).unwrap();
                    tx.send((7, say("hi"))).unwrap();
                }
            },
            std::future::pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, NetError::Closed);
        let seen = server.await.unwrap();
        assert_eq!(seen[1], json!({"cmd": "Say", "text": "hi"}));
        assert_eq!(seen.len(), 2);
    }

    #[tokio::test]
    async fn refusal_is_terminal_with_reasons() {
        let (addr, server) = mock_server(
            |p| {
                Some(match p["cmd"].as_str().unwrap() {
                    "Connect" => {
                        vec![json!({"cmd": "ConnectionRefused", "errors": ["InvalidSlot"]})]
                    }
                    _ => vec![],
                })
            },
            room_info(),
        )
        .await;
        let mut session = Session::status_only("Nobody", "", "0123");
        let err = run(
            &format!("ws://{addr}"),
            &mut session,
            None,
            |_, _| {},
            std::future::pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, NetError::Refused(vec!["InvalidSlot".into()]));
        assert!(!err.is_retryable());
        server.await.unwrap();
    }

    #[tokio::test]
    async fn wrong_seed_fails_before_connect_as_retryable() {
        let (addr, server) = mock_server(|_| Some(vec![]), room_info()).await;
        let mut session = Session::status_only("Test_Slot", "pw", "0123").expect_seed("2");
        let err = run(
            &format!("ws://{addr}"),
            &mut session,
            None,
            |_, _| {},
            std::future::pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, NetError::WrongSeed("1".into()));
        assert!(err.is_retryable());
        assert!(server.await.unwrap().is_empty(), "nothing sent");
    }

    #[tokio::test]
    async fn server_close_is_retryable() {
        let (addr, server) =
            mock_server(|p| (p["cmd"] != "Connect").then(Vec::new), room_info()).await;
        let mut session = Session::status_only("Test_Slot", "", "0123");
        let err = run(
            &format!("ws://{addr}"),
            &mut session,
            None,
            |_, _| {},
            std::future::pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, NetError::Closed);
        assert!(err.is_retryable());
        assert_eq!(cmds(&server.await.unwrap()), [json!("Connect")]);
    }

    #[tokio::test]
    async fn idle_is_retryable() {
        let (addr, _server) = mock_server(|_| Some(vec![]), room_info()).await;
        let mut session = Session::status_only("Test_Slot", "", "0123");
        let err = run_with_timeouts(
            &format!("ws://{addr}"),
            &mut session,
            None,
            (Duration::from_millis(100), CONNECT_TIMEOUT),
            |_, _| {},
            std::future::pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(err, NetError::Idle);
        assert!(err.is_retryable());
    }

    #[tokio::test]
    async fn cancellation_returns_promptly() {
        let (addr, _server) = mock_server(|_| Some(vec![]), room_info()).await;
        let mut session = Session::status_only("Test_Slot", "", "0123");
        let start = Instant::now();
        let res = run(
            &format!("ws://{addr}"),
            &mut session,
            None,
            |_, _| {},
            tokio::time::sleep(Duration::from_millis(100)),
        )
        .await;
        assert_eq!(res, Ok(()));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn bare_host_port_falls_back_from_wss_to_ws() {
        let (addr, server) =
            mock_server(|p| (p["cmd"] != "Connect").then(Vec::new), room_info()).await;
        let mut session = Session::status_only("Test_Slot", "", "0123");
        let err = run(&addr, &mut session, None, |_, _| {}, std::future::pending())
            .await
            .unwrap_err();
        assert_eq!(err, NetError::Closed);
        assert_eq!(cmds(&server.await.unwrap()), [json!("Connect")]);
    }

    #[test]
    fn resolves_addresses() {
        let urls = |s| urls(s, false);
        assert_eq!(
            urls("example.test:38281").unwrap(),
            ["wss://example.test:38281", "ws://example.test:38281"]
        );
        assert_eq!(urls("ws://h:1").unwrap(), ["ws://h:1"]);
        assert_eq!(urls("wss://h:1").unwrap(), ["wss://h:1"]);
        assert_eq!(
            urls("example.test").unwrap(),
            ["wss://example.test:38281", "ws://example.test:38281"]
        );
        assert_eq!(urls("wss://h").unwrap(), ["wss://h:38281"]);
        assert_eq!(urls("ws://h").unwrap(), ["ws://h:38281"]);
        for bad in ["ws://h:1/x", "h:1/", "user@h:1", "h :1", "http://h:1", ""] {
            assert!(matches!(urls(bad), Err(NetError::Address(_))), "{bad}");
        }
    }

    #[test]
    fn password_rooms_never_fall_back_to_cleartext() {
        assert_eq!(super::urls("h:1", true).unwrap(), ["wss://h:1"]);
        assert_eq!(super::urls("h", true).unwrap(), ["wss://h:38281"]);
        // An explicit ws:// is the user's choice.
        assert_eq!(super::urls("ws://h:1", true).unwrap(), ["ws://h:1"]);
    }

    #[tokio::test]
    async fn stalled_connect_times_out_as_retryable() {
        // Accepts and never answers the upgrade.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = listener.accept().await {
                held.push(s);
            }
        });
        let mut session = Session::status_only("Test_Slot", "", "0123");
        let server = format!("ws://{addr}");
        let run = run_with_timeouts(
            &server,
            &mut session,
            None,
            (IDLE_TIMEOUT, Duration::from_millis(200)),
            |_, _| {},
            std::future::pending(),
        );
        let err = tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("connect must time out")
            .unwrap_err();
        assert!(
            matches!(&err, NetError::Io(m) if m.contains("timed out")),
            "{err:?}"
        );
        assert!(err.is_retryable());
    }

    /// Contacts a public host: run by hand with `cargo test --lib ap::net -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn live_wss_handshake() {
        connect("wss://archipelago.gg:38281", true, CONNECT_TIMEOUT)
            .await
            .unwrap();
    }
}
