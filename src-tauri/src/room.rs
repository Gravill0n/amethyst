//! A room: probe it once at setup, then run one connection per player slot (yours full, the others
//! status-only). Passwords come in as parameters; this module never touches the keyring.

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tokio::sync::{Notify, Semaphore, mpsc, watch};
use tokio::task::JoinHandle;

use crate::ap::net::{self, NetError};
use crate::ap::protocol::ClientMessage;
use crate::ap::session::{HandlerEvent, Session};
use crate::ap::slot::{
    ChatBuffer, ChatEntry, ConnState, LastItem, Shared, SlotConfig, SlotStatus, TextLink,
    spawn_slot,
};
use crate::rooms::{ProbeSlot, Room, RoomId};

/// Concurrent handshakes per room.
const HANDSHAKES: usize = 4;

/// `Say` text limit, as `MultiServer.py` checks it.
const SAY_MAX_CHARS: usize = 2000;

/// Serialised as a plain string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum SayError {
    /// The chat slot is not connected (or there is none). Nothing is queued.
    NotConnected,
    /// Empty, not printable, or longer than 2000 characters.
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoomProbe {
    pub seed_name: String,
    pub team: i64,
    /// Player slots of the probed slot's team, by slot number.
    pub slots: Vec<ProbeSlot>,
}

/// Serialised as `{"kind": "WrongPassword"}` … `{"kind": "Other", "detail": "…"}`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", content = "detail")]
pub enum ProbeError {
    WrongPassword,
    UnknownSlot,
    Unreachable,
    Other(String),
}

/// Serialised as a plain string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum RoomBanner {
    /// A slot was refused with `InvalidPassword`.
    PasswordRejected,
    /// The room has a password that couldn't be read. Set by the caller.
    PasswordUnavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Overview {
    pub room_id: RoomId,
    pub seed_name: String,
    pub banner: Option<RoomBanner>,
    /// The slot whose connection carries the room's chat; null with none of yours.
    pub chat_slot: Option<String>,
    pub slots: Vec<SlotRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlotRow {
    pub name: String,
    pub game: String,
    pub mine: bool,
    pub state: ConnState,
    pub checked: usize,
    pub total: usize,
    /// `ClientStatus` (0/5/10/20/30), null until known.
    pub goal_status: Option<i64>,
    /// Unix ms, null until seen.
    pub last_activity: Option<u64>,
    /// Your slots only (null for the others).
    pub items_received: Option<usize>,
    /// Your slots only.
    pub last_item: Option<LastItem>,
    /// Unix ms of the slot's last item send (self-finds included), null until seen.
    pub last_sent: Option<u64>,
}

/// Connects once as `slot` (status-only), stops at `Connected` and closes.
pub async fn probe(server: &str, password: &str, slot: &str) -> Result<RoomProbe, ProbeError> {
    let mut session = Session::status_only(slot, password, &crate::ap::run_uuid());
    let connected = Notify::new();
    let res = net::run(
        server,
        &mut session,
        None,
        |_, ev| {
            if matches!(ev, HandlerEvent::Clear(_)) {
                connected.notify_one();
            }
        },
        connected.notified(),
    )
    .await;
    match res {
        Ok(()) => {}
        Err(NetError::Refused(r)) if r.iter().any(|e| e == "InvalidPassword") => {
            return Err(ProbeError::WrongPassword);
        }
        Err(NetError::Refused(r)) if r.iter().any(|e| e == "InvalidSlot") => {
            return Err(ProbeError::UnknownSlot);
        }
        Err(NetError::Refused(r)) => return Err(ProbeError::Other(r.join(", "))),
        Err(NetError::Address(msg)) => return Err(ProbeError::Other(msg)),
        Err(_) => return Err(ProbeError::Unreachable),
    }
    let s = session.slot().expect("Connected sets the slot");
    let slots = s
        .slot_info
        .iter()
        .filter(|(n, info)| {
            info.slot_type & 1 != 0 && s.players.iter().any(|p| p.team == s.team && p.slot == **n)
        })
        .map(|(n, info)| ProbeSlot {
            slot: *n,
            name: info.name.clone(),
            game: info.game.clone(),
        })
        .collect();
    Ok(RoomProbe {
        seed_name: session.seed_name().to_owned(),
        team: s.team,
        slots,
    })
}

/// The connections of one active room.
pub struct RoomRunner {
    room_id: RoomId,
    seed_name: String,
    /// Each slot and whether it is yours, in the room's order.
    slots: Vec<(ProbeSlot, bool)>,
    shared: Shared,
    changed: watch::Receiver<()>,
    /// Name of the slot with the text connection, and its outbound queue.
    chat_slot: Option<(String, mpsc::Sender<ClientMessage>)>,
    chat: watch::Receiver<ChatBuffer>,
    tasks: Vec<JoinHandle<()>>,
}

impl RoomRunner {
    /// Spawns one connection per slot of `room` (call inside a tokio runtime). Your slots are
    /// spawned first; the handshake gate is fair, so they connect first. The chat slot (the
    /// room's `known_slot` if it is yours, else your first slot) is the only text connection.
    pub fn start(room: &Room, password: &str, cache_dir: &Path) -> Self {
        let slots: Vec<(ProbeSlot, bool)> = room
            .slots
            .iter()
            .map(|s| (s.clone(), room.my_slots.contains(&s.name)))
            .collect();
        let shared: Shared = Arc::new(Mutex::new(
            slots
                .iter()
                .map(|(s, _)| (s.name.clone(), SlotStatus::default()))
                .collect(),
        ));
        let (tx, changed) = watch::channel(());
        let gate = Arc::new(Semaphore::new(HANDSHAKES));
        let chat_name = slots
            .iter()
            .find(|(s, mine)| *mine && s.name == room.known_slot)
            .or_else(|| slots.iter().find(|(_, mine)| *mine))
            .map(|(s, _)| s.name.clone());
        let my_numbers: std::collections::BTreeSet<i64> = slots
            .iter()
            .filter(|(_, m)| *m)
            .map(|(s, _)| s.slot)
            .collect();
        let (chat_tx, chat) = watch::channel(ChatBuffer::default());
        let mut chat_slot = None;
        let mut order: Vec<_> = slots.iter().collect();
        order.sort_by_key(|(_, mine)| !mine);
        let tasks = order
            .into_iter()
            .map(|(s, mine)| {
                let text = (chat_name.as_ref() == Some(&s.name)).then(|| {
                    let (say_tx, outbound) = mpsc::channel(8);
                    chat_slot = Some((s.name.clone(), say_tx));
                    TextLink {
                        mine: my_numbers.clone(),
                        chat: chat_tx.clone(),
                        outbound,
                    }
                });
                let cfg = SlotConfig {
                    server: room.server.clone(),
                    name: s.name.clone(),
                    password: password.to_owned(),
                    full: *mine,
                    cache_dir: cache_dir.to_owned(),
                    text,
                };
                spawn_slot(
                    cfg,
                    shared.clone(),
                    tx.clone(),
                    gate.clone(),
                    std::future::pending(),
                )
            })
            .collect();
        RoomRunner {
            room_id: room.id.clone(),
            seed_name: room.seed_name.clone(),
            slots,
            shared,
            changed,
            chat_slot,
            chat,
            tasks,
        }
    }

    /// Closes every connection. Idempotent; dropping the runner does the same.
    pub fn stop(&self) {
        for t in &self.tasks {
            t.abort();
        }
    }

    /// Changes whenever any slot's status does.
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.clone()
    }

    /// Sends `text` as `Say` on the chat slot's connection, which must be `Connected`.
    pub fn say(&self, text: &str) -> Result<(), SayError> {
        let text = text.trim();
        if text.is_empty()
            || text.chars().any(char::is_control)
            || text.chars().count() > SAY_MAX_CHARS
        {
            return Err(SayError::Invalid);
        }
        let Some((name, tx)) = &self.chat_slot else {
            return Err(SayError::NotConnected);
        };
        let connected = self
            .shared
            .lock()
            .unwrap()
            .get(name)
            .is_some_and(|s| s.state == ConnState::Connected);
        if !connected {
            return Err(SayError::NotConnected);
        }
        tx.try_send(ClientMessage::Say { text: text.into() })
            .map_err(|_| SayError::NotConnected)
    }

    /// The chat buffer, oldest line first.
    pub fn chat(&self) -> Vec<ChatEntry> {
        self.chat.borrow().lines.iter().cloned().collect()
    }

    /// Changes whenever a chat line arrives.
    pub fn subscribe_chat(&self) -> watch::Receiver<ChatBuffer> {
        self.chat.clone()
    }

    pub fn snapshot(&self) -> Overview {
        let map = self.shared.lock().unwrap();
        let slots: Vec<SlotRow> = self
            .slots
            .iter()
            .map(|(s, mine)| {
                let st = map.get(&s.name).cloned().unwrap_or_default();
                SlotRow {
                    name: s.name.clone(),
                    game: s.game.clone(),
                    mine: *mine,
                    state: st.state,
                    checked: st.checked,
                    total: st.total,
                    goal_status: st.goal_status,
                    last_activity: st.last_activity,
                    items_received: mine.then_some(st.items_received),
                    last_item: st.last_item.filter(|_| *mine),
                    last_sent: st.last_sent,
                }
            })
            .collect();
        let rejected = slots.iter().any(
            |r| matches!(&r.state, ConnState::Refused(e) if e.iter().any(|e| e == "InvalidPassword")),
        );
        Overview {
            room_id: self.room_id.clone(),
            seed_name: self.seed_name.clone(),
            banner: rejected.then_some(RoomBanner::PasswordRejected),
            chat_slot: self.chat_slot.as_ref().map(|(n, _)| n.clone()),
            slots,
        }
    }
}

impl Drop for RoomRunner {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ap::slot::tests::{data_package, room_info};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    #[derive(Default, Debug)]
    struct Stats {
        /// Accepted connections not yet answered Connected/refused.
        handshaking: usize,
        max_handshaking: usize,
        open: usize,
        /// `(name, items_handling)` of every Connect.
        connects: Vec<(String, i64)>,
        /// `(name, tags)` of every Connect.
        tags: Vec<(String, Value)>,
        /// Text of every Say.
        says: Vec<String>,
    }

    /// Team 0: P1..P5 play, slot 6 is a group. Team 1 has the same players.
    fn slot_info() -> Value {
        let mut m = serde_json::Map::new();
        for n in 1..=5 {
            m.insert(
                n.to_string(),
                json!({"name": format!("P{n}"), "game": "Pokemon Emerald", "type": 1}),
            );
        }
        m.insert(
            "6".into(),
            json!({"name": "Group", "game": "Pokemon Emerald", "type": 2}),
        );
        Value::Object(m)
    }

    fn players() -> Value {
        let mut v: Vec<Value> = (1..=6)
            .map(|n| json!({"team": 0, "slot": n, "alias": format!("P{n}"), "name": format!("P{n}")}))
            .collect();
        v.push(json!({"team": 1, "slot": 1, "alias": "T1", "name": "P1"}));
        Value::Array(v)
    }

    /// Mock AP server: answers GetDataPackage, Get, and Connect (after `delay`, refused with
    /// `refuse(name)` if some), Connected with one item from P2.
    async fn mock(
        delay: Duration,
        refuse: fn(&str) -> Option<&'static str>,
    ) -> (String, Arc<Mutex<Stats>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("ws://{}", listener.local_addr().unwrap());
        let stats = Arc::new(Mutex::new(Stats::default()));
        let st = stats.clone();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                {
                    let mut s = st.lock().unwrap();
                    s.open += 1;
                    s.handshaking += 1;
                    s.max_handshaking = s.max_handshaking.max(s.handshaking);
                }
                let st = st.clone();
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                    ws.send(Message::text(json!([room_info()]).to_string()))
                        .await
                        .unwrap();
                    while let Some(Ok(Message::Text(t))) = ws.next().await {
                        let packets: Vec<Value> = serde_json::from_str(t.as_str()).unwrap();
                        for p in packets {
                            let reply = match p["cmd"].as_str().unwrap() {
                                "GetDataPackage" => json!([data_package()]),
                                "Get" => json!([{"cmd": "Retrieved", "keys": {}}]),
                                "Say" => {
                                    let text = p["text"].as_str().unwrap().to_owned();
                                    st.lock().unwrap().says.push(text);
                                    continue;
                                }
                                "Connect" => {
                                    let name = p["name"].as_str().unwrap().to_owned();
                                    let handling = p["items_handling"].as_i64().unwrap();
                                    {
                                        let mut s = st.lock().unwrap();
                                        s.connects.push((name.clone(), handling));
                                        s.tags.push((name.clone(), p["tags"].clone()));
                                    }
                                    tokio::time::sleep(delay).await;
                                    st.lock().unwrap().handshaking -= 1;
                                    match refuse(&name) {
                                        Some(e) => {
                                            json!([{"cmd": "ConnectionRefused", "errors": [e]}])
                                        }
                                        None => connected(&name),
                                    }
                                }
                                _ => continue,
                            };
                            let _ = ws.send(Message::text(reply.to_string())).await;
                        }
                    }
                    st.lock().unwrap().open -= 1;
                });
            }
        });
        (addr, stats)
    }

    fn connected(name: &str) -> Value {
        let slot: i64 = name.trim_start_matches('P').parse().unwrap();
        json!([
            {"cmd": "Connected", "team": 0, "slot": slot, "players": players(),
             "checked_locations": [1, 2], "missing_locations": [3, 4], "slot_info": slot_info()},
            {"cmd": "ReceivedItems", "index": 0,
             "items": [{"item": 13, "location": 9, "player": 2}]}
        ])
    }

    fn room(server: &str, mine: &[&str]) -> Room {
        Room {
            id: "r1".into(),
            name: "Weekly".into(),
            server: server.into(),
            has_password: false,
            known_slot: "P1".into(),
            seed_name: "1".into(),
            my_slots: mine.iter().map(|s| s.to_string()).collect(),
            slots: (1..=5)
                .map(|n| ProbeSlot {
                    slot: n,
                    name: format!("P{n}"),
                    game: "Pokemon Emerald".into(),
                })
                .collect(),
        }
    }

    fn cache_dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("amethyst-room-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    async fn wait_until(what: &str, ok: impl Fn() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "timed out: {what}"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn probe_lists_player_slots_of_the_team() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let p = probe(&addr, "", "P2").await.unwrap();
        assert_eq!(p.seed_name, "1");
        assert_eq!(p.team, 0);
        let names: Vec<_> = p.slots.iter().map(|s| (s.slot, s.name.as_str())).collect();
        assert_eq!(
            names,
            [(1, "P1"), (2, "P2"), (3, "P3"), (4, "P4"), (5, "P5")]
        );
        assert_eq!(p.slots[0].game, "Pokemon Emerald");
        assert_eq!(stats.lock().unwrap().connects, [("P2".to_owned(), 0)]);
        wait_until("probe closes", || stats.lock().unwrap().open == 0).await;
    }

    #[tokio::test]
    async fn probe_maps_refusals() {
        let (addr, _) = mock(Duration::ZERO, |name| match name {
            "Nobody" => Some("InvalidSlot"),
            "Locked" => Some("InvalidPassword"),
            _ => Some("InvalidGame"),
        })
        .await;
        assert_eq!(
            probe(&addr, "x", "Nobody").await,
            Err(ProbeError::UnknownSlot)
        );
        assert_eq!(
            probe(&addr, "x", "Locked").await,
            Err(ProbeError::WrongPassword)
        );
        assert_eq!(
            probe(&addr, "x", "P1").await,
            Err(ProbeError::Other("InvalidGame".into()))
        );
    }

    #[tokio::test]
    async fn probe_of_a_closed_port_is_unreachable() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("ws://{}", listener.local_addr().unwrap());
        drop(listener);
        assert_eq!(probe(&addr, "", "P1").await, Err(ProbeError::Unreachable));
    }

    #[tokio::test]
    async fn start_opens_one_connection_per_slot_four_handshakes_at_a_time() {
        let (addr, stats) = mock(Duration::from_millis(100), |_| None).await;
        let runner = RoomRunner::start(&room(&addr, &["P1", "P3"]), "", &cache_dir("start"));
        let mut changed = runner.subscribe();
        wait_until("all connected", || {
            runner
                .snapshot()
                .slots
                .iter()
                .all(|r| r.state == ConnState::Connected)
        })
        .await;
        assert!(changed.has_changed().unwrap());
        changed.borrow_and_update();
        {
            let s = stats.lock().unwrap();
            assert_eq!(s.max_handshaking, HANDSHAKES, "{s:?}");
            let mut connects = s.connects.clone();
            connects.sort();
            let expected: Vec<(String, i64)> =
                [("P1", 7), ("P2", 0), ("P3", 7), ("P4", 0), ("P5", 0)]
                    .iter()
                    .map(|(n, h)| (n.to_string(), *h))
                    .collect();
            assert_eq!(connects, expected);
            assert_eq!(s.open, 5);
        }
        // known_slot P1 is yours: it is the chat slot.
        assert_eq!(runner.snapshot().chat_slot.as_deref(), Some("P1"));
        runner.stop();
        runner.stop(); // idempotent
        wait_until("all closed", || stats.lock().unwrap().open == 0).await;
    }

    #[tokio::test]
    async fn dropping_the_runner_closes_its_connections() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        let runner = RoomRunner::start(&room(&addr, &["P1"]), "", &cache_dir("drop"));
        wait_until("all open", || stats.lock().unwrap().connects.len() == 5).await;
        drop(runner);
        wait_until("all closed", || stats.lock().unwrap().open == 0).await;
    }

    #[tokio::test]
    async fn snapshot_rows_and_password_banner() {
        let (addr, _) = mock(Duration::ZERO, |name| {
            (name == "P5").then_some("InvalidPassword")
        })
        .await;
        let runner = RoomRunner::start(&room(&addr, &["P1"]), "pw", &cache_dir("snapshot"));
        wait_until("settled", || {
            let o = runner.snapshot();
            o.slots[0].items_received == Some(1)
                && o.slots[1..4]
                    .iter()
                    .all(|r| r.state == ConnState::Connected)
                && matches!(o.slots[4].state, ConnState::Refused(_))
        })
        .await;
        let o = runner.snapshot();
        runner.stop();
        assert_eq!((o.room_id.as_str(), o.seed_name.as_str()), ("r1", "1"));
        assert_eq!(o.banner, Some(RoomBanner::PasswordRejected));
        let p1 = &o.slots[0];
        assert_eq!(
            (p1.name.as_str(), p1.game.as_str(), p1.mine),
            ("P1", "Pokemon Emerald", true)
        );
        assert_eq!((p1.checked, p1.total, p1.goal_status), (2, 4, None));
        assert_eq!(
            p1.last_item,
            Some(LastItem {
                name: "Potion".into(),
                sender: "P2".into()
            })
        );
        let p2 = &o.slots[1];
        assert!(!p2.mine);
        assert_eq!((p2.checked, p2.total), (2, 4));
        assert_eq!((p2.items_received, &p2.last_item), (None, &None));
        assert_eq!(p2.last_activity, None);
    }

    #[tokio::test]
    async fn only_the_chat_slot_drops_notext_and_say_reaches_it() {
        let (addr, stats) = mock(Duration::ZERO, |_| None).await;
        // known_slot P1 is not yours: the chat slot is your first slot in room order.
        let runner = RoomRunner::start(&room(&addr, &["P4", "P2"]), "", &cache_dir("chat"));
        assert_eq!(runner.snapshot().chat_slot.as_deref(), Some("P2"));
        wait_until("all connected", || {
            runner
                .snapshot()
                .slots
                .iter()
                .all(|r| r.state == ConnState::Connected)
        })
        .await;
        runner.say("  hello ").unwrap();
        wait_until("say arrives", || !stats.lock().unwrap().says.is_empty()).await;
        let s = stats.lock().unwrap();
        assert_eq!(s.says, ["hello"]);
        let mut tags = s.tags.clone();
        tags.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            tags,
            [
                ("P1".to_owned(), json!(["Tracker", "NoText"])),
                ("P2".to_owned(), json!(["Tracker"])),
                ("P3".to_owned(), json!(["Tracker", "NoText"])),
                ("P4".to_owned(), json!(["Tracker", "NoText"])),
                ("P5".to_owned(), json!(["Tracker", "NoText"])),
            ]
        );
    }

    #[tokio::test]
    async fn say_needs_valid_text_and_a_connected_chat_slot() {
        let (addr, stats) = mock(Duration::from_millis(300), |_| None).await;
        let runner = RoomRunner::start(&room(&addr, &["P1"]), "", &cache_dir("say"));
        for bad in [
            String::new(),
            "  ".into(),
            "a\u{7}b".into(),
            "a\nb".into(),
            "x".repeat(2001),
        ] {
            assert_eq!(runner.say(&bad), Err(SayError::Invalid), "{bad:?}");
        }
        // Connecting.
        assert_eq!(runner.say("early"), Err(SayError::NotConnected));
        wait_until("P1 connected", || {
            runner.snapshot().slots[0].state == ConnState::Connected
        })
        .await;
        runner.shared.lock().unwrap().get_mut("P1").unwrap().state = ConnState::Reconnecting {
            attempt: 0,
            retry_at: 0,
        };
        assert_eq!(runner.say("late"), Err(SayError::NotConnected));
        runner.shared.lock().unwrap().get_mut("P1").unwrap().state = ConnState::Connected;
        runner.say(&"é".repeat(2000)).unwrap();
        wait_until("say arrives", || !stats.lock().unwrap().says.is_empty()).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            stats.lock().unwrap().says,
            ["é".repeat(2000)],
            "nothing queued"
        );

        let none = RoomRunner::start(&room(&addr, &[]), "", &cache_dir("say-none"));
        assert_eq!(none.snapshot().chat_slot, None);
        assert_eq!(none.say("hello"), Err(SayError::NotConnected));
    }

    #[test]
    fn ipc_shapes_are_snake_case_with_tagged_enums() {
        let row = SlotRow {
            name: "P1".into(),
            game: "G".into(),
            mine: true,
            state: ConnState::Refused(vec!["InvalidSlot".into()]),
            checked: 1,
            total: 2,
            goal_status: Some(30),
            last_activity: None,
            items_received: Some(3),
            last_item: Some(LastItem {
                name: "Surf".into(),
                sender: "Bob".into(),
            }),
            last_sent: Some(7),
        };
        let o = Overview {
            room_id: "r".into(),
            seed_name: "s".into(),
            banner: Some(RoomBanner::PasswordUnavailable),
            chat_slot: Some("P1".into()),
            slots: vec![row],
        };
        assert_eq!(
            serde_json::to_value(&o).unwrap(),
            json!({"room_id": "r", "seed_name": "s", "banner": "PasswordUnavailable",
                "chat_slot": "P1", "slots": [{
                "name": "P1", "game": "G", "mine": true,
                "state": {"kind": "Refused", "detail": ["InvalidSlot"]},
                "checked": 1, "total": 2, "goal_status": 30, "last_activity": null,
                "items_received": 3, "last_item": {"name": "Surf", "sender": "Bob"},
                "last_sent": 7}]})
        );
        assert_eq!(
            serde_json::to_value(ConnState::Reconnecting {
                attempt: 1,
                retry_at: 5
            })
            .unwrap(),
            json!({"kind": "Reconnecting", "detail": {"attempt": 1, "retry_at": 5}})
        );
        assert_eq!(
            serde_json::to_value(ConnState::Connected).unwrap(),
            json!({"kind": "Connected"})
        );
        assert_eq!(
            serde_json::to_value(ProbeError::WrongPassword).unwrap(),
            json!({"kind": "WrongPassword"})
        );
        assert_eq!(
            serde_json::to_value(SayError::NotConnected).unwrap(),
            json!("NotConnected")
        );
    }
}
