//! Item JSON (`toggle`, `progressive`) and the item state the Lua API exposes.
//!
//! Semantics follow PopTracker 0.35.4 (`doc/PACKS.md` "Items", behaviour of
//! `src/core/jsonitem.{h,cpp}`): codes are comma lists matched ASCII
//! case-insensitively, `allow_disabled` defaults to true, and a progressive item
//! with `allow_disabled` exposes an extra "off" stage 0 through `CurrentStage`.

use std::io::{Error, ErrorKind, Result};

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemType {
    Toggle,
    Progressive,
}

#[derive(Debug, Clone)]
pub struct Stage {
    /// Lowercased codes.
    pub codes: Vec<String>,
    /// Whether this stage also provides the codes of the stages before it.
    pub inherit_codes: bool,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub name: String,
    pub kind: ItemType,
    /// Lowercased item-level codes.
    pub codes: Vec<String>,
    pub stages: Vec<Stage>,
    pub allow_disabled: bool,
    /// Click behaviour only; kept for the UI.
    pub loop_stages: bool,
    active: bool,
    stage: usize,
}

/// Parses an items JSON array. Items of unsupported types are skipped and their
/// type names returned in the second vec, so the caller can report them.
pub fn parse_items(text: &str) -> Result<(Vec<Item>, Vec<String>)> {
    let json: Value = serde_json::from_str(text)?;
    let arr = json
        .as_array()
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "items json is not an array"))?;
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    for v in arr {
        let ty = v["type"].as_str().unwrap_or("");
        let kind = match ty {
            "toggle" => ItemType::Toggle,
            "progressive" => ItemType::Progressive,
            _ => {
                skipped.push(ty.to_owned());
                continue;
            }
        };
        let stages: Vec<Stage> = v["stages"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|s| Stage {
                        codes: split_codes(&s["codes"]),
                        inherit_codes: flag(&s["inherit_codes"], true),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let max_stage = stages.len().saturating_sub(1) as i64;
        let stage = v["initial_stage_idx"]
            .as_i64()
            .unwrap_or(0)
            .clamp(0, max_stage) as usize;
        items.push(Item {
            name: v["name"].as_str().unwrap_or("").to_owned(),
            kind,
            codes: split_codes(&v["codes"]),
            stages,
            allow_disabled: kind == ItemType::Toggle || flag(&v["allow_disabled"], true),
            loop_stages: flag(&v["loop"], false),
            active: kind == ItemType::Toggle && flag(&v["initial_active_state"], false),
            stage,
        });
    }
    Ok((items, skipped))
}

/// `"a, b"` → `["a", "b"]`, lowercased.
fn split_codes(v: &Value) -> Vec<String> {
    v.as_str()
        .unwrap_or("")
        .split(',')
        .map(|c| c.trim_matches(' ').to_ascii_lowercase())
        .filter(|c| !c.is_empty())
        .collect()
}

/// JSON bool, or the strings "true"/"false" (any case), else `default`.
fn flag(v: &Value, default: bool) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) if s.eq_ignore_ascii_case("true") => true,
        Value::String(s) if s.eq_ignore_ascii_case("false") => false,
        _ => default,
    }
}

impl Item {
    /// Whether any item-level or stage code equals `code` (ASCII case-insensitive).
    pub fn can_provide(&self, code: &str) -> bool {
        let code = code.to_ascii_lowercase();
        self.codes.contains(&code) || self.stages.iter().any(|s| s.codes.contains(&code))
    }

    /// How many of `code` this item provides right now (0 or 1).
    /// A staged item only provides its current stage's codes (plus earlier ones while
    /// `inherit_codes` holds), never its item-level codes.
    pub fn provider_count(&self, code: &str) -> u32 {
        if !self.can_provide(code) {
            return 0;
        }
        if self.stage >= self.stages.len() {
            return u32::from(self.active);
        }
        if self.allow_disabled && !self.active {
            return 0;
        }
        let code = code.to_ascii_lowercase();
        for s in self.stages[..=self.stage].iter().rev() {
            if s.codes.contains(&code) {
                return 1;
            }
            if !s.inherit_codes {
                break;
            }
        }
        0
    }

    /// Lua `.Active`. PopTracker 0.35.4 returns the raw enabled flag here, even for
    /// items without `allow_disabled` (which still provide their codes).
    pub fn active(&self) -> bool {
        self.active
    }

    /// Lua `.Active = v`; returns whether the state changed.
    pub fn set_active(&mut self, mut v: bool) -> bool {
        if self.has_off_stage() && !v {
            self.stage = 0;
        } else if !self.allow_disabled {
            v = true;
        }
        let changed = self.active != v;
        self.active = v;
        changed
    }

    /// Lua `.CurrentStage`.
    pub fn current_stage(&self) -> i64 {
        if self.has_off_stage() {
            if self.active {
                self.stage as i64 + 1
            } else {
                0
            }
        } else {
            self.stage as i64
        }
    }

    /// Lua `.CurrentStage = v` (clamped to the stages); returns whether the state changed.
    pub fn set_current_stage(&mut self, v: i64) -> bool {
        let mut v = v.max(0);
        let mut active = self.active;
        if self.has_off_stage() {
            active = v > 0;
            v = (v - 1).max(0);
        }
        if !self.stages.is_empty() {
            v = v.min(self.stages.len() as i64 - 1);
        }
        let v = v as usize;
        let changed = self.stage != v || self.active != active;
        self.stage = v;
        self.active = active;
        changed
    }

    /// Progressive items with `allow_disabled` have an implicit "off" stage 0.
    fn has_off_stage(&self) -> bool {
        self.kind == ItemType::Progressive && self.allow_disabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minipack_items() -> (Vec<Item>, Vec<String>) {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/minipack/items/items.json"
        );
        parse_items(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn item(name: &str) -> Item {
        minipack_items()
            .0
            .into_iter()
            .find(|i| i.name == name)
            .unwrap()
    }

    #[test]
    fn unsupported_types_are_reported() {
        let (items, skipped) = minipack_items();
        assert_eq!(items.len(), 5);
        assert_eq!(skipped, ["consumable"]);
    }

    #[test]
    fn toggle_provides_only_when_active() {
        let mut sword = item("Sword");
        assert_eq!(sword.provider_count("sword"), 0);
        assert!(sword.set_active(true));
        assert!(!sword.set_active(true));
        assert_eq!(sword.provider_count("sword"), 1);
        assert_eq!(sword.provider_count("bow"), 0);
    }

    #[test]
    fn initial_active_state_and_trimmed_case_insensitive_codes() {
        let shield = item("Shield");
        assert!(shield.active());
        assert_eq!(shield.provider_count("SHIELD"), 1);
        assert_eq!(shield.provider_count("mirror_shield"), 1);
    }

    #[test]
    fn inherit_codes_provides_earlier_stage_codes() {
        let bow = item("Bow");
        assert_eq!(bow.current_stage(), 1);
        assert_eq!(bow.provider_count("silver_bow"), 1);
        assert_eq!(bow.provider_count("bow"), 1);
    }

    #[test]
    fn inherit_codes_false_does_not_and_item_codes_are_not_provided() {
        let mut mode = item("Mode");
        assert_eq!(mode.current_stage(), 1, "initial_stage_idx is clamped");
        assert_eq!(mode.provider_count("mode_b"), 1);
        assert_eq!(mode.provider_count("mode_a"), 0);
        assert_eq!(mode.provider_count("mode"), 0);
        assert!(mode.can_provide("mode"));
        assert!(mode.set_current_stage(0));
        assert_eq!(mode.provider_count("mode_a"), 1);
        assert!(!mode.set_current_stage(-3));
    }

    #[test]
    fn progressive_with_allow_disabled_has_an_off_stage() {
        let mut gloves = item("Gloves");
        assert_eq!(gloves.current_stage(), 0);
        assert_eq!(gloves.provider_count("glove1"), 0);
        assert!(gloves.set_current_stage(2));
        assert!(gloves.active());
        assert_eq!(gloves.provider_count("glove2"), 1);
        assert_eq!(gloves.provider_count("glove1"), 1);
        assert!(!gloves.set_current_stage(7), "clamped to last stage");
        assert!(gloves.set_active(false));
        assert_eq!(gloves.current_stage(), 0);
        assert!(gloves.set_active(true));
        assert_eq!(gloves.current_stage(), 1, "re-enabling restarts at stage 1");
    }

    #[test]
    fn active_cannot_be_cleared_without_allow_disabled() {
        let mut bow = item("Bow");
        assert!(!bow.active());
        assert!(bow.set_active(false), "forced to true");
        assert!(bow.active());
    }
}
