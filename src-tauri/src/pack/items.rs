//! Item JSON (`toggle`, `progressive`, `progressive_toggle`, `static`, `consumable`,
//! `composite_toggle`) and the item state the Lua API exposes.
//!
//! Semantics follow PopTracker 0.35.4 (`doc/PACKS.md` "Items", behaviour of
//! `src/core/jsonitem.{h,cpp}`): codes are comma lists matched ASCII
//! case-insensitively, `allow_disabled` defaults to true, and a progressive item
//! with `allow_disabled` exposes an extra "off" stage 0 through `CurrentStage`.
//! A composite toggle's state is linked to its left/right items by the tracker
//! (`lua/tracker.rs`); here it is just a 4-stage item whose stage bits are left/right.

use std::io::{Error, ErrorKind, Result};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A click on an item (PopTracker `BaseItem::Action`, baseitem.h:27-34). Mouse buttons
/// map as left = Primary, middle = Toggle, right = Secondary, back = Prev, forward = Next
/// (trackerview.cpp:234-247).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Primary,
    Toggle,
    Secondary,
    Prev,
    Next,
}

/// An item's raw state, pinned by a manual click (PopTracker's saved `state`/`count`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemPin {
    pub active: bool,
    pub stage: usize,
    pub count: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemType {
    Toggle,
    Progressive,
    ProgressiveToggle,
    Static,
    Consumable,
    CompositeToggle,
}

impl ItemType {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "toggle" => Self::Toggle,
            "progressive" => Self::Progressive,
            "progressive_toggle" => Self::ProgressiveToggle,
            "static" => Self::Static,
            "consumable" => Self::Consumable,
            "composite_toggle" => Self::CompositeToggle,
            _ => return None,
        })
    }

    /// Lua `.Type` (PopTracker `BaseItem::Type2Str`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Progressive => "progressive",
            Self::ProgressiveToggle => "progressive_toggle",
            Self::Static => "static",
            Self::Consumable => "consumable",
            Self::CompositeToggle => "composite_toggle",
        }
    }
}

/// Image path plus mods for the enabled and disabled look (UI only, read via `.Icon`).
#[derive(Debug, Clone, Default)]
pub struct Images {
    img: String,
    disabled_img: String,
    /// Comma-joined, spaces trimmed.
    img_mods: String,
    disabled_img_mods: String,
}

impl Images {
    /// `item`: item-level images, whose disabled mods default to `@disabled` alone
    /// when there are no mods (a stage gets `,@disabled`; jsonitem.cpp:73-78, 167).
    fn parse(v: &Value, item: bool) -> Self {
        let img = v["img"].as_str().unwrap_or("").to_owned();
        let img_mods = v["img_mods"].as_str().unwrap_or("");
        let disabled_default = if item && img_mods.is_empty() {
            "@disabled".to_owned()
        } else {
            format!("{img_mods},@disabled")
        };
        Self {
            disabled_img: v["disabled_img"].as_str().unwrap_or(&img).to_owned(),
            img,
            img_mods: join_mods(img_mods),
            disabled_img_mods: join_mods(
                v["disabled_img_mods"].as_str().unwrap_or(&disabled_default),
            ),
        }
    }

    /// `path` or `path:mod1,mod2`.
    fn icon(&self, enabled: bool) -> String {
        let (img, mods) = if enabled {
            (&self.img, &self.img_mods)
        } else {
            (&self.disabled_img, &self.disabled_img_mods)
        };
        if mods.is_empty() {
            img.clone()
        } else {
            format!("{img}:{mods}")
        }
    }
}

/// PopTracker `commasplit` joined back: trims spaces around entries, drops a trailing empty one.
fn join_mods(s: &str) -> String {
    let mut parts: Vec<&str> = s.split(',').map(|m| m.trim_matches(' ')).collect();
    if parts.last() == Some(&"") {
        parts.pop();
    }
    parts.join(",")
}

#[derive(Debug, Clone)]
pub struct Stage {
    /// Lowercased codes.
    pub codes: Vec<String>,
    /// Whether this stage also provides the codes of the stages before it.
    pub inherit_codes: bool,
    images: Images,
}

impl Stage {
    fn parse(s: &Value) -> Self {
        Stage {
            codes: split_codes(&s["codes"]),
            inherit_codes: flag(&s["inherit_codes"], true),
            images: Images::parse(s, false),
        }
    }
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
    /// Lua `.MinCount`/`.MaxCount`; `max_count < min_count` means no maximum.
    pub min_count: i64,
    pub max_count: i64,
    /// Lua `.Increment`/`.Decrement`: consumable click steps.
    pub increment: i64,
    pub decrement: i64,
    /// Lua `.BadgeText`/`.BadgeTextColor` (UI only).
    pub badge_text: String,
    pub badge_text_color: String,
    /// JSON `overlay_background`, `overlay_align` and `overlay_font_size` (else
    /// `badge_font_size`); Lua `:SetOverlayAlign`/`:SetOverlayFontSize` (UI only).
    pub overlay_background: String,
    pub overlay_align: String,
    pub overlay_font_size: i64,
    images: Images,
    /// Lua `.Icon = ...` override (`nil` stores an empty override).
    icon_override: Option<String>,
    active: bool,
    stage: usize,
    count: i64,
}

/// Parses an items JSON array. Items of unsupported types are skipped and their
/// type names returned in the second vec, so the caller can report them.
/// Defaults and per-type rules follow `JsonItem::FromJSON` (jsonitem.cpp:50-140).
pub fn parse_items(json: &Value) -> Result<(Vec<Item>, Vec<String>)> {
    let arr = json
        .as_array()
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "items json is not an array"))?;
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    for v in arr {
        let ty = v["type"].as_str().unwrap_or("");
        let Some(kind) = ItemType::parse(ty) else {
            skipped.push(ty.to_owned());
            continue;
        };
        let mut stages: Vec<Stage> = v["stages"]
            .as_array()
            .map(|a| a.iter().map(Stage::parse).collect())
            .unwrap_or_default();
        let mut active = false;
        if kind == ItemType::CompositeToggle
            && let Some(images) = v["images"].as_array()
        {
            // Stage n is "left = bit 0, right = bit 1"; its codes are the part codes.
            let left = v["item_left"].as_str().unwrap_or("");
            let right = v["item_right"].as_str().unwrap_or("");
            for n in 0..4 {
                let image = images.iter().find(|i| {
                    flag(&i["left"], false) == (n & 1 != 0)
                        && flag(&i["right"], false) == (n & 2 != 0)
                });
                if let Some(image) = image {
                    let codes = match n {
                        3 => format!("{left},{right}"),
                        2 => right.to_owned(),
                        _ => left.to_owned(),
                    };
                    stages.push(Stage {
                        codes: split_codes(&Value::String(codes)),
                        inherit_codes: false,
                        images: Images::parse(image, false),
                    });
                }
            }
            active = true;
        }
        let allow_disabled = match kind {
            ItemType::Toggle | ItemType::ProgressiveToggle => true,
            ItemType::Static => false,
            _ => flag(&v["allow_disabled"], true),
        };
        if kind == ItemType::Static
            || (matches!(kind, ItemType::Toggle | ItemType::ProgressiveToggle)
                && flag(&v["initial_active_state"], false))
        {
            active = true;
        }
        let max_stage = stages.len().saturating_sub(1) as i64;
        let stage = int(&v["initial_stage_idx"], 0).clamp(0, max_stage) as usize;
        let min_count = int(&v["min_quantity"], 0);
        let max_count = int(&v["max_quantity"], (-1).min(min_count - 1));
        let mut count = min_count.max(int(&v["initial_quantity"], 0));
        if max_count >= min_count {
            count = count.min(max_count);
        }
        if kind == ItemType::Consumable && count > 0 {
            active = true;
        }
        let increment = int(&v["increment"], 1);
        items.push(Item {
            name: v["name"].as_str().unwrap_or("").to_owned(),
            kind,
            codes: split_codes(&v["codes"]),
            stages,
            allow_disabled,
            loop_stages: kind == ItemType::ProgressiveToggle || flag(&v["loop"], false),
            min_count,
            max_count,
            increment,
            decrement: int(&v["decrement"], increment),
            badge_text: String::new(),
            badge_text_color: String::new(),
            // jsonitem.cpp:66-68.
            overlay_background: v["overlay_background"].as_str().unwrap_or("").to_owned(),
            overlay_align: v["overlay_align"].as_str().unwrap_or("").to_owned(),
            overlay_font_size: int(&v["overlay_font_size"], int(&v["badge_font_size"], 0)),
            images: Images::parse(v, true),
            icon_override: None,
            active,
            stage,
            count,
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

/// JSON integer or integer string, else `default` (PopTracker `to_int`: no floats).
fn int(v: &Value, default: i64) -> i64 {
    match v {
        Value::Number(n) => n.as_i64().unwrap_or(default),
        Value::String(s) => s.parse().unwrap_or(default),
        _ => default,
    }
}

impl Item {
    /// Whether any item-level or stage code equals `code` (ASCII case-insensitive).
    /// A composite toggle's stages are fake, so only its item codes count.
    pub fn can_provide(&self, code: &str) -> bool {
        let code = code.to_ascii_lowercase();
        self.codes.contains(&code)
            || (self.kind != ItemType::CompositeToggle
                && self.stages.iter().any(|s| s.codes.contains(&code)))
    }

    /// How many of `code` this item provides right now (`providesCodeImpl`, jsonitem.h:173).
    /// A staged item only provides its current stage's codes (plus earlier ones while
    /// `inherit_codes` holds), never its item-level codes. A composite provides its
    /// own codes once per part that is on; an unstaged item with a count provides the count.
    pub fn provider_count(&self, code: &str) -> i64 {
        if !self.can_provide(code) {
            return 0;
        }
        if self.kind == ItemType::CompositeToggle {
            return (self.stage & 1) as i64 + (self.stage >> 1 & 1) as i64;
        }
        if self.stage < self.stages.len() {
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
            return 0;
        }
        if self.count != 0 {
            return self.count;
        }
        i64::from(self.active)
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
        if changed {
            self.icon_override = None;
        }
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
        self.set_state(active, Some(v as usize))
    }

    /// PopTracker `setState`: sets the raw enabled flag and stage (`None` keeps it)
    /// without any clamping; returns whether the state changed. Used to link composites.
    pub fn set_state(&mut self, active: bool, stage: Option<usize>) -> bool {
        let stage = stage.unwrap_or(self.stage);
        let changed = self.stage != stage || self.active != active;
        self.stage = stage;
        self.active = active;
        if changed {
            self.icon_override = None;
        }
        changed
    }

    /// Lua `.AcquiredCount`.
    pub fn acquired_count(&self) -> i64 {
        self.count
    }

    /// Lua `.AcquiredCount = v`, clamped to Min/Max; a consumable is active while
    /// its count is positive. Returns whether the state changed.
    pub fn set_acquired_count(&mut self, v: i64) -> bool {
        let v = self.clamp_count(v);
        if v == self.count {
            return false;
        }
        self.count = v;
        if self.kind == ItemType::Consumable {
            self.active = v > 0;
        }
        true
    }

    /// Lua `.MinCount = v`; raises the count if needed. Returns whether the count changed.
    pub fn set_min_count(&mut self, v: i64) -> bool {
        self.min_count = v;
        let changed = self.count < v;
        if changed {
            self.count = v;
        }
        changed
    }

    /// Lua `.MaxCount = v`; lowers the count if needed. Returns whether the count changed.
    pub fn set_max_count(&mut self, v: i64) -> bool {
        self.max_count = v;
        let changed = v >= self.min_count && self.count > v;
        if changed {
            self.count = v;
        }
        changed
    }

    fn clamp_count(&self, mut v: i64) -> i64 {
        if self.max_count >= self.min_count {
            v = v.min(self.max_count);
        }
        v.max(self.min_count)
    }

    /// Lua `.Icon`: the override if set, else the current (enabled or disabled) image
    /// with its mods (jsonitem.cpp:408).
    pub fn icon(&self) -> String {
        if let Some(icon) = &self.icon_override {
            return icon.clone();
        }
        let images = match self.kind {
            ItemType::Toggle => &self.images,
            _ => self
                .stages
                .get(self.stage)
                .map_or(&self.images, |s| &s.images),
        };
        images.icon(self.active)
    }

    /// Lua `.Icon = v` (`None` for nil, which overrides with an empty image).
    pub fn set_icon(&mut self, v: Option<String>) {
        self.icon_override = Some(v.unwrap_or_default());
    }

    /// First code of stage `stage`, else of the item (`getCodes`, jsonitem.cpp:33).
    /// For a composite, stage 1 is the left part and stage 2 the right one.
    pub fn first_code(&self, stage: usize) -> Option<&str> {
        let codes = match self.stages.get(stage) {
            Some(s) if self.kind != ItemType::Toggle => &s.codes,
            _ => &self.codes,
        };
        codes.first().map(String::as_str)
    }

    /// The raw state a manual override pins.
    pub fn pin(&self) -> ItemPin {
        ItemPin {
            active: self.active,
            stage: self.stage,
            count: self.count,
        }
    }

    /// Restores a pinned raw state (no clamping, like PopTracker's `setState`); returns whether it changed.
    pub fn set_pin(&mut self, pin: ItemPin) -> bool {
        let changed = self.set_state(pin.active, Some(pin.stage)) | (self.count != pin.count);
        self.count = pin.count;
        changed
    }

    /// A click, ported from PopTracker 0.35.4 `JsonItem::_changeStateImpl`
    /// (jsonitem.cpp:200-370) and `changeState` (jsonitem.h:225-241, drops the icon
    /// override). Returns whether PopTracker emits `onChange`; a composite and a
    /// consumable's Toggle can report a change that keeps the state. Static items ignore clicks.
    // ponytail: no `IgnoreUserInput`; no target pack sets it.
    pub fn change_state(&mut self, action: Action) -> bool {
        use Action::*;
        let len = self.stages.len() as i64;
        let (mut a, mut n, mut count) = (self.active, self.stage as i64, self.count);
        match self.kind {
            ItemType::Toggle => match action {
                Primary | Next if a => return false,
                Primary | Next => a = true,
                Secondary | Prev if !a || !self.allow_disabled => return false,
                Secondary | Prev => a = false,
                Toggle if self.allow_disabled => a = !a,
                Toggle => {}
            },
            ItemType::Progressive if !self.allow_disabled => match action {
                Primary | Next => {
                    n += 1;
                    if n >= len {
                        n = if self.loop_stages { 0 } else { n - 1 };
                    }
                }
                Secondary | Prev => {
                    n -= 1;
                    if n < 0 {
                        n = if self.loop_stages && len > 0 {
                            len - 1
                        } else {
                            n + 1
                        };
                    }
                }
                Toggle => {
                    n += 1;
                    if n >= len {
                        n = 0;
                    }
                }
            },
            // allow_disabled: a virtual "off" stage before the first one.
            ItemType::Progressive => match action {
                Primary | Next if !a => a = true,
                Primary | Next => {
                    n += 1;
                    if n >= len {
                        if self.loop_stages {
                            (n, a) = (0, false);
                        } else {
                            n -= 1;
                        }
                    }
                }
                Secondary | Prev if a && n == 0 => a = false,
                Secondary | Prev => {
                    n -= 1;
                    if n < 0 {
                        if self.loop_stages && len > 0 {
                            (n, a) = (len - 1, true);
                        } else {
                            n += 1;
                        }
                    }
                }
                Toggle => {
                    if a {
                        n += 1;
                    } else {
                        a = true;
                    }
                    if n >= len {
                        (n, a) = (0, false);
                    }
                }
            },
            ItemType::ProgressiveToggle => match action {
                Primary | Toggle => a = !a,
                Secondary | Next => {
                    n += 1;
                    if n >= len {
                        // Right click always loops.
                        n = if self.loop_stages || action == Secondary {
                            0
                        } else {
                            n - 1
                        };
                    }
                }
                Prev => {
                    n -= 1;
                    if n < 0 {
                        n = if self.loop_stages && len > 0 {
                            len - 1
                        } else {
                            n + 1
                        };
                    }
                }
            },
            ItemType::Consumable => {
                count = match action {
                    Primary | Next => self.clamp_count(count + self.increment),
                    Secondary | Prev => self.clamp_count(count - self.decrement),
                    Toggle if self.max_count >= self.min_count && count + 1 > self.max_count => {
                        self.min_count
                    }
                    Toggle => count + 1,
                };
                if count == self.count && action != Toggle {
                    return false;
                }
                a = count > 0;
            }
            ItemType::CompositeToggle => {
                match action {
                    Primary => n ^= 1,
                    Secondary => n ^= 2,
                    _ => {}
                }
                if n >= len {
                    return false;
                }
                a = true;
            }
            ItemType::Static => return false,
        }
        let changed = (a, n as usize, count) != (self.active, self.stage, self.count);
        if !changed && !matches!(self.kind, ItemType::Consumable | ItemType::CompositeToggle) {
            return false;
        }
        (self.active, self.stage, self.count) = (a, n as usize, count);
        self.icon_override = None;
        true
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
        parse_items(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
            .unwrap()
    }

    fn item(name: &str) -> Item {
        minipack_items()
            .0
            .into_iter()
            .find(|i| i.name == name)
            .unwrap()
    }

    fn typed_items() -> (Vec<Item>, Vec<String>) {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/minipack/items/types.json"
        );
        parse_items(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
            .unwrap()
    }

    fn typed(name: &str) -> Item {
        typed_items()
            .0
            .into_iter()
            .find(|i| i.name == name)
            .unwrap()
    }

    #[test]
    fn unsupported_types_are_reported() {
        let (items, skipped) = minipack_items();
        assert_eq!(items.len(), 6);
        assert!(skipped.is_empty());
        let (items, skipped) = typed_items();
        assert_eq!(items.len(), 7);
        assert_eq!(skipped, ["toggle_badged"]);
    }

    // PopTracker 0.35.4 src/core/jsonitem.cpp:61-63,124-127 (quantities) and
    // :441-454 (`AcquiredCount =` clamps; consumables are active while count > 0);
    // jsonitem.h:201-203 (an unstaged item provides its count).
    #[test]
    fn consumable_provides_its_count_clamped_to_min_max() {
        let mut hearts = typed("Hearts");
        assert_eq!(hearts.kind.as_str(), "consumable");
        assert_eq!(
            (hearts.min_count, hearts.max_count, hearts.increment),
            (1, 5, 2)
        );
        assert_eq!(
            hearts.acquired_count(),
            5,
            "initial_quantity clamped to max"
        );
        assert!(hearts.active());
        assert_eq!(hearts.provider_count("HEART"), 5);
        assert!(hearts.set_acquired_count(-4));
        assert_eq!(hearts.acquired_count(), 1, "clamped to min");
        assert!(!hearts.set_acquired_count(0));
        assert!(
            !hearts.set_max_count(0),
            "max < min means no maximum, count kept"
        );
        assert!(!hearts.set_acquired_count(1));
        assert!(hearts.set_acquired_count(40));
        assert_eq!(hearts.provider_count("heart"), 40);
        assert!(hearts.set_max_count(3));
        assert_eq!(hearts.acquired_count(), 3, "lowering max lowers the count");
        assert!(hearts.set_min_count(4));
        assert_eq!(hearts.acquired_count(), 4, "raising min raises the count");

        let mut arrows = typed("Arrows");
        assert_eq!((arrows.min_count, arrows.max_count), (0, -1));
        assert!(!arrows.active());
        assert_eq!(arrows.provider_count("arrow"), 0);
        assert!(arrows.set_acquired_count(999));
        assert!(arrows.active());
        assert_eq!(arrows.provider_count("arrow"), 999);
        assert!(arrows.set_acquired_count(0));
        assert!(!arrows.active());
    }

    // jsonitem.cpp:88-91: static items are always active and can't be disabled.
    #[test]
    fn static_always_provides() {
        let mut marker = typed("Marker");
        assert_eq!(marker.provider_count("marker"), 1);
        assert!(!marker.set_active(false), "forced to true");
        assert_eq!(marker.provider_count("marker"), 1);
    }

    // jsonitem.cpp:85-87 (always allow_disabled + loop), :116-119 (initial_active_state);
    // no "off" stage: CurrentStage is the raw stage (:381-389).
    #[test]
    fn progressive_toggle_provides_its_stage_while_active() {
        let mut boots = typed("Boots");
        assert!(boots.loop_stages && boots.allow_disabled && boots.active());
        assert_eq!(boots.current_stage(), 0);
        assert_eq!(boots.provider_count("boots"), 1);
        assert!(boots.set_current_stage(1));
        assert_eq!(boots.provider_count("fast_boots"), 1);
        assert_eq!(boots.provider_count("boots"), 0, "inherit_codes false");
        assert!(boots.set_active(false));
        assert_eq!(boots.current_stage(), 1, "disabling keeps the stage");
        assert_eq!(boots.provider_count("fast_boots"), 0);
    }

    // jsonitem.cpp:95-110 (4 fake stages from `images`, active), jsonitem.h:163-164
    // (stage codes not provided) and :175-186 (own codes count the parts that are on).
    #[test]
    fn composite_toggle_counts_its_parts_by_stage_bits() {
        let mut grabs = typed("Grabs");
        assert_eq!(grabs.stages.len(), 4);
        assert!(grabs.active());
        assert_eq!(grabs.first_code(1), Some("l_grab"));
        assert_eq!(grabs.first_code(2), Some("r_grab"));
        assert!(!grabs.can_provide("l_grab"));
        assert_eq!(grabs.provider_count("grab"), 0);
        assert!(grabs.set_current_stage(2));
        assert_eq!(grabs.provider_count("grab"), 1);
        assert!(grabs.set_current_stage(3));
        assert_eq!(grabs.provider_count("grab"), 2);
        assert_eq!(grabs.provider_count("r_grab"), 0);
        assert!(!grabs.set_current_stage(9), "clamped to the last stage");
    }

    // jsonitem.cpp:408-428: Icon is the override, else image + mods of the current look.
    #[test]
    fn icon_reads_the_current_image_until_overridden() {
        assert_eq!(typed("Marker").icon(), "images/marker.png");
        assert_eq!(typed("Arrows").icon(), ":@disabled");
        let mut grabs = typed("Grabs");
        grabs.set_current_stage(2);
        assert_eq!(grabs.icon(), "images/grab2.png");
        grabs.set_icon(Some("images/x.png".into()));
        assert_eq!(grabs.icon(), "images/x.png");
        grabs.set_icon(None);
        assert_eq!(grabs.icon(), "");
        grabs.set_current_stage(1);
        assert_eq!(
            grabs.icon(),
            "images/grab1.png",
            "a state change drops the override"
        );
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

    fn one(json: &str) -> Item {
        let v: Value = serde_json::from_str(&format!("[{json}]")).unwrap();
        parse_items(&v).unwrap().0.remove(0)
    }

    /// Runs `actions` and returns (changed, active, stage, count) after each.
    fn clicks(item: &mut Item, actions: &[Action]) -> Vec<(bool, bool, usize, i64)> {
        actions
            .iter()
            .map(|&a| {
                let changed = item.change_state(a);
                (changed, item.active, item.stage, item.count)
            })
            .collect()
    }

    use Action::*;

    // jsonitem.cpp:201-213: left/fwd on, right/back off, middle flips.
    #[test]
    fn click_toggle() {
        let mut t = one(r#"{"type": "toggle", "codes": "t"}"#);
        t.set_icon(Some("x.png".into()));
        let r = clicks(&mut t, &[Primary, Next, Secondary, Prev, Toggle, Toggle]);
        let on: Vec<(bool, bool)> = r.iter().map(|r| (r.0, r.1)).collect();
        assert_eq!(
            on,
            [
                (true, true),
                (false, true),
                (true, false),
                (false, false),
                (true, true),
                (true, false)
            ]
        );
        assert_ne!(t.icon(), "x.png", "a click drops the icon override");
    }

    // jsonitem.cpp:214-238: no allow_disabled; middle always loops, left/right only with `loop`.
    #[test]
    fn click_progressive_without_allow_disabled() {
        let stages = r#""stages": [{"codes": "a"}, {"codes": "b"}, {"codes": "c"}]"#;
        let mut p = one(&format!(
            r#"{{"type": "progressive", "allow_disabled": false, {stages}}}"#
        ));
        let st: Vec<(bool, usize)> = clicks(
            &mut p,
            &[Primary, Next, Primary, Toggle, Secondary, Prev, Toggle],
        )
        .iter()
        .map(|r| (r.0, r.2))
        .collect();
        assert_eq!(
            st,
            [
                (true, 1),
                (true, 2),
                (false, 2),
                (true, 0),
                (false, 0),
                (false, 0),
                (true, 1)
            ]
        );

        let mut l = one(&format!(
            r#"{{"type": "progressive", "allow_disabled": false, "loop": true, {stages}}}"#
        ));
        let st: Vec<(bool, usize)> = clicks(&mut l, &[Secondary, Primary, Next])
            .iter()
            .map(|r| (r.0, r.2))
            .collect();
        assert_eq!(
            st,
            [(true, 2), (true, 0), (true, 1)],
            "loop wraps both ways"
        );
    }

    // jsonitem.cpp:239-283: allow_disabled adds an "off" stage before the first one.
    #[test]
    fn click_progressive_with_allow_disabled() {
        let stages = r#""stages": [{"codes": "a"}, {"codes": "b"}]"#;
        let mut p = one(&format!(r#"{{"type": "progressive", {stages}}}"#));
        let mut seen = Vec::new();
        for a in [
            Secondary, Primary, Primary, Primary, Prev, Secondary, Toggle, Toggle, Toggle,
        ] {
            seen.push((p.change_state(a), p.current_stage()));
        }
        assert_eq!(
            seen,
            [
                (false, 0),
                (true, 1),
                (true, 2),
                (false, 2),
                (true, 1),
                (true, 0),
                (true, 1),
                (true, 2),
                (true, 0)
            ],
            "off stage, no loop on left/right, middle loops through off"
        );

        let mut l = one(&format!(
            r#"{{"type": "progressive", "loop": true, {stages}}}"#
        ));
        let mut seen = Vec::new();
        for a in [Secondary, Next, Primary] {
            seen.push((l.change_state(a), l.current_stage()));
        }
        assert_eq!(
            seen,
            [(true, 2), (true, 0), (true, 1)],
            "loop wraps through off"
        );
    }

    // jsonitem.cpp:284-319: left/middle flip, right/fwd next (right always loops), back prev.
    #[test]
    fn click_progressive_toggle() {
        let mut p =
            one(r#"{"type": "progressive_toggle", "stages": [{"codes": "a"}, {"codes": "b"}]}"#);
        let r = clicks(
            &mut p,
            &[
                Primary, Toggle, Secondary, Secondary, Next, Next, Prev, Prev,
            ],
        );
        let st: Vec<(bool, bool, usize)> = r.iter().map(|r| (r.0, r.1, r.2)).collect();
        assert_eq!(
            st,
            [
                (true, true, 0),
                (true, false, 0),
                (true, false, 1),
                (true, false, 0),
                (true, false, 1),
                (true, false, 0),
                (true, false, 1),
                (true, false, 0)
            ]
        );
    }

    // jsonitem.cpp:320-347: +increment / -decrement clamped; middle +1 wrapping to min.
    #[test]
    fn click_consumable() {
        let mut c = one(
            r#"{"type": "consumable", "codes": "c", "min_quantity": 1, "max_quantity": 6, "increment": 2, "decrement": 3}"#,
        );
        let r = clicks(
            &mut c,
            &[Primary, Next, Primary, Next, Secondary, Prev, Prev],
        );
        let st: Vec<(bool, i64)> = r.iter().map(|r| (r.0, r.3)).collect();
        assert_eq!(
            st,
            [
                (true, 3),
                (true, 5),
                (true, 6),
                (false, 6),
                (true, 3),
                (true, 1),
                (false, 1)
            ]
        );
        assert!(c.active);
        let r = clicks(&mut c, &[Toggle; 6]);
        let st: Vec<(bool, i64)> = r.iter().map(|r| (r.0, r.3)).collect();
        assert_eq!(
            st,
            [
                (true, 2),
                (true, 3),
                (true, 4),
                (true, 5),
                (true, 6),
                (true, 1)
            ]
        );

        let mut free = one(r#"{"type": "consumable", "codes": "f"}"#);
        assert_eq!(free.decrement, 1, "decrement defaults to increment");
        assert_eq!(
            clicks(&mut free, &[Primary, Secondary]),
            [(true, true, 0, 1), (true, false, 0, 0)]
        );
    }

    // jsonitem.cpp:364-368: static items ignore every click.
    #[test]
    fn click_static() {
        let mut s = typed("Marker");
        for a in [Primary, Toggle, Secondary, Prev, Next] {
            assert!(!s.change_state(a));
        }
        assert!(s.active);
    }

    // jsonitem.cpp:348-358: left flips the left part bit, right the right one; other
    // buttons still report a change.
    #[test]
    fn click_composite_toggle() {
        let mut g = typed("Grabs");
        let st: Vec<(bool, usize)> =
            clicks(&mut g, &[Primary, Secondary, Primary, Toggle, Secondary])
                .iter()
                .map(|r| (r.0, r.2))
                .collect();
        assert_eq!(st, [(true, 1), (true, 3), (true, 2), (true, 2), (true, 0)]);
    }
}
