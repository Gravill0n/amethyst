//! Archipelago network protocol packets, as of Archipelago 0.6.8.
//!
//! Source: `docs/network protocol.md` and `NetUtils.py` at tag 0.6.8 of
//! <https://github.com/ArchipelagoMW/Archipelago>. A frame is a JSON array of objects tagged by `cmd`.
//! Real frames also carry a `"class"` key on NetworkItem/NetworkPlayer/NetworkSlot/Version objects
//! (NetUtils `_scan_for_TypedTuples`); unknown keys are ignored when reading.

use std::collections::BTreeMap;

use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};

/// `NetworkVersion`. Serialises with `"class": "Version"`: the server only turns objects carrying it
/// into a comparable version (NetUtils `custom_hooks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Version {
    pub major: i64,
    pub minor: i64,
    pub build: i64,
}

impl Serialize for Version {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct("Version", 4)?;
        st.serialize_field("major", &self.major)?;
        st.serialize_field("minor", &self.minor)?;
        st.serialize_field("build", &self.build)?;
        st.serialize_field("class", "Version")?;
        st.end()
    }
}

/// The version we announce in `Connect`. A Tracker with an empty `game` only needs ≥ 0.5.0
/// (MultiServer.py `min_client_version`).
pub const CLIENT_VERSION: Version = Version {
    major: 0,
    minor: 6,
    build: 8,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct NetworkItem {
    pub item: i64,
    pub location: i64,
    /// Sending player, except in LocationInfo, where it is the receiving player.
    pub player: i64,
    #[serde(default)]
    pub flags: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkPlayer {
    pub team: i64,
    pub slot: i64,
    pub alias: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSlot {
    pub name: String,
    pub game: String,
    /// `SlotType` flags: 0 spectator, 1 player, 2 group.
    #[serde(rename = "type")]
    pub slot_type: i64,
    #[serde(default)]
    pub group_members: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomInfo {
    pub version: Version,
    pub generator_version: Version,
    pub tags: Vec<String>,
    pub password: bool,
    /// "release" / "collect" / "remaining" → `Permission` flags.
    pub permissions: BTreeMap<String, i64>,
    pub hint_cost: i64,
    pub location_check_points: i64,
    pub games: Vec<String>,
    pub datapackage_checksums: BTreeMap<String, String>,
    pub seed_name: String,
    pub time: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionRefused {
    #[serde(default)]
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connected {
    pub team: i64,
    pub slot: i64,
    pub players: Vec<NetworkPlayer>,
    pub missing_locations: Vec<i64>,
    pub checked_locations: Vec<i64>,
    /// Absent when `Connect.slot_data` was false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_data: Option<Value>,
    /// Keyed by slot number (a JSON string key on the wire).
    pub slot_info: BTreeMap<i64, NetworkSlot>,
    #[serde(default)]
    pub hint_points: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedItems {
    pub index: i64,
    pub items: Vec<NetworkItem>,
}

/// Only changed fields are sent; the RoomInfo/Connected fields we don't track are ignored.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomUpdate {
    /// May be partial: newly checked locations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_locations: Option<Vec<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub players: Option<Vec<NetworkPlayer>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint_points: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameData {
    pub item_name_to_id: BTreeMap<String, i64>,
    pub location_name_to_id: BTreeMap<String, i64>,
    pub checksum: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataPackageObject {
    pub games: BTreeMap<String, GameData>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataPackage {
    pub data: DataPackageObject,
}

/// One entry of the `_read_hints_{team}_{slot}` list (NetUtils `Hint`, sent with `"class": "Hint"`).
/// `status` is a `HintStatus`: 0 unspecified, 10 no priority, 20 avoid, 30 priority, 40 found.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Hint {
    pub receiving_player: i64,
    pub finding_player: i64,
    pub location: i64,
    pub item: i64,
    pub found: bool,
    #[serde(default)]
    pub entrance: String,
    #[serde(default)]
    pub item_flags: i64,
    #[serde(default)]
    pub status: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Retrieved {
    /// Missing keys come back as `null`.
    pub keys: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SetReply {
    pub key: String,
    pub value: Value,
    /// Absent on `_read_` keys (and on server-pushed hint/client-status updates).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Bounced {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub teams: Option<Vec<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub games: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<Vec<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// One `JSONMessagePart`. `type` absent means plain text; ids arrive as strings in `text`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct JsonPart {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// `NetworkItem` flags, on `item_id`/`item_name` parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    /// Item or location owner on `item_id`/`location_id` parts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub player: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint_status: Option<i64>,
}

/// `PrintJSON`. Which optional fields are set depends on `type` (ItemSend, Hint, Join, Chat, …).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PrintJson {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    pub data: Vec<JsonPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiving: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<NetworkItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub countdown: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

/// Server → client packet. Commands we don't model (LocationInfo, InvalidPacket, …) and
/// PrintJSON packets that don't parse are kept whole in `Other`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "cmd")]
pub enum ServerMessage {
    RoomInfo(RoomInfo),
    ConnectionRefused(ConnectionRefused),
    Connected(Connected),
    ReceivedItems(ReceivedItems),
    RoomUpdate(RoomUpdate),
    DataPackage(DataPackage),
    Retrieved(Retrieved),
    SetReply(SetReply),
    Bounced(Bounced),
    #[serde(rename = "PrintJSON")]
    PrintJson(PrintJson),
    #[serde(untagged)]
    Other(Value),
}

impl ServerMessage {
    /// Parses one inbound frame. An unknown `cmd` or a malformed PrintJSON becomes
    /// [`ServerMessage::Other`]; any other known command with malformed arguments fails the frame.
    pub fn parse_frame(text: &str) -> serde_json::Result<Vec<ServerMessage>> {
        let packets: Vec<Value> = serde_json::from_str(text)?;
        packets.into_iter().map(Self::from_packet).collect()
    }

    fn from_packet(v: Value) -> serde_json::Result<ServerMessage> {
        use serde_json::from_value as f;
        let cmd = v.get("cmd").and_then(Value::as_str).unwrap_or_default();
        Ok(match cmd {
            "RoomInfo" => Self::RoomInfo(f(v)?),
            "ConnectionRefused" => Self::ConnectionRefused(f(v)?),
            "Connected" => Self::Connected(f(v)?),
            "ReceivedItems" => Self::ReceivedItems(f(v)?),
            "RoomUpdate" => Self::RoomUpdate(f(v)?),
            "DataPackage" => Self::DataPackage(f(v)?),
            "Retrieved" => Self::Retrieved(f(v)?),
            "SetReply" => Self::SetReply(f(v)?),
            "Bounced" => Self::Bounced(f(v)?),
            // Chat is cosmetic: a PrintJSON we can't read must not drop the frame's state.
            "PrintJSON" => match PrintJson::deserialize(&v) {
                Ok(p) => Self::PrintJson(p),
                Err(_) => Self::Other(v),
            },
            _ => Self::Other(v),
        })
    }
}

/// `Debug` hides the password.
#[derive(Clone, PartialEq, Serialize)]
pub struct Connect {
    /// Always sent: the server rejects a Connect without the key. Empty when there is none.
    pub password: String,
    pub game: String,
    pub name: String,
    pub uuid: String,
    pub version: Version,
    pub items_handling: i64,
    pub tags: Vec<String>,
    pub slot_data: bool,
}

impl std::fmt::Debug for Connect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connect")
            .field("password", &"<redacted>")
            .field("name", &self.name)
            .field("tags", &self.tags)
            .finish_non_exhaustive()
    }
}

impl Connect {
    /// Connect as a tracker: all items, Tracker + NoText, no game, with slot_data.
    pub fn tracker(name: &str, password: &str, uuid: &str) -> Self {
        Connect {
            password: password.to_owned(),
            game: String::new(),
            name: name.to_owned(),
            uuid: uuid.to_owned(),
            version: CLIENT_VERSION,
            items_handling: 0b111,
            tags: vec!["Tracker".into(), "NoText".into()],
            slot_data: true,
        }
    }

    /// The lean Tracker connection for slots only shown in the overview: no items, no slot_data.
    pub fn status(name: &str, password: &str, uuid: &str) -> Self {
        Connect {
            items_handling: 0,
            slot_data: false,
            ..Self::tracker(name, password, uuid)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetDataPackage {
    /// Always sent: a 0.6.8 server answers a request without `games` with no games at all.
    pub games: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Get {
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SetNotify {
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DataStorageOperation {
    /// `replace`, `default`, `add`, `or`, … (see the protocol doc's DataStorageOperation table).
    pub operation: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Set {
    pub key: String,
    pub default: Value,
    pub want_reply: bool,
    pub operations: Vec<DataStorageOperation>,
}

/// Client → server packet.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "cmd")]
pub enum ClientMessage {
    Connect(Connect),
    GetDataPackage(GetDataPackage),
    Get(Get),
    SetNotify(SetNotify),
    Set(Set),
    Say { text: String },
}

/// Serialises packets as one frame (a JSON array).
pub fn encode_frame(msgs: &[ClientMessage]) -> String {
    serde_json::to_string(msgs).expect("client packets always serialise")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Parses one packet, then checks it survives serialise → parse unchanged.
    fn round_trip(packet: Value) -> ServerMessage {
        let frame = json!([packet]).to_string();
        let mut msgs = ServerMessage::parse_frame(&frame).unwrap();
        assert_eq!(msgs.len(), 1);
        let msg = msgs.remove(0);
        let again = ServerMessage::parse_frame(&json!([msg]).to_string()).unwrap();
        assert_eq!(again, vec![msg.clone()]);
        msg
    }

    #[test]
    fn room_info() {
        let msg = round_trip(json!({
            "cmd": "RoomInfo",
            "password": false,
            "games": ["Archipelago", "Pokemon Emerald"],
            "tags": ["AP"],
            "version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "generator_version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
            "permissions": {"release": 1, "remaining": 2, "collect": 6},
            "hint_cost": 10,
            "location_check_points": 1,
            "datapackage_checksums": {"Pokemon Emerald": "abc123"},
            "seed_name": "12345",
            "time": 1766000000.5
        }));
        let ServerMessage::RoomInfo(r) = msg else {
            panic!("{msg:?}")
        };
        assert_eq!(r.version, CLIENT_VERSION);
        assert_eq!(r.permissions["collect"], 6);
        assert_eq!(r.datapackage_checksums["Pokemon Emerald"], "abc123");
    }

    #[test]
    fn connection_refused() {
        let msg = round_trip(json!({"cmd": "ConnectionRefused", "errors": ["InvalidSlot"]}));
        assert_eq!(
            msg,
            ServerMessage::ConnectionRefused(ConnectionRefused {
                errors: vec!["InvalidSlot".into()]
            })
        );
        let msg = round_trip(json!({"cmd": "ConnectionRefused"}));
        assert_eq!(
            msg,
            ServerMessage::ConnectionRefused(ConnectionRefused { errors: vec![] })
        );
    }

    #[test]
    fn connected_keeps_slot_data_numbers_and_slot_info_keys() {
        let msg = round_trip(json!({
            "cmd": "Connected",
            "team": 0,
            "slot": 4,
            "players": [{"team": 0, "slot": 4, "alias": "Gravi", "name": "Gravi_Emerald", "class": "NetworkPlayer"}],
            "missing_locations": [3860001, 3860002],
            "checked_locations": [3860000],
            "slot_info": {"4": {"name": "Gravi_Emerald", "game": "Pokemon Emerald", "type": 1, "group_members": [], "class": "NetworkSlot"}},
            "hint_points": 3,
            "slot_data": {"goal": 0, "ratio": 1.5, "nested": {"big": 9007199254740991_i64}}
        }));
        let ServerMessage::Connected(c) = msg else {
            panic!("{msg:?}")
        };
        assert_eq!(c.slot, 4);
        assert_eq!(c.players[0].name, "Gravi_Emerald");
        assert_eq!(c.slot_info[&4].game, "Pokemon Emerald");
        assert_eq!(c.slot_info[&4].slot_type, 1);
        assert_eq!(c.checked_locations, vec![3860000]);
        let sd = c.slot_data.unwrap();
        assert!(sd["goal"].is_i64());
        assert!(sd["ratio"].is_f64());
        assert_eq!(sd["nested"]["big"].as_i64(), Some(9007199254740991));
    }

    #[test]
    fn received_items_with_and_without_class() {
        let msg = round_trip(json!({
            "cmd": "ReceivedItems",
            "index": 0,
            "items": [
                {"item": 1, "location": 1, "player": 1, "flags": 1, "class": "NetworkItem"},
                {"item": 3, "location": -2, "player": 0, "flags": 0}
            ]
        }));
        let ServerMessage::ReceivedItems(r) = msg else {
            panic!("{msg:?}")
        };
        assert_eq!(r.index, 0);
        assert_eq!(
            r.items[1],
            NetworkItem {
                item: 3,
                location: -2,
                player: 0,
                flags: 0
            }
        );
    }

    #[test]
    fn room_update_partial_ignores_unmodelled_fields() {
        let msg = round_trip(json!({
            "cmd": "RoomUpdate",
            "checked_locations": [3860005],
            "permissions": {"release": 0}
        }));
        assert_eq!(
            msg,
            ServerMessage::RoomUpdate(RoomUpdate {
                checked_locations: Some(vec![3860005]),
                ..Default::default()
            })
        );
    }

    #[test]
    fn data_package() {
        let msg = round_trip(json!({
            "cmd": "DataPackage",
            "data": {"games": {"Pokemon Emerald": {
                "item_name_to_id": {"Potion": 13},
                "location_name_to_id": {"Route 101 - Item": 3860000},
                "checksum": "abc123"
            }}}
        }));
        let ServerMessage::DataPackage(d) = msg else {
            panic!("{msg:?}")
        };
        let g = &d.data.games["Pokemon Emerald"];
        assert_eq!(g.item_name_to_id["Potion"], 13);
        assert_eq!(g.checksum, "abc123");
    }

    #[test]
    fn retrieved_and_set_reply() {
        let msg = round_trip(json!({
            "cmd": "Retrieved",
            "keys": {"pokemon_emerald_events_0_4": 5, "missing": null},
            "extra_arg": "passed along"
        }));
        let ServerMessage::Retrieved(r) = msg else {
            panic!("{msg:?}")
        };
        assert!(r.keys["pokemon_emerald_events_0_4"].is_i64());
        assert!(r.keys["missing"].is_null());

        let msg = round_trip(json!({
            "cmd": "SetReply", "key": "k", "value": 7, "original_value": 3, "slot": 4
        }));
        assert_eq!(
            msg,
            ServerMessage::SetReply(SetReply {
                key: "k".into(),
                value: json!(7),
                original_value: Some(json!(3)),
                slot: Some(4)
            })
        );
        // Server-pushed hint updates carry neither original_value nor slot, and values may hold
        // objects we don't model.
        let msg = round_trip(json!({
            "cmd": "SetReply", "key": "_read_hints_0_4",
            "value": [{"receiving_player": 4, "finding_player": 1, "location": 9, "item": 2,
                       "found": false, "entrance": "", "item_flags": 1, "status": 0, "class": "Hint"}]
        }));
        let ServerMessage::SetReply(s) = msg else {
            panic!("{msg:?}")
        };
        assert_eq!(s.original_value, None);
        assert_eq!(s.value[0]["class"], "Hint");
    }

    #[test]
    fn bounced() {
        let msg = round_trip(json!({
            "cmd": "Bounced", "tags": ["DeathLink"],
            "data": {"time": 1766000000.25, "source": "Gravi"}
        }));
        let ServerMessage::Bounced(b) = msg else {
            panic!("{msg:?}")
        };
        assert_eq!(b.tags, Some(vec!["DeathLink".into()]));
        assert_eq!(b.data.unwrap()["source"], "Gravi");
    }

    #[test]
    fn unknown_cmd_is_other_and_rest_of_frame_parses() {
        let frame = r#"[
            {"cmd": "PrintJSON", "type": "Join", "data": [{"text": "hi"}]},
            {"cmd": "ReceivedItems", "index": 1, "items": []},
            {"cmd": "LocationInfo", "locations": []}
        ]"#;
        let msgs = ServerMessage::parse_frame(frame).unwrap();
        assert_eq!(msgs.len(), 3);
        assert!(
            matches!(&msgs[0], ServerMessage::PrintJson(p) if p.kind.as_deref() == Some("Join"))
        );
        assert!(matches!(&msgs[1], ServerMessage::ReceivedItems(r) if r.index == 1));
        assert!(matches!(&msgs[2], ServerMessage::Other(v) if v["cmd"] == "LocationInfo"));
        // Other serialises back to the packet as received.
        assert_eq!(json!(msgs[2])["locations"], json!([]));
    }

    /// PrintJSON shapes as MultiServer.py 0.6.8 sends them.
    #[test]
    fn print_json_shapes() {
        let item = json!({"item": 13, "location": 3860000, "player": 4, "flags": 1, "class": "NetworkItem"});
        let send = round_trip(json!({
            "cmd": "PrintJSON", "type": "ItemSend", "receiving": 1, "item": item,
            "data": [
                {"text": "4", "type": "player_id"}, {"text": " sent "},
                {"text": "13", "type": "item_id", "player": 1, "flags": 1},
                {"text": " to "}, {"text": "1", "type": "player_id"}, {"text": " ("},
                {"text": "3860000", "type": "location_id", "player": 4}, {"text": ")"}
            ]
        }));
        let ServerMessage::PrintJson(p) = send else {
            panic!("{send:?}")
        };
        assert_eq!(p.kind.as_deref(), Some("ItemSend"));
        assert_eq!(p.receiving, Some(1));
        assert_eq!(p.item.as_ref().unwrap().player, 4);
        assert_eq!(p.data.len(), 8);
        assert_eq!(
            p.data[2],
            JsonPart {
                kind: Some("item_id".into()),
                text: Some("13".into()),
                flags: Some(1),
                player: Some(1),
                ..Default::default()
            }
        );
        assert_eq!(p.data[1].kind, None);

        let self_find = round_trip(json!({
            "cmd": "PrintJSON", "type": "ItemSend", "receiving": 4, "item": item,
            "data": [
                {"text": "4", "type": "player_id"}, {"text": " found their "},
                {"text": "13", "type": "item_id", "player": 4, "flags": 1}, {"text": " ("},
                {"text": "3860000", "type": "location_id", "player": 4}, {"text": ")"}
            ]
        }));
        assert!(matches!(self_find, ServerMessage::PrintJson(p) if p.receiving == Some(4)));

        let hint = round_trip(json!({
            "cmd": "PrintJSON", "type": "Hint", "receiving": 4, "found": false, "item": item,
            "data": [
                {"text": "[Hint]: "}, {"text": "4", "type": "player_id"}, {"text": "'s "},
                {"text": "13", "type": "item_id", "player": 4, "flags": 1},
                {"text": " is at "}, {"text": "1", "type": "location_id", "player": 1},
                {"text": " in "}, {"text": "1", "type": "player_id"}, {"text": "'s World"},
                {"text": ". "}, {"text": "(not found)", "type": "hint_status", "hint_status": 0}
            ]
        }));
        let ServerMessage::PrintJson(p) = hint else {
            panic!("{hint:?}")
        };
        assert_eq!(p.found, Some(false));
        assert_eq!(p.data[10].hint_status, Some(0));

        let simple = [
            json!({"cmd": "PrintJSON", "type": "Join", "team": 0, "slot": 4,
                   "tags": ["Tracker"],
                   "data": [{"text": "G (Team #1) tracking Pokemon Emerald has joined. Client(0.6.8), ['Tracker']."}]}),
            json!({"cmd": "PrintJSON", "type": "Part", "team": 0, "slot": 4,
                   "data": [{"text": "G (Team #1) has left the game."}]}),
            json!({"cmd": "PrintJSON", "type": "Chat", "team": 0, "slot": 1, "message": "hello",
                   "data": [{"text": "C: hello"}]}),
            json!({"cmd": "PrintJSON", "type": "ServerChat", "message": "hi",
                   "data": [{"text": "(Server): hi"}]}),
            json!({"cmd": "PrintJSON", "type": "Countdown", "countdown": 3,
                   "data": [{"text": "[Server]: Starting countdown of 3s"}]}),
            json!({"cmd": "PrintJSON", "type": "CommandResult",
                   "data": [{"text": "x", "type": "color", "color": "red"}]}),
            json!({"cmd": "PrintJSON", "type": "Goal", "team": 0, "slot": 4,
                   "data": [{"text": "G (Team #1) has completed their goal."}]}),
        ];
        for packet in simple {
            let msg = round_trip(packet.clone());
            let ServerMessage::PrintJson(p) = msg else {
                panic!("{msg:?}")
            };
            assert_eq!(p.kind.as_deref(), packet["type"].as_str());
            assert_eq!(p.slot, packet["slot"].as_i64());
            assert_eq!(p.message.as_deref(), packet["message"].as_str());
            assert_eq!(p.countdown, packet["countdown"].as_i64());
        }
    }

    #[test]
    fn malformed_print_json_is_other_and_rest_of_frame_parses() {
        let frame = r#"[
            {"cmd": "PrintJSON", "type": "ItemSend", "data": "not a list"},
            {"cmd": "ReceivedItems", "index": 1, "items": []}
        ]"#;
        let msgs = ServerMessage::parse_frame(frame).unwrap();
        assert!(matches!(&msgs[0], ServerMessage::Other(v) if v["data"] == "not a list"));
        assert!(matches!(&msgs[1], ServerMessage::ReceivedItems(r) if r.index == 1));
    }

    #[test]
    fn say_serialises() {
        assert_eq!(
            encode_frame(&[ClientMessage::Say {
                text: "hello".into()
            }]),
            r#"[{"cmd":"Say","text":"hello"}]"#
        );
    }

    #[test]
    fn malformed_known_cmd_fails_frame() {
        assert!(ServerMessage::parse_frame(r#"[{"cmd": "ReceivedItems", "index": "x"}]"#).is_err());
        assert!(ServerMessage::parse_frame(r#"{"cmd": "RoomInfo"}"#).is_err());
    }

    #[test]
    fn tracker_connect_asks_for_items_and_slot_data() {
        let frame = encode_frame(&[ClientMessage::Connect(Connect::tracker(
            "Gravi_Emerald",
            "",
            "0123abcd",
        ))]);
        let v: Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(
            v,
            json!([{
                "cmd": "Connect",
                "password": "",
                "game": "",
                "name": "Gravi_Emerald",
                "uuid": "0123abcd",
                "version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
                "items_handling": 7,
                "tags": ["Tracker", "NoText"],
                "slot_data": true
            }])
        );
    }

    #[test]
    fn status_connect_asks_for_no_items_and_no_slot_data() {
        let v = json!(ClientMessage::Connect(Connect::status("Bob", "pw", "u1")));
        assert_eq!(
            v,
            json!({
                "cmd": "Connect",
                "password": "pw",
                "game": "",
                "name": "Bob",
                "uuid": "u1",
                "version": {"major": 0, "minor": 6, "build": 8, "class": "Version"},
                "items_handling": 0,
                "tags": ["Tracker", "NoText"],
                "slot_data": false
            })
        );
    }

    #[test]
    fn data_storage_and_data_package_requests() {
        let frame = encode_frame(&[
            ClientMessage::GetDataPackage(GetDataPackage {
                games: vec!["Pokemon Emerald".into()],
            }),
            ClientMessage::Get(Get {
                keys: vec!["a".into()],
            }),
            ClientMessage::SetNotify(SetNotify {
                keys: vec!["a".into()],
            }),
            ClientMessage::Set(Set {
                key: "a".into(),
                default: json!(0),
                want_reply: true,
                operations: vec![
                    DataStorageOperation {
                        operation: "replace".into(),
                        value: json!(4),
                    },
                    DataStorageOperation {
                        operation: "or".into(),
                        value: json!(2),
                    },
                ],
            }),
        ]);
        let v: Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(
            v,
            json!([
                {"cmd": "GetDataPackage", "games": ["Pokemon Emerald"]},
                {"cmd": "Get", "keys": ["a"]},
                {"cmd": "SetNotify", "keys": ["a"]},
                {"cmd": "Set", "key": "a", "default": 0, "want_reply": true, "operations": [
                    {"operation": "replace", "value": 4},
                    {"operation": "or", "value": 2}
                ]}
            ])
        );
        assert!(v[3]["operations"][0]["value"].is_i64());
    }
}
