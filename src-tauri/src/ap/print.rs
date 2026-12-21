//! Turns a `PrintJSON` into a chat line, the way the AP text client renders `JSONMessagePart`s.
//!
//! Source: `docs/network protocol.md` § JSONMessagePart and `kvui.py`/`NetUtils.py`
//! `JSONtoTextParser` at tag 0.6.8. Ids arrive as strings in `text`; `item_id` is named from the
//! game of the part's `player` (the item's owner), `location_id` from the location owner's game.

use std::collections::BTreeSet;

use serde::Serialize;

use super::datapackage::DataPackageCache;
use super::protocol::PrintJson;
use super::session::SlotState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatPartKind {
    Text,
    Player,
    Item,
    Location,
    Entrance,
    HintStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatPart {
    pub kind: ChatPartKind,
    pub text: String,
    /// Item flags on items, the `HintStatus` value on hint statuses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flags: Option<i64>,
    /// A player part naming one of the user's slots.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub mine: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatLine {
    /// The PrintJSON `type` (`ItemSend`, `Chat`, …); empty when absent.
    pub kind: String,
    pub parts: Vec<ChatPart>,
    /// `(sender, receiver)` slots of an `ItemSend`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_send: Option<(i64, i64)>,
}

/// Renders `p` with names from `names` and the room roster in `roster` (team, `players` aliases,
/// `slot_info` names and games). `mine` holds the user's slot numbers.
pub fn render(
    p: &PrintJson,
    names: &DataPackageCache,
    roster: &SlotState,
    mine: &BTreeSet<i64>,
) -> ChatLine {
    let game = |slot: Option<i64>| {
        slot.and_then(|s| roster.slot_info.get(&s))
            .map_or("", |s| s.game.as_str())
    };
    let parts = p
        .data
        .iter()
        .map(|part| {
            let text = part.text.clone().unwrap_or_default();
            let id = text.parse::<i64>().ok();
            let (kind, text, flags, mine) = match part.kind.as_deref() {
                Some("player_id") => match id {
                    Some(slot) => (
                        ChatPartKind::Player,
                        player_name(roster, slot),
                        None,
                        mine.contains(&slot),
                    ),
                    None => (ChatPartKind::Player, text, None, false),
                },
                Some("player_name") => {
                    let own = mine
                        .iter()
                        .any(|s| roster.slot_info.get(s).is_some_and(|i| i.name == text));
                    (ChatPartKind::Player, text, None, own)
                }
                Some("item_id") => {
                    let name = id.map_or(text, |id| names.item_name(game(part.player), id));
                    (ChatPartKind::Item, name, part.flags, false)
                }
                Some("item_name") => (ChatPartKind::Item, text, part.flags, false),
                Some("location_id") => {
                    let name = id.map_or(text, |id| names.location_name(game(part.player), id));
                    (ChatPartKind::Location, name, None, false)
                }
                Some("location_name") => (ChatPartKind::Location, text, None, false),
                Some("entrance_name") => (ChatPartKind::Entrance, text, None, false),
                Some("hint_status") => (ChatPartKind::HintStatus, text, part.hint_status, false),
                // `text`, `color` and types newer than us: plain text.
                _ => (ChatPartKind::Text, text, None, false),
            };
            ChatPart {
                kind,
                text: truncate(text),
                flags,
                mine,
            }
        })
        .collect();
    let item_send = match (p.kind.as_deref(), &p.item, p.receiving) {
        (Some("ItemSend"), Some(item), Some(receiving)) => Some((item.player, receiving)),
        _ => None,
    };
    ChatLine {
        kind: p.kind.clone().unwrap_or_default(),
        parts,
        item_send,
    }
}

/// Longest chat part text kept, in chars.
const MAX_PART_CHARS: usize = 1000;

fn truncate(mut text: String) -> String {
    if let Some((i, _)) = text.char_indices().nth(MAX_PART_CHARS) {
        text.truncate(i);
    }
    text
}

/// The alias on the own team, else the slot name; slot 0 is the server.
fn player_name(roster: &SlotState, slot: i64) -> String {
    if slot == 0 {
        return "Server".into();
    }
    roster
        .players
        .iter()
        .find(|p| p.team == roster.team && p.slot == slot)
        .map(|p| p.alias.clone())
        .or_else(|| roster.slot_info.get(&slot).map(|s| s.name.clone()))
        .unwrap_or_else(|| "Unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ap::protocol::{GameData, NetworkPlayer, NetworkSlot};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;

    fn names() -> DataPackageCache {
        let mut c = DataPackageCache::new(std::path::PathBuf::new());
        let game = |items: Value, locs: Value| -> GameData {
            serde_json::from_value(
                json!({"item_name_to_id": items, "location_name_to_id": locs, "checksum": "x"}),
            )
            .unwrap()
        };
        c.insert(
            "Pokemon Emerald",
            &game(json!({"Potion": 13}), json!({"Route 101": 101})),
        );
        // Same ids, other names: proves the owner's game is used.
        c.insert(
            "Clique",
            &game(json!({"Button": 13}), json!({"Press": 101})),
        );
        c.insert(
            "Archipelago",
            &game(json!({"Nothing": -1}), json!({"Cheat Console": -1})),
        );
        c
    }

    fn roster() -> SlotState {
        let slot = |name: &str, game: &str| NetworkSlot {
            name: name.into(),
            game: game.into(),
            slot_type: 1,
            group_members: vec![],
        };
        let player = |team, slot, alias: &str, name: &str| NetworkPlayer {
            team,
            slot,
            alias: alias.into(),
            name: name.into(),
        };
        SlotState {
            team: 0,
            slot: 4,
            game: "Pokemon Emerald".into(),
            slot_data: Value::Null,
            checked: BTreeSet::new(),
            missing: BTreeSet::new(),
            slot_info: BTreeMap::from([
                (1, slot("C", "Clique")),
                (4, slot("G", "Pokemon Emerald")),
                (5, slot("H", "Clique")),
            ]),
            players: vec![
                player(0, 1, "Cee", "C"),
                player(0, 4, "G", "G"),
                // Other team's alias for slot 5 must not leak in.
                player(1, 5, "Other", "H"),
            ],
        }
    }

    fn print(v: Value) -> PrintJson {
        serde_json::from_value(v).unwrap()
    }

    fn texts(l: &ChatLine) -> Vec<(ChatPartKind, &str, Option<i64>, bool)> {
        l.parts
            .iter()
            .map(|p| (p.kind, p.text.as_str(), p.flags, p.mine))
            .collect()
    }

    #[test]
    fn item_send_names_from_owner_games() {
        use ChatPartKind::*;
        let p = print(json!({
            "type": "ItemSend", "receiving": 1,
            "item": {"item": 13, "location": 101, "player": 4, "flags": 1},
            "data": [
                {"text": "4", "type": "player_id"}, {"text": " sent "},
                {"text": "13", "type": "item_id", "player": 1, "flags": 1},
                {"text": " to "}, {"text": "1", "type": "player_id"}, {"text": " ("},
                {"text": "101", "type": "location_id", "player": 4}, {"text": ")"}
            ]
        }));
        let l = render(&p, &names(), &roster(), &BTreeSet::from([4]));
        assert_eq!(l.kind, "ItemSend");
        assert_eq!(l.item_send, Some((4, 1)));
        assert_eq!(
            texts(&l),
            vec![
                (Player, "G", None, true),
                (Text, " sent ", None, false),
                (Item, "Button", Some(1), false),
                (Text, " to ", None, false),
                (Player, "Cee", None, false),
                (Text, " (", None, false),
                (Location, "Route 101", None, false),
                (Text, ")", None, false),
            ]
        );
        assert_eq!(
            json!(l)["parts"][0],
            json!({"kind": "player", "text": "G", "mine": true})
        );
        assert_eq!(json!(l)["item_send"], json!([4, 1]));
    }

    #[test]
    fn fallbacks_and_other_part_types() {
        use ChatPartKind::*;
        let p = print(json!({
            "type": "Hint",
            "data": [
                {"text": "0", "type": "player_id"},
                {"text": "5", "type": "player_id"},
                {"text": "9", "type": "player_id"},
                {"text": "99", "type": "item_id", "player": 4, "flags": 4},
                {"text": "-1", "type": "location_id", "player": 9},
                {"text": "G", "type": "player_name"},
                {"text": "Sword", "type": "item_name", "flags": 2},
                {"text": "Cave", "type": "location_name"},
                {"text": "Door", "type": "entrance_name"},
                {"text": "(found)", "type": "hint_status", "hint_status": 40},
                {"text": "red", "type": "color", "color": "red"},
                {"type": "something_new"}
            ]
        }));
        let l = render(&p, &names(), &roster(), &BTreeSet::from([4]));
        assert_eq!(l.item_send, None);
        assert_eq!(
            texts(&l),
            vec![
                (Player, "Server", None, false),
                (Player, "H", None, false),
                (Player, "Unknown", None, false),
                (Item, "Unknown", Some(4), false),
                (Location, "Cheat Console", None, false),
                (Player, "G", None, true),
                (Item, "Sword", Some(2), false),
                (Location, "Cave", None, false),
                (Entrance, "Door", None, false),
                (HintStatus, "(found)", Some(40), false),
                (Text, "red", None, false),
                (Text, "", None, false),
            ]
        );
        assert_eq!(json!(l)["parts"][9]["kind"], "hint_status");
    }

    #[test]
    fn self_find_item_send() {
        let p = print(json!({
            "type": "ItemSend", "receiving": 4,
            "item": {"item": 13, "location": 101, "player": 4, "flags": 0},
            "data": [{"text": "4", "type": "player_id"}, {"text": " found their "},
                     {"text": "13", "type": "item_id", "player": 4, "flags": 0}]
        }));
        let l = render(&p, &names(), &roster(), &BTreeSet::new());
        assert_eq!(l.item_send, Some((4, 4)));
        assert_eq!(l.parts[2].text, "Potion");
        assert!(!l.parts[0].mine);
    }

    #[test]
    fn long_parts_are_truncated_on_char_boundaries() {
        let long = "é".repeat(1500);
        let p = print(json!({"type": "Chat", "data": [
            {"text": long}, {"text": "x".repeat(1000)}, {"text": "short"}
        ]}));
        let l = render(&p, &names(), &roster(), &BTreeSet::new());
        assert_eq!(l.parts[0].text, "é".repeat(1000));
        assert_eq!(l.parts[1].text.len(), 1000);
        assert_eq!(l.parts[2].text, "short");
    }
}
