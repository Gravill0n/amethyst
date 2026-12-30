//! One slot's AP session as a pure state machine: feed it server packets, get back the packets to
//! send and the handler events to run, in PopTracker order. No sockets.
//!
//! Behaviour reference (read for behaviour only): PopTracker 0.35.4 `src/ap/aptracker.h` and
//! apclientpp `apclient.hpp`.
//! - RoomInfo: every game in `games` plus "Archipelago" whose package is not cached under the
//!   advertised checksum is requested; Connect goes out once the DataPackage answer arrived.
//! - Connected: item index restarts at 0; Clear(slot_data, null when absent), then Location for
//!   each `checked_locations` entry in packet order.
//! - ReceivedItems: only the item whose index equals the expected one is emitted; anything else is
//!   skipped (PopTracker leaves a Sync on a gap as a TODO; so do we, but we log it).
//! - RoomUpdate: Location only for ids not yet checked.
//! - HintPoints (no PopTracker handler; the pack never sees it): after the Locations of
//!   `Connected`, and after those of any `RoomUpdate` carrying `hint_points`.
//! - Retrieved: one event per key, ordered by key (apclientpp hands over a `std::map`).
//! - SetReply: original_value is null when absent. Bounced: the whole packet.
//! - Names come from the own slot's game, then "Archipelago", else "Unknown".
//!
//! A status-only session (overview-only slots) answers RoomInfo with [`Connect::status`] at once,
//! never asks for or caches a data package, and sends nothing after that.
//!
//! A full session built with [`Session::watch_client_status`] also answers `Connected` with
//! `SetNotify` + `Get` for `_read_client_status_{team}_{slot}` of every player slot of its team,
//! then for its own `_read_hints_{team}_{slot}` (see `ap::slot` for the sources).
//!
//! A full session built with [`Session::with_text`] connects without `NoText` and turns every
//! `PrintJSON` into [`HandlerEvent::Print`]; other sessions ignore PrintJSON.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use super::datapackage::{DataPackageCache, GameNames};
use super::print::{self, ChatLine};
use super::protocol::{
    ClientMessage, Connect, GameData, Get, GetDataPackage, NetworkItem, NetworkPlayer, NetworkSlot,
    ServerMessage, SetNotify,
};

#[derive(Debug, Clone, PartialEq)]
pub enum HandlerEvent {
    Clear(Value),
    Item {
        index: i64,
        id: i64,
        name: String,
        player: i64,
    },
    Location {
        id: i64,
        name: String,
    },
    Retrieved {
        key: String,
        value: Value,
    },
    SetReply {
        key: String,
        value: Value,
        original_value: Value,
    },
    Bounced(Value),
    /// The slot's hint points, from `Connected` or a `RoomUpdate`.
    HintPoints(i64),
    Print(ChatLine),
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SlotState {
    pub team: i64,
    pub slot: i64,
    pub game: String,
    pub slot_data: Value,
    pub checked: BTreeSet<i64>,
    pub missing: BTreeSet<i64>,
    /// The room roster as of `Connected`, keyed by slot number (groups and spectators included).
    pub slot_info: BTreeMap<i64, NetworkSlot>,
    pub players: Vec<NetworkPlayer>,
}

pub struct Session {
    name: String,
    password: String,
    uuid: String,
    names: DataPackageCache,
    status_only: bool,
    watch_status: bool,
    /// Set by [`Session::with_text`]: the user's slots, for [`ChatLine`] `mine` marks.
    text: Option<BTreeSet<i64>>,
    awaiting_datapackage: bool,
    /// Games of the last `GetDataPackage`, with their `RoomInfo` checksum: the only packages a
    /// `DataPackage` answer may store.
    requested: BTreeMap<String, String>,
    slot: Option<SlotState>,
    /// Every item of this connection, in order: the next one's index is its length.
    items: Arc<Vec<NetworkItem>>,
    seed_name: String,
    /// `RoomInfo.hint_cost`: a hint's price, in percent of the slot's locations.
    hint_cost: i64,
    /// Set by [`Session::expect_seed`].
    expected_seed: Option<String>,
}

impl Session {
    pub fn new(name: &str, password: &str, uuid: &str, cache_dir: impl Into<PathBuf>) -> Self {
        Session {
            name: name.to_owned(),
            password: password.to_owned(),
            uuid: uuid.to_owned(),
            names: DataPackageCache::new(cache_dir),
            status_only: false,
            watch_status: false,
            text: None,
            awaiting_datapackage: false,
            requested: BTreeMap::new(),
            slot: None,
            items: Arc::default(),
            seed_name: String::new(),
            hint_cost: 0,
            expected_seed: None,
        }
    }

    /// A status-only session: no data package, so no cache directory.
    pub fn status_only(name: &str, password: &str, uuid: &str) -> Self {
        Session {
            status_only: true,
            ..Self::new(name, password, uuid, PathBuf::new())
        }
    }

    /// Full sessions only: on `Connected`, also subscribe to and read the client status of every
    /// player slot (`slot_info` type & 1) of the own team, and the own slot's hints.
    pub fn watch_client_status(self) -> Self {
        Session {
            watch_status: !self.status_only,
            ..self
        }
    }

    /// Full sessions only: connect with tags `["Tracker"]` (no `NoText`) and emit
    /// [`HandlerEvent::Print`] for every PrintJSON. `mine` holds the user's slot numbers.
    pub fn with_text(self, mine: BTreeSet<i64>) -> Self {
        Session {
            text: (!self.status_only).then_some(mine),
            ..self
        }
    }

    /// Only `seed` is the right room: a `RoomInfo` with another seed fails the connection before
    /// anything (the password included) is sent (see `net::run`).
    pub fn expect_seed(self, seed: &str) -> Self {
        Session {
            expected_seed: Some(seed.to_owned()),
            ..self
        }
    }

    /// False when [`Self::expect_seed`] was given a seed other than `seed`.
    pub fn seed_matches(&self, seed: &str) -> bool {
        self.expected_seed.as_deref().is_none_or(|s| s == seed)
    }

    pub fn has_password(&self) -> bool {
        !self.password.is_empty()
    }

    pub fn slot(&self) -> Option<&SlotState> {
        self.slot.as_ref()
    }

    /// Every item received on this connection, in order.
    pub fn items(&self) -> &Arc<Vec<NetworkItem>> {
        &self.items
    }

    /// The room's seed, from the last `RoomInfo` (empty before it).
    pub fn seed_name(&self) -> &str {
        &self.seed_name
    }

    /// `RoomInfo.hint_cost` of the last `RoomInfo` (0 before it).
    pub fn hint_cost(&self) -> i64 {
        self.hint_cost
    }

    /// Uses `data` for `game` as if it came from the cache (replay: no download needed).
    pub fn preload_datapackage(&mut self, game: &str, data: &GameData) {
        self.names.insert(game, data);
    }

    /// `game`'s item and location names (downloaded, cached or preloaded).
    pub fn names(&self, game: &str) -> GameNames {
        self.names.names(game)
    }

    /// The package in use for `game` (downloaded, cached or preloaded).
    pub fn datapackage(&self, game: &str) -> Option<&GameData> {
        self.names.get(game)
    }

    /// Runs every packet of one server text frame through [`Self::handle`], handing each event
    /// to `on_event` together with the session as it is after that packet. Returns the packets to
    /// send. A refusal ([`HandlerEvent::Error`]) or an unparsable frame is an `Err`.
    pub fn handle_frame(
        &mut self,
        text: &str,
        mut on_event: impl FnMut(&Session, &HandlerEvent),
    ) -> Result<Vec<ClientMessage>, String> {
        let msgs =
            ServerMessage::parse_frame(text).map_err(|e| format!("bad server frame: {e}"))?;
        let mut out = Vec::new();
        for msg in &msgs {
            let (o, events) = self.handle(msg);
            for ev in &events {
                if let HandlerEvent::Error(reason) = ev {
                    return Err(reason.clone());
                }
                on_event(self, ev);
            }
            out.extend(o);
        }
        Ok(out)
    }

    pub fn handle(&mut self, msg: &ServerMessage) -> (Vec<ClientMessage>, Vec<HandlerEvent>) {
        let mut out = Vec::new();
        let mut ev = Vec::new();
        if let ServerMessage::RoomInfo(r) = msg {
            self.seed_name.clone_from(&r.seed_name);
            self.hint_cost = r.hint_cost;
        }
        match msg {
            ServerMessage::RoomInfo(_) if self.status_only => out.push(self.connect()),
            ServerMessage::DataPackage(_) if self.status_only => {}
            ServerMessage::RoomInfo(r) => {
                let mut games: BTreeSet<&str> = r.games.iter().map(String::as_str).collect();
                games.insert("Archipelago");
                let missing: Vec<String> = games
                    .into_iter()
                    .filter(|g| {
                        !r.datapackage_checksums
                            .get(*g)
                            .is_some_and(|sum| self.names.load(g, sum))
                    })
                    .map(str::to_owned)
                    .collect();
                self.requested = missing
                    .iter()
                    .filter_map(|g| Some((g.clone(), r.datapackage_checksums.get(g)?.clone())))
                    .collect();
                if missing.is_empty() {
                    out.push(self.connect());
                } else {
                    self.awaiting_datapackage = true;
                    out.push(ClientMessage::GetDataPackage(GetDataPackage {
                        games: missing,
                    }));
                }
            }
            ServerMessage::DataPackage(d) => {
                for (game, data) in &d.data.games {
                    if self.requested.get(game) == Some(&data.checksum) {
                        self.names.store(game, data);
                    }
                }
                if std::mem::take(&mut self.awaiting_datapackage) {
                    out.push(self.connect());
                }
            }
            ServerMessage::ConnectionRefused(r) => {
                ev.push(HandlerEvent::Error(if r.errors.is_empty() {
                    "Connection refused, no reason provided.".into()
                } else {
                    format!("Connection refused: {}", r.errors.join(", "))
                }))
            }
            ServerMessage::Connected(c) => {
                self.items = Arc::default();
                let game = c
                    .slot_info
                    .get(&c.slot)
                    .map(|s| s.game.clone())
                    .unwrap_or_default();
                let slot_data = c.slot_data.clone().unwrap_or(Value::Null);
                ev.push(HandlerEvent::Clear(slot_data.clone()));
                ev.extend(
                    c.checked_locations
                        .iter()
                        .map(|&id| HandlerEvent::Location {
                            id,
                            name: self.names.location_name(&game, id),
                        }),
                );
                ev.push(HandlerEvent::HintPoints(c.hint_points));
                self.slot = Some(SlotState {
                    team: c.team,
                    slot: c.slot,
                    game,
                    slot_data,
                    checked: c.checked_locations.iter().copied().collect(),
                    missing: c.missing_locations.iter().copied().collect(),
                    slot_info: c.slot_info.clone(),
                    players: c.players.clone(),
                });
                if self.watch_status {
                    let mut keys: Vec<String> = c
                        .slot_info
                        .iter()
                        .filter(|(_, s)| s.slot_type & 1 != 0)
                        .map(|(n, _)| client_status_key(c.team, *n))
                        .collect();
                    keys.push(hints_key(c.team, c.slot));
                    out.push(ClientMessage::SetNotify(SetNotify { keys: keys.clone() }));
                    out.push(ClientMessage::Get(Get { keys }));
                }
            }
            ServerMessage::ReceivedItems(r) => {
                let game = self.game();
                // Copied once per packet at most, if someone still holds it.
                let items = Arc::make_mut(&mut self.items);
                if r.index > items.len() as i64 {
                    eprintln!(
                        "ReceivedItems starts at index {}, expected {}: skipped (resync not implemented)",
                        r.index,
                        items.len()
                    );
                }
                for (index, it) in (r.index..).zip(&r.items) {
                    if index != items.len() as i64 {
                        continue;
                    }
                    ev.push(HandlerEvent::Item {
                        index,
                        id: it.item,
                        name: self.names.item_name(&game, it.item),
                        player: it.player,
                    });
                    items.push(it.clone());
                }
            }
            ServerMessage::RoomUpdate(u) => {
                let Some(slot) = &mut self.slot else {
                    return (out, ev);
                };
                for &id in u.checked_locations.iter().flatten() {
                    if slot.checked.insert(id) {
                        slot.missing.remove(&id);
                        ev.push(HandlerEvent::Location {
                            id,
                            name: self.names.location_name(&slot.game, id),
                        });
                    }
                }
                ev.extend(u.hint_points.map(HandlerEvent::HintPoints));
            }
            ServerMessage::Retrieved(r) => {
                let mut keys: Vec<_> = r.keys.iter().collect();
                keys.sort_by_key(|(k, _)| *k);
                ev.extend(keys.into_iter().map(|(k, v)| HandlerEvent::Retrieved {
                    key: k.clone(),
                    value: v.clone(),
                }));
            }
            ServerMessage::SetReply(r) => ev.push(HandlerEvent::SetReply {
                key: r.key.clone(),
                value: r.value.clone(),
                original_value: r.original_value.clone().unwrap_or(Value::Null),
            }),
            ServerMessage::Bounced(_) => ev.push(HandlerEvent::Bounced(
                serde_json::to_value(msg).expect("server packets always serialise"),
            )),
            ServerMessage::PrintJson(p) => {
                if let (Some(mine), Some(slot)) = (&self.text, &self.slot) {
                    ev.push(HandlerEvent::Print(print::render(
                        p,
                        &self.names,
                        slot,
                        mine,
                    )));
                }
            }
            ServerMessage::Other(_) => {}
        }
        (out, ev)
    }

    fn connect(&self) -> ClientMessage {
        let connect = if self.status_only {
            Connect::status
        } else {
            Connect::tracker
        };
        let mut c = connect(&self.name, &self.password, &self.uuid);
        if self.text.is_some() {
            c.tags = vec!["Tracker".into()];
        }
        ClientMessage::Connect(c)
    }

    fn game(&self) -> String {
        self.slot
            .as_ref()
            .map(|s| s.game.clone())
            .unwrap_or_default()
    }
}

/// No password in debug output.
impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("name", &self.name)
            .field("password", &"<redacted>")
            .field("status_only", &self.status_only)
            .field("slot", &self.slot)
            .finish_non_exhaustive()
    }
}

/// The read-only data storage key holding a slot's `ClientStatus`.
pub fn client_status_key(team: i64, slot: i64) -> String {
    format!("_read_client_status_{team}_{slot}")
}

/// The read-only data storage key holding every hint where the slot finds or receives the item.
pub fn hints_key(team: i64, slot: i64) -> String {
    format!("_read_hints_{team}_{slot}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amethyst-sess-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn packet(v: Value) -> ServerMessage {
        ServerMessage::parse_frame(&json!([v]).to_string())
            .unwrap()
            .remove(0)
    }

    fn room_info() -> ServerMessage {
        packet(json!({
            "cmd": "RoomInfo", "password": false,
            "games": ["Archipelago", "Pokemon Emerald", "Clique"],
            "tags": ["AP"],
            "version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "generator_version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "permissions": {"release": 1, "remaining": 2, "collect": 6},
            "hint_cost": 10, "location_check_points": 1,
            "datapackage_checksums": {"Archipelago": "a1", "Pokemon Emerald": "e1", "Clique": "c1"},
            "seed_name": "1", "time": 1.0
        }))
    }

    fn data_package() -> ServerMessage {
        packet(json!({"cmd": "DataPackage", "data": {"games": {
            "Archipelago": {"item_name_to_id": {"Nothing": -1},
                            "location_name_to_id": {"Cheat Console": -1}, "checksum": "a1"},
            "Pokemon Emerald": {"item_name_to_id": {"Potion": 13, "Badge": 20},
                                "location_name_to_id": {"Route 101": 101, "Route 102": 102, "Route 103": 103},
                                "checksum": "e1"},
            "Clique": {"item_name_to_id": {"Button": 13},
                       "location_name_to_id": {"Press": 1}, "checksum": "c1"}
        }}}))
    }

    fn connected() -> ServerMessage {
        packet(json!({
            "cmd": "Connected", "team": 0, "slot": 4,
            "players": [{"team": 0, "slot": 4, "alias": "G", "name": "G"}],
            "missing_locations": [101],
            "checked_locations": [103, 102],
            "slot_info": {
                "1": {"name": "C", "game": "Clique", "type": 1, "group_members": []},
                "4": {"name": "G", "game": "Pokemon Emerald", "type": 1, "group_members": []}
            },
            "slot_data": {"goal": 1}
        }))
    }

    fn connect_msg() -> ClientMessage {
        ClientMessage::Connect(Connect::tracker("G", "pw", "u1"))
    }

    fn loc(id: i64, name: &str) -> HandlerEvent {
        HandlerEvent::Location {
            id,
            name: name.into(),
        }
    }

    fn item(index: i64, id: i64, name: &str, player: i64) -> HandlerEvent {
        HandlerEvent::Item {
            index,
            id,
            name: name.into(),
            player,
        }
    }

    #[test]
    fn cold_cache_fetches_all_games_then_connects() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("cold"));
        let (out, ev) = s.handle(&room_info());
        assert_eq!(
            out,
            vec![ClientMessage::GetDataPackage(GetDataPackage {
                games: vec![
                    "Archipelago".into(),
                    "Clique".into(),
                    "Pokemon Emerald".into()
                ]
            })]
        );
        assert!(ev.is_empty());
        let (out, ev) = s.handle(&data_package());
        assert_eq!(out, vec![connect_msg()]);
        assert!(ev.is_empty());
    }

    #[test]
    fn warm_cache_skips_cached_checksums() {
        let dir = temp_dir("warm");
        let mut cache = DataPackageCache::new(&dir);
        for (g, sum) in [("Archipelago", "a1"), ("Pokemon Emerald", "e1")] {
            cache.store(
                g,
                &GameData {
                    item_name_to_id: BTreeMap::new(),
                    location_name_to_id: BTreeMap::new(),
                    checksum: sum.into(),
                },
            );
        }
        // Clique is cached under an old checksum only.
        cache.store(
            "Clique",
            &GameData {
                item_name_to_id: BTreeMap::new(),
                location_name_to_id: BTreeMap::new(),
                checksum: "c0".into(),
            },
        );
        let mut s = Session::new("G", "pw", "u1", &dir);
        let (out, _) = s.handle(&room_info());
        assert_eq!(
            out,
            vec![ClientMessage::GetDataPackage(GetDataPackage {
                games: vec!["Clique".into()]
            })]
        );

        let mut cache = DataPackageCache::new(&dir);
        cache.store(
            "Clique",
            &GameData {
                item_name_to_id: BTreeMap::new(),
                location_name_to_id: BTreeMap::new(),
                checksum: "c1".into(),
            },
        );
        let mut s = Session::new("G", "pw", "u1", &dir);
        assert_eq!(s.handle(&room_info()).0, vec![connect_msg()]);
    }

    #[test]
    fn scripted_session_yields_poptracker_order() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("script"));
        let frames = [
            room_info(),
            data_package(),
            connected(),
            packet(json!({"cmd": "ReceivedItems", "index": 0, "items": [
                {"item": 13, "location": 1, "player": 1, "flags": 0},
                {"item": 20, "location": 101, "player": 4, "flags": 1}
            ]})),
            // Old indexes again, overlapping the next one: only index 2 is new.
            packet(json!({"cmd": "ReceivedItems", "index": 1, "items": [
                {"item": 20, "location": 101, "player": 4},
                {"item": -1, "location": -1, "player": 0}
            ]})),
            // A gap (expected 3): skipped.
            packet(json!({"cmd": "ReceivedItems", "index": 5, "items": [
                {"item": 13, "location": 1, "player": 1}
            ]})),
            packet(
                json!({"cmd": "RoomUpdate", "checked_locations": [102, 101, 999],
                          "hint_points": 7}),
            ),
            // Spending points: no new checks, only the points.
            packet(json!({"cmd": "RoomUpdate", "hint_points": 2})),
            packet(json!({"cmd": "Retrieved", "keys": {"z": 1, "a": null}})),
            packet(json!({"cmd": "SetReply", "key": "k", "value": 2})),
            packet(json!({"cmd": "SetReply", "key": "k", "value": 3, "original_value": 2})),
            packet(json!({"cmd": "Bounced", "tags": ["DeathLink"], "data": {"x": 1}})),
            packet(json!({"cmd": "PrintJSON", "data": []})),
        ];
        let events: Vec<HandlerEvent> = frames.iter().flat_map(|f| s.handle(f).1).collect();
        assert_eq!(
            events,
            vec![
                HandlerEvent::Clear(json!({"goal": 1})),
                loc(103, "Route 103"),
                loc(102, "Route 102"),
                HandlerEvent::HintPoints(0),
                // Names from the own game (Emerald), even for an item another game sent.
                item(0, 13, "Potion", 1),
                item(1, 20, "Badge", 4),
                item(2, -1, "Nothing", 0),
                loc(101, "Route 101"),
                loc(999, "Unknown"),
                HandlerEvent::HintPoints(7),
                HandlerEvent::HintPoints(2),
                HandlerEvent::Retrieved {
                    key: "a".into(),
                    value: Value::Null
                },
                HandlerEvent::Retrieved {
                    key: "z".into(),
                    value: json!(1)
                },
                HandlerEvent::SetReply {
                    key: "k".into(),
                    value: json!(2),
                    original_value: Value::Null
                },
                HandlerEvent::SetReply {
                    key: "k".into(),
                    value: json!(3),
                    original_value: json!(2)
                },
                HandlerEvent::Bounced(
                    json!({"cmd": "Bounced", "tags": ["DeathLink"], "data": {"x": 1}})
                ),
            ]
        );
        // The items as sent: none twice, and none after the gap.
        let received = |item, location, player, flags| NetworkItem {
            item,
            location,
            player,
            flags,
        };
        let items = [
            received(13, 1, 1, 0),
            received(20, 101, 4, 1),
            received(-1, -1, 0, 0),
        ];
        assert_eq!(**s.items(), items);
        let slot = s.slot().unwrap();
        assert_eq!((slot.team, slot.slot), (0, 4));
        assert_eq!(slot.game, "Pokemon Emerald");
        assert_eq!(slot.checked, BTreeSet::from([101, 102, 103, 999]));
        assert!(slot.missing.is_empty());
        assert_eq!(s.hint_cost(), 10);
    }

    #[test]
    fn preloaded_package_names_events_and_skips_its_download() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("preload"));
        let ServerMessage::DataPackage(d) = data_package() else {
            unreachable!()
        };
        let emerald = &d.data.games["Pokemon Emerald"];
        s.preload_datapackage("Pokemon Emerald", emerald);
        assert_eq!(
            s.handle(&room_info()).0,
            vec![ClientMessage::GetDataPackage(GetDataPackage {
                games: vec!["Archipelago".into(), "Clique".into()]
            })]
        );
        assert_eq!(s.handle(&connected()).1[1], loc(103, "Route 103"));
        assert_eq!(s.datapackage("Pokemon Emerald"), Some(emerald));
        assert_eq!(s.datapackage("Clique"), None);
    }

    #[test]
    fn handle_frame_runs_every_packet_and_stops_on_refusal() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("frame"));
        let frame = json!([
            serde_json::to_value(connected()).unwrap(),
            {"cmd": "ReceivedItems", "index": 0, "items": [{"item": 13, "location": 1, "player": 1}]}
        ])
        .to_string();
        let mut seen = Vec::new();
        let out = s
            .handle_frame(&frame, |s, e| seen.push((s.slot().is_some(), e.clone())))
            .unwrap();
        assert!(out.is_empty());
        assert_eq!(seen.len(), 5, "{seen:?}");
        assert!(seen.iter().all(|(connected, _)| *connected));
        assert_eq!(seen[4].1, item(0, 13, "Unknown", 1));

        assert_eq!(
            s.handle_frame(
                &json!([serde_json::to_value(room_info()).unwrap()]).to_string(),
                |_, _| {}
            )
            .unwrap()
            .len(),
            1
        );
        let refused = json!([{"cmd": "ConnectionRefused", "errors": ["InvalidSlot"]}]).to_string();
        let err = s
            .handle_frame(&refused, |_, _| panic!("no events"))
            .unwrap_err();
        assert_eq!(err, "Connection refused: InvalidSlot");
        assert!(s.handle_frame("not json", |_, _| {}).is_err());
    }

    #[test]
    fn reconnect_restarts_item_index() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("reconnect"));
        let items = packet(json!({"cmd": "ReceivedItems", "index": 0, "items": [
            {"item": 13, "location": 1, "player": 1}
        ]}));
        s.handle(&connected());
        assert_eq!(s.handle(&items).1.len(), 1);
        assert_eq!(s.handle(&items).1.len(), 0);
        s.handle(&connected());
        assert_eq!(s.handle(&items).1.len(), 1);
    }

    #[test]
    fn missing_slot_data_clears_with_null() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("noslotdata"));
        let mut c = serde_json::to_value(connected()).unwrap();
        c.as_object_mut().unwrap().remove("slot_data");
        let ev = s.handle(&packet(c)).1;
        assert_eq!(ev[0], HandlerEvent::Clear(Value::Null));
    }

    #[test]
    fn status_only_connects_at_once_then_stays_silent() {
        let mut s = Session::status_only("G", "pw", "u1");
        assert_eq!(
            s.handle(&room_info()).0,
            vec![ClientMessage::Connect(Connect::status("G", "pw", "u1"))]
        );
        let after = [
            connected(),
            data_package(),
            packet(json!({"cmd": "ReceivedItems", "index": 0, "items": [
                {"item": 13, "location": 1, "player": 1}
            ]})),
            packet(json!({"cmd": "RoomUpdate", "checked_locations": [101]})),
            packet(json!({"cmd": "Retrieved", "keys": {"a": 1}})),
            packet(json!({"cmd": "SetReply", "key": "k", "value": 2})),
            packet(json!({"cmd": "Bounced", "tags": ["DeathLink"], "data": {}})),
            packet(json!({"cmd": "PrintJSON", "data": []})),
        ];
        for msg in &after {
            assert!(s.handle(msg).0.is_empty(), "{msg:?}");
        }
        let slot = s.slot().unwrap();
        assert_eq!(slot.checked, BTreeSet::from([101, 102, 103]));
        assert!(slot.missing.is_empty());
    }

    #[test]
    fn watching_full_session_reads_and_subscribes_player_statuses() {
        let mut c = serde_json::to_value(connected()).unwrap();
        c["team"] = json!(1);
        c["slot_info"]["7"] = json!({"name": "Grp", "game": "Clique", "type": 2});
        c["slot_info"]["8"] = json!({"name": "Spec", "game": "", "type": 0});
        let keys = vec![
            "_read_client_status_1_1".to_owned(),
            "_read_client_status_1_4".to_owned(),
            "_read_hints_1_4".to_owned(),
        ];
        let mut s = Session::new("G", "pw", "u1", temp_dir("watch")).watch_client_status();
        assert_eq!(
            s.handle(&packet(c.clone())).0,
            vec![
                ClientMessage::SetNotify(SetNotify { keys: keys.clone() }),
                ClientMessage::Get(Get { keys })
            ]
        );
        let mut s = Session::status_only("G", "pw", "u1").watch_client_status();
        assert!(s.handle(&packet(c)).0.is_empty());
    }

    #[test]
    fn text_session_connects_without_notext_and_prints() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("text")).with_text(BTreeSet::from([4]));
        s.handle(&room_info());
        let (out, _) = s.handle(&data_package());
        assert_eq!(
            out,
            vec![ClientMessage::Connect(Connect {
                tags: vec!["Tracker".into()],
                ..Connect::tracker("G", "pw", "u1")
            })]
        );
        let chat = packet(
            json!({"cmd": "PrintJSON", "type": "ItemSend", "receiving": 1,
            "item": {"item": 13, "location": 101, "player": 4, "flags": 0},
            "data": [{"text": "4", "type": "player_id"}, {"text": " sent "},
                     {"text": "13", "type": "item_id", "player": 1, "flags": 0}]}),
        );
        // Before Connected there is no roster to name players from.
        assert!(s.handle(&chat).1.is_empty());
        s.handle(&connected());
        let (out, ev) = s.handle(&chat);
        assert!(out.is_empty());
        let [HandlerEvent::Print(line)] = ev.as_slice() else {
            panic!("{ev:?}")
        };
        assert_eq!(line.item_send, Some((4, 1)));
        let texts: Vec<_> = line.parts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["G", " sent ", "Button"]);
        assert!(line.parts[0].mine);
    }

    #[test]
    fn sessions_without_text_ignore_print_json() {
        let chat = packet(json!({"cmd": "PrintJSON", "type": "Chat", "data": [{"text": "hi"}]}));
        let mut s = Session::new("G", "pw", "u1", temp_dir("notext"));
        s.handle(&connected());
        assert_eq!(s.handle(&chat), (vec![], vec![]));
        // with_text has no effect on a status-only session.
        let mut s = Session::status_only("G", "pw", "u1").with_text(BTreeSet::from([4]));
        assert_eq!(
            s.handle(&room_info()).0,
            vec![ClientMessage::Connect(Connect::status("G", "pw", "u1"))]
        );
        s.handle(&connected());
        assert_eq!(s.handle(&chat), (vec![], vec![]));
    }

    #[test]
    fn connected_keeps_room_roster() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("roster"));
        s.handle(&connected());
        let slot = s.slot().unwrap();
        assert_eq!(slot.team, 0);
        let roster: Vec<_> = slot
            .slot_info
            .iter()
            .map(|(&n, i)| (n, i.name.as_str(), i.game.as_str(), i.slot_type))
            .collect();
        assert_eq!(
            roster,
            vec![(1, "C", "Clique", 1), (4, "G", "Pokemon Emerald", 1)]
        );
        assert_eq!(slot.players[0].alias, "G");
    }

    #[test]
    fn connection_refused_surfaces_errors() {
        let mut s = Session::new("G", "pw", "u1", temp_dir("refused"));
        let ev = s
            .handle(&packet(json!({"cmd": "ConnectionRefused",
                                   "errors": ["InvalidSlot", "InvalidPassword"]})))
            .1;
        assert_eq!(
            ev,
            vec![HandlerEvent::Error(
                "Connection refused: InvalidSlot, InvalidPassword".into()
            )]
        );
        let ev = s.handle(&packet(json!({"cmd": "ConnectionRefused"}))).1;
        assert_eq!(
            ev,
            vec![HandlerEvent::Error(
                "Connection refused, no reason provided.".into()
            )]
        );
    }

    #[test]
    fn only_requested_packages_with_the_advertised_checksum_are_stored() {
        let dir = temp_dir("poison");
        let mut s = Session::new("G", "pw", "u1", &dir);
        s.handle(&room_info());
        s.handle(&packet(json!({"cmd": "DataPackage", "data": {"games": {
            "Archipelago": {"item_name_to_id": {}, "location_name_to_id": {}, "checksum": "a1"},
            "Pokemon Emerald": {"item_name_to_id": {"Fake": 13},
                                "location_name_to_id": {}, "checksum": "ee"},
            "Unrequested": {"item_name_to_id": {}, "location_name_to_id": {}, "checksum": "f1"}
        }}})));
        assert!(s.datapackage("Archipelago").is_some());
        assert!(s.datapackage("Pokemon Emerald").is_none());
        assert!(s.datapackage("Unrequested").is_none());
        let mut fresh = DataPackageCache::new(&dir);
        assert!(fresh.load("Archipelago", "a1"));
        assert!(!fresh.load("Pokemon Emerald", "ee"));
        assert!(!fresh.load("Unrequested", "f1"));
    }

    #[test]
    fn debug_hides_the_password() {
        let s = Session::new("G", "s3cr3t", "u1", temp_dir("debug"));
        assert!(!format!("{s:?}").contains("s3cr3t"));
        let c = ClientMessage::Connect(Connect::tracker("G", "s3cr3t", "u1"));
        assert!(!format!("{c:?}").contains("s3cr3t"));
    }
}
