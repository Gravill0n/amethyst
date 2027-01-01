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
    let mut left = MAX_LINE_CHARS;
    let parts = p
        .data
        .iter()
        .take(MAX_PARTS)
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
            let text = truncate(text, left.min(MAX_PART_CHARS));
            left -= text.chars().count();
            ChatPart {
                kind,
                text,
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
        kind: truncate(p.kind.clone().unwrap_or_default(), MAX_PART_CHARS),
        parts,
        item_send,
    }
}

/// Whether `p` is taken from `roster`'s connection even if lines to everyone are taken from another
/// one. `MultiServer.py` at tag 0.6.8: `notify_hints` and `notify_client` send hints and command
/// answers to the concerned slots only. Your own `Chat` line goes to everyone, but on your connection
/// it comes before its answer.
pub fn is_own(p: &PrintJson, roster: &SlotState) -> bool {
    match p.kind.as_deref() {
        Some("Hint" | "CommandResult" | "AdminCommandResult") => true,
        Some("Chat") => p.slot == Some(roster.slot) && p.team == Some(roster.team),
        _ => false,
    }
}

/// The names of those of your slots (`mine`) that `p`, received by `roster`'s slot, is about: who
/// sends and who receives an item (every member, for an item-link group), who reached a goal,
/// released or collected, who got a command's answer.
pub fn concerned(p: &PrintJson, roster: &SlotState, mine: &BTreeSet<i64>) -> BTreeSet<String> {
    let about = match p.kind.as_deref() {
        // The same numbers are other players there.
        _ if p.team.is_some_and(|t| t != roster.team) => [None, None],
        Some("ItemSend" | "Hint" | "ItemCheat") => [p.item.as_ref().map(|i| i.player), p.receiving],
        Some("Goal" | "Release" | "Collect") => [p.slot, None],
        Some("CommandResult" | "AdminCommandResult") => [Some(roster.slot), None],
        _ => [None, None],
    };
    let info = |n: &i64| roster.slot_info.get(n);
    let members = (about.iter().flatten())
        .filter_map(info)
        .flat_map(|s| &s.group_members);
    (about.iter().flatten().chain(members))
        .filter(|n| mine.contains(n))
        .filter_map(info)
        .map(|s| s.name.clone())
        .collect()
}

/// Longest chat part text kept, in chars.
const MAX_PART_CHARS: usize = 1000;

/// Most parts kept of a line, and most chars of them all. The server's own lines have up to about 15
/// parts, and its long answers (`!missing`) come as one `PrintJSON` per line.
const MAX_PARTS: usize = 200;
const MAX_LINE_CHARS: usize = 10_000;

fn truncate(mut text: String, max: usize) -> String {
    if let Some((i, _)) = text.char_indices().nth(max) {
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
    fn a_line_is_about_your_slots_that_it_names() {
        let mut roster = roster();
        roster.slot_info.insert(
            6,
            NetworkSlot {
                name: "Links".into(),
                game: "Clique".into(),
                slot_type: 2,
                group_members: vec![1, 5],
            },
        );
        let about = |v: Value| -> String {
            let slots = concerned(&print(v), &roster, &BTreeSet::from([1, 4]));
            slots.into_iter().collect::<Vec<_>>().join(",")
        };
        let item = |kind: &str, from: i64, to: i64| {
            json!({"type": kind, "receiving": to, "data": [],
                "item": {"item": 13, "location": 101, "player": from}})
        };
        for kind in ["ItemSend", "Hint", "ItemCheat"] {
            assert_eq!(about(item(kind, 4, 1)), "C,G", "{kind}");
            assert_eq!(about(item(kind, 5, 4)), "G", "{kind}");
            assert_eq!(about(item(kind, 5, 5)), "", "{kind}");
            // To the group of slots 1 and 5.
            assert_eq!(about(item(kind, 5, 6)), "C", "{kind}");
        }
        for kind in ["Goal", "Release", "Collect"] {
            let of = |team, slot| json!({"type": kind, "team": team, "slot": slot, "data": []});
            assert_eq!(about(of(0, 1)), "C", "{kind}");
            assert_eq!(about(of(0, 5)), "", "{kind}");
            assert_eq!(about(of(1, 1)), "", "{kind}: another team");
        }
        // Received by slot 4.
        for kind in ["CommandResult", "AdminCommandResult"] {
            assert_eq!(about(json!({"type": kind, "data": []})), "G", "{kind}");
        }
        for kind in ["Chat", "Join", "Part", "TagsChanged"] {
            let v = json!({"type": kind, "team": 0, "slot": 4, "data": []});
            assert_eq!(about(v), "", "{kind}");
        }
        assert_eq!(about(json!({"data": []})), "");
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

    #[test]
    fn an_oversized_line_is_cut() {
        let line = |parts: Vec<Value>| {
            let p = print(json!({"type": "k".repeat(5000), "data": parts}));
            render(&p, &names(), &roster(), &BTreeSet::new())
        };
        let many = line(vec![json!({"text": "é"}); 100_000]);
        assert_eq!(many.kind.len(), 1000);
        assert_eq!(many.parts.len(), 200);
        assert!(many.parts.iter().all(|p| p.text == "é"));

        let long = line(vec![json!({"text": "é".repeat(900)}); 200]);
        let sizes: Vec<_> = long.parts.iter().map(|p| p.text.chars().count()).collect();
        assert_eq!(sizes[..12], [vec![900; 11], vec![100]].concat());
        assert_eq!(sizes.iter().sum::<usize>(), 10_000);
    }
}
