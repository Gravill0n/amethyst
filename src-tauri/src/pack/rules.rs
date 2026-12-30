//! Access rule evaluation to PopTracker `AccessibilityLevel`s.
//!
//! Behaviour follows PopTracker 0.35.4 (`doc/PACKS.md` "Rules", `src/core/tracker.cpp`
//! `resolveRules`/`cacheAccessibility`/`isReachable`, `locationsection.cpp` `Lua_Index`):
//! - Every location and section is resolved in load order, re-resolving all non-`Normal`
//!   ones until a pass changes nothing. `@` refs read the current pass's value (unset =
//!   `None`), so reference cycles settle on `None` rather than recursing.
//! - A group fails on an unmet token; an unmet `[]` token only downgrades it to
//!   `SequenceBreak`. A group holding a `{` token is "inspect only".
//! - Unresolvable `@` refs are logged and ignored (the token counts as met). A ref to an
//!   `Inspect` target outside a `{}` group also counts as met.
//! - Visibility (`cacheVisibility`/`isVisible`, tracker.cpp:1012-1192, 1277-1322) uses the
//!   same resolution, with `@` refs reading the target's visibility (`Normal` or `None`):
//!   only unset or hidden entries are re-resolved, unset reads hidden, empty rules are visible.
//! - Pin state and highlight follow `TrackerView::CalculateLocationState` and
//!   `CalculateLocationHighlight` (trackerview.cpp:1161-1260).
//! - No `inspectable_sequence_break` (unused by Emerald).

use std::collections::BTreeSet;

use super::locations::{Locations, RuleGroup, TokenKind};

/// PopTracker's `AccessibilityLevel` enum, with its Lua values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, serde::Serialize)]
pub enum AccessibilityLevel {
    #[default]
    None = 0,
    Partial = 1,
    Inspect = 3,
    SequenceBreak = 5,
    Normal = 6,
    Cleared = 7,
}

impl AccessibilityLevel {
    pub const ALL: [(&'static str, Self); 6] = [
        ("None", Self::None),
        ("Partial", Self::Partial),
        ("Inspect", Self::Inspect),
        ("SequenceBreak", Self::SequenceBreak),
        ("Normal", Self::Normal),
        ("Cleared", Self::Cleared),
    ];
}

use AccessibilityLevel as Level;

/// What rules read from the tracker.
pub trait Env {
    /// `ProviderCountForCode` of an item code.
    fn count(&mut self, code: &str) -> i64;
    /// `$name|args` as a count.
    fn call(&mut self, name: &str, args: &[String]) -> i64;
    /// `^$name|args` as a level.
    fn level(&mut self, name: &str, args: &[String]) -> Level;
}

/// Rule results of every location and section, indexed like [`Locations`].
#[derive(Debug, Clone, Default)]
pub struct Levels {
    pub locations: Vec<Level>,
    pub sections: Vec<Level>,
}

impl Levels {
    pub fn location(&self, i: usize) -> Level {
        self.locations.get(i).copied().unwrap_or_default()
    }

    pub fn section(&self, i: usize) -> Level {
        self.sections.get(i).copied().unwrap_or_default()
    }
}

// ponytail: PopTracker loops until stable with no cap; this only stops a non-converging pack from hanging.
const MAX_PASSES: usize = 1000;

/// Resolves the access rules of every location and section (PopTracker `cacheAccessibility`).
pub fn compute(locs: &Locations, env: &mut impl Env) -> Levels {
    let mut lv = Levels {
        locations: vec![Level::None; locs.locations.len()],
        sections: vec![Level::None; locs.sections.len()],
    };
    let mut missing = BTreeSet::new();
    for pass in 0..MAX_PASSES {
        let mut changed = false;
        for (i, loc) in locs.locations.iter().enumerate() {
            if lv.locations[i] != Level::Normal {
                let res = resolve(
                    &loc.access_rules,
                    |p| ref_level(locs, &lv, p),
                    env,
                    &mut missing,
                );
                changed |= res != lv.locations[i];
                lv.locations[i] = res;
            }
            for &s in &loc.sections {
                if lv.sections[s] != Level::Normal {
                    let rules = &locs.sections[s].access_rules;
                    let res = resolve(rules, |p| ref_level(locs, &lv, p), env, &mut missing);
                    changed |= res != lv.sections[s];
                    lv.sections[s] = res;
                }
            }
        }
        if !changed {
            break;
        }
        if pass + 1 == MAX_PASSES {
            eprintln!("access rules did not settle after {MAX_PASSES} passes");
        }
    }
    for path in missing {
        eprintln!("Could not find location @{path} for access rule!");
    }
    lv
}

/// Section `.AccessibilityLevel`: `Cleared` once no chest is left and every hosted item
/// is provided, else the rule result of the section it shows (its `ref` target).
pub fn section_level(
    locs: &Locations,
    lv: &Levels,
    idx: usize,
    mut count: impl FnMut(&str) -> i64,
) -> Level {
    let s = &locs.sections[idx];
    if s.available_chest_count() <= 0 && s.hosted_items.iter().all(|c| count(c) >= 1) {
        return Level::Cleared;
    }
    locs.real_section(idx)
        .map_or(Level::None, |r| lv.section(r))
}

/// Visibility of every location and section (its own rules) and map location.
#[derive(Debug, Clone, Default)]
pub struct Visibility {
    pub locations: Vec<bool>,
    pub sections: Vec<bool>,
    /// Per location, per map location: `Tracker::isVisible(mapLoc)`.
    pub map_locations: Vec<Vec<bool>>,
}

impl Visibility {
    /// `isVisible(loc, sec)`: the section `idx` shows (its `ref` target). An unresolved
    /// `ref` shows PopTracker's blank section, which has no rules.
    pub fn section(&self, locs: &Locations, idx: usize) -> bool {
        locs.real_section(idx)
            .is_none_or(|r| self.sections.get(r).copied().unwrap_or(true))
    }

    pub fn map_location(&self, loc: usize, ml: usize) -> bool {
        self.map_locations
            .get(loc)
            .and_then(|m| m.get(ml))
            .copied()
            .unwrap_or(true)
    }
}

/// Resolves the visibility rules of every location, section and map location
/// (PopTracker `cacheVisibility` and `isVisible(mapLoc)`).
pub fn compute_visibility(locs: &Locations, env: &mut impl Env) -> Visibility {
    let mut vis = Visibility {
        locations: locs
            .locations
            .iter()
            .map(|l| l.visibility_rules.is_empty())
            .collect(),
        sections: locs
            .sections
            .iter()
            .map(|s| s.visibility_rules.is_empty())
            .collect(),
        map_locations: Vec::new(),
    };
    let mut missing = BTreeSet::new();
    for pass in 0..MAX_PASSES {
        let mut changed = false;
        for (i, loc) in locs.locations.iter().enumerate() {
            if !vis.locations[i] {
                vis.locations[i] = visible(&loc.visibility_rules, locs, &vis, env, &mut missing);
                changed |= vis.locations[i];
            }
            for &s in &loc.sections {
                if !vis.sections[s] {
                    let rules = &locs.sections[s].visibility_rules;
                    vis.sections[s] = visible(rules, locs, &vis, env, &mut missing);
                    changed |= vis.sections[s];
                }
            }
        }
        if !changed {
            break;
        }
        if pass + 1 == MAX_PASSES {
            eprintln!("visibility rules did not settle after {MAX_PASSES} passes");
        }
    }
    vis.map_locations = locs
        .locations
        .iter()
        .map(|l| {
            l.map_locations
                .iter()
                .map(|m| {
                    let forced = !m.force_invisibility_rules.is_empty()
                        && visible(&m.force_invisibility_rules, locs, &vis, env, &mut missing);
                    !forced && visible(&m.restrict_visibility_rules, locs, &vis, env, &mut missing)
                })
                .collect()
        })
        .collect();
    for path in missing {
        eprintln!("Could not find location @{path} for access rule!");
    }
    vis
}

/// `resolveRules(rules, visibilityRules=true) != NONE`.
fn visible(
    groups: &[RuleGroup],
    locs: &Locations,
    vis: &Visibility,
    env: &mut impl Env,
    missing: &mut BTreeSet<String>,
) -> bool {
    let refs = |path: &str| {
        let v = match locs.find_location(path) {
            Some(i) => vis.locations[i],
            None => vis.section(locs, locs.find_section(path)?),
        };
        Some(if v { Level::Normal } else { Level::None })
    };
    resolve(groups, refs, env, missing) != Level::None
}

/// What a pin reads of one section a location shows (its `ref` target, if any).
#[derive(Debug, Clone)]
pub struct PinSection {
    pub visible: bool,
    /// `getItemCleared() >= getItemCount()`.
    pub cleared: bool,
    pub item_count: i64,
    /// For each hosted item code some item provides: whether it is provided now.
    pub hosted: Vec<bool>,
    /// The section's rule result.
    pub level: Level,
    pub highlight: i64,
}

impl PinSection {
    /// Still open: chests left, or a hosted item missing.
    fn open(&self) -> bool {
        !self.cleared || self.hosted.contains(&false)
    }
}

/// `CalculateLocationState`: bits 1 = reachable, 2 = unreachable, 4 = sequence break,
/// 8 = inspect, over the open visible sections; -1 when no visible section has a chest
/// or hosted item.
pub fn pin_state(secs: &[PinSection]) -> i8 {
    let mut shown = false;
    let mut bits = 0;
    for s in secs.iter().filter(|s| s.visible) {
        if s.cleared && s.item_count < 1 && s.hosted.is_empty() {
            continue;
        }
        shown = true;
        if s.open() {
            bits |= match s.level {
                Level::Normal => 1,
                Level::None => 2,
                Level::Inspect => 8,
                _ => 4,
            };
        }
    }
    if shown { bits } else { -1 }
}

/// `CalculateLocationHighlight`: the highest highlight of the open visible sections,
/// else `Highlight.None` (0).
pub fn pin_highlight(secs: &[PinSection]) -> i64 {
    secs.iter()
        .filter(|s| s.visible && s.open())
        .map(|s| s.highlight)
        .max()
        .unwrap_or(0)
}

/// PopTracker `resolveRules`: an OR of AND groups. `refs` gives an `@path`'s level
/// (`None` when it resolves nowhere).
fn resolve(
    groups: &[RuleGroup],
    refs: impl Fn(&str) -> Option<Level>,
    env: &mut impl Env,
    missing: &mut BTreeSet<String>,
) -> Level {
    let (mut glitched, mut inspectable) = (false, false);
    if groups.is_empty() {
        return Level::Normal;
    }
    for group in groups {
        let mut reachable = Level::Normal;
        let mut inspect = false;
        for t in group {
            inspect |= t.inspect;
            // `Some(met)` for count tests; `None` once a level was folded into `reachable`.
            let met = match &t.kind {
                // `[]` alone is PopTracker's count test of code "": never met.
                TokenKind::Always => Some(!t.optional || t.inspect),
                TokenKind::Code { code, count } => Some(env.count(code) >= *count),
                TokenKind::Func { name, args, count } => Some(env.call(name, args) >= *count),
                TokenKind::Invalid => {
                    reachable = Level::None;
                    None
                }
                TokenKind::Level { name, args } => {
                    let sub = env.level(name, args);
                    if !inspect && sub == Level::Inspect {
                        inspect = true;
                    } else {
                        fold(sub, t.optional, &mut reachable);
                    }
                    None
                }
                TokenKind::Ref(path) => {
                    match refs(path) {
                        Some(sub) => fold(sub, t.optional, &mut reachable),
                        None => {
                            missing.insert(path.clone());
                        }
                    }
                    None
                }
            };
            match met {
                Some(false) if t.optional => reachable = Level::SequenceBreak,
                Some(false) => reachable = Level::None,
                _ => {}
            }
            if reachable == Level::None {
                break;
            }
        }
        if reachable == Level::Normal && !inspect {
            return Level::Normal;
        }
        inspectable |= reachable != Level::None && inspect;
        glitched |= reachable == Level::SequenceBreak;
    }
    if glitched && !inspectable {
        Level::SequenceBreak
    } else if inspectable {
        Level::Inspect
    } else {
        Level::None
    }
}

/// Folds a referenced level into the group: `None` fails it (or, optional, downgrades
/// it), `SequenceBreak` downgrades it. `Inspect` counts as met, even outside `{}`.
fn fold(sub: Level, optional: bool, reachable: &mut Level) {
    if sub == Level::None && !optional {
        *reachable = Level::None;
    } else if matches!(sub, Level::None | Level::SequenceBreak) && *reachable != Level::None {
        *reachable = Level::SequenceBreak;
    }
}

/// `@path`: a location's level if the whole path names one, else a section's (via its
/// `ref`). `None` when neither resolves.
fn ref_level(locs: &Locations, lv: &Levels, path: &str) -> Option<Level> {
    if let Some(i) = locs.find_location(path) {
        return Some(lv.location(i));
    }
    let s = locs.find_section(path)?;
    Some(locs.real_section(s).map_or(Level::None, |r| lv.section(r)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Items by code; `$has|code`, `$n|<number>`, `^$lvl|<level number>`.
    struct Fake(HashMap<&'static str, i64>);

    impl Env for Fake {
        fn count(&mut self, code: &str) -> i64 {
            self.0.get(code).copied().unwrap_or(0)
        }
        fn call(&mut self, name: &str, args: &[String]) -> i64 {
            match name {
                "has" => self.count(&args[0]),
                "n" => args[0].parse().unwrap(),
                _ => 0,
            }
        }
        fn level(&mut self, name: &str, args: &[String]) -> Level {
            let n = if name == "lvl" {
                self.call("n", args)
            } else {
                0
            };
            Level::ALL.iter().find(|(_, l)| *l as i64 == n).unwrap().1
        }
    }

    const JSON: &str = r#"[
      { "name": "L", "sections": [
        { "name": "empty" },
        { "name": "code", "access_rules": ["sword"] },
        { "name": "code_missing", "access_rules": ["lamp"] },
        { "name": "count_met", "access_rules": ["key:2"] },
        { "name": "count_short", "access_rules": ["key:3"] },
        { "name": "func", "access_rules": ["$has|sword"] },
        { "name": "func_count_met", "access_rules": ["$n|2:2"] },
        { "name": "func_count_short", "access_rules": ["$n|2:3"] },
        { "name": "func_zero", "access_rules": ["$n|0"] },
        { "name": "or", "access_rules": ["lamp", "sword"] },
        { "name": "and", "access_rules": ["sword,lamp"] },
        { "name": "seqbreak", "access_rules": ["sword,[lamp]"] },
        { "name": "seqbreak_or_normal", "access_rules": ["[lamp]", "sword"] },
        { "name": "seqbreak_needs_the_rest", "access_rules": ["[sword],lamp"] },
        { "name": "empty_brackets", "access_rules": ["[]"] },
        { "name": "inspect", "access_rules": ["lamp", "{}"] },
        { "name": "inspect_rule_met", "access_rules": ["lamp", "{sword}"] },
        { "name": "inspect_rule_unmet", "access_rules": ["{lamp}"] },
        { "name": "seqbreak_and_inspect", "access_rules": ["[lamp]", "{}"] },
        { "name": "ref_location", "access_rules": ["@Open"] },
        { "name": "ref_section", "access_rules": ["@Open/S"] },
        { "name": "ref_closed", "access_rules": ["@Closed/S"] },
        { "name": "ref_optional", "access_rules": ["[@Closed/S]"] },
        { "name": "ref_seqbreak", "access_rules": ["@L/seqbreak"] },
        { "name": "ref_inspect", "access_rules": ["@L/inspect"] },
        { "name": "ref_inspect_in_braces", "access_rules": ["{@L/inspect}"] },
        { "name": "ref_missing", "access_rules": ["@Nowhere/S"] },
        { "name": "ref_later", "access_rules": ["@Later/S"] },
        { "name": "ref_via_ref", "access_rules": ["@Town/Shown"] },
        { "name": "cycle_a", "access_rules": ["@L/cycle_b"] },
        { "name": "cycle_b", "access_rules": ["@L/cycle_a"] },
        { "name": "cycle_escape", "access_rules": ["@L/cycle_escape", "sword"] },
        { "name": "level", "access_rules": ["^$lvl|5"] },
        { "name": "level_inspect", "access_rules": ["^$lvl|3"] },
        { "name": "level_optional", "access_rules": ["[^$lvl|0]"] },
        { "name": "level_none", "access_rules": ["^$nope"] },
        { "name": "invalid", "access_rules": ["^nope"] },
        { "name": "cleared", "item_count": 2 },
        { "name": "hosted", "hosted_item": "boss", "access_rules": ["lamp"] },
        { "name": "hosted_missing", "hosted_item": "boss,lamp" },
        { "name": "shows_ref", "ref": "Open/S", "item_count": 1, "access_rules": ["lamp"] },
        { "name": "shows_missing", "ref": "Nowhere/S", "item_count": 1 },
        { "name": "ref_no_count", "ref": "Closed/S" }
      ]},
      { "name": "Open", "sections": [{ "name": "S" }] },
      { "name": "Closed", "access_rules": ["lamp"], "sections": [{ "name": "S" }] },
      { "name": "Later", "sections": [{ "name": "S", "access_rules": ["sword"] }] },
      { "name": "Town", "sections": [{ "name": "Shown", "ref": "Closed/S" }] }
    ]"#;

    fn fake() -> Fake {
        Fake(HashMap::from([("sword", 1), ("key", 2), ("boss", 1)]))
    }

    fn setup() -> (Locations, Levels) {
        let mut locs = Locations::default();
        locs.add_json(&serde_json::from_str(JSON).unwrap()).unwrap();
        let i = locs.find_section("L/cleared").unwrap();
        locs.sections[i].set_available_chest_count(0);
        let lv = compute(&locs, &mut fake());
        (locs, lv)
    }

    fn level(locs: &Locations, lv: &Levels, path: &str) -> Level {
        let i = locs.find_section(path).unwrap();
        section_level(locs, lv, i, |c| fake().count(c))
    }

    #[test]
    fn sections_resolve_like_poptracker() {
        use Level::*;
        let (locs, lv) = setup();
        let table = [
            ("empty", Normal),
            ("code", Normal),
            ("code_missing", None),
            ("count_met", Normal),
            ("count_short", None),
            ("func", Normal),
            ("func_count_met", Normal),
            ("func_count_short", None),
            ("func_zero", None),
            ("or", Normal),
            ("and", None),
            ("seqbreak", SequenceBreak),
            ("seqbreak_or_normal", Normal),
            ("seqbreak_needs_the_rest", None),
            ("empty_brackets", SequenceBreak),
            ("inspect", Inspect),
            ("inspect_rule_met", Inspect),
            ("inspect_rule_unmet", None),
            ("seqbreak_and_inspect", Inspect),
            ("ref_location", Normal),
            ("ref_section", Normal),
            ("ref_closed", None),
            ("ref_optional", SequenceBreak),
            ("ref_seqbreak", SequenceBreak),
            ("ref_inspect", Normal),
            ("ref_inspect_in_braces", Inspect),
            ("ref_missing", Normal),
            ("ref_later", Normal),
            ("ref_via_ref", None),
            ("cycle_a", None),
            ("cycle_b", None),
            ("cycle_escape", Normal),
            ("level", SequenceBreak),
            ("level_inspect", Inspect),
            ("level_optional", SequenceBreak),
            ("level_none", None),
            ("invalid", None),
            ("cleared", Cleared),
            ("hosted", Cleared),
            ("hosted_missing", Normal),
            ("shows_ref", Normal),
            ("shows_missing", None),
            // PopTracker checks "cleared" on the ref section itself, which has 0 chests by default.
            ("ref_no_count", Cleared),
        ];
        let got: Vec<_> = table
            .iter()
            .map(|(name, _)| (*name, level(&locs, &lv, &format!("L/{name}"))))
            .collect();
        assert_eq!(got, table);
    }

    #[test]
    fn location_level_is_its_own_rules_not_its_sections() {
        let (locs, lv) = setup();
        let at = |id: &str| lv.location(locs.find_location(id).unwrap());
        assert_eq!(at("L"), Level::Normal, "no rules, mixed sections");
        assert_eq!(at("Closed"), Level::None);
    }

    #[test]
    fn hosted_items_clear_only_once_all_are_provided() {
        let (locs, lv) = setup();
        let i = locs.find_section("L/hosted").unwrap();
        assert_eq!(section_level(&locs, &lv, i, |_| 0), Level::None);
    }

    #[test]
    fn empty_group_is_always_met() {
        let mut locs = Locations::default();
        locs.add_json(
            &serde_json::json!([{ "name": "A", "access_rules": [[], "lamp"], "sections": [{}] }]),
        )
        .unwrap();
        let lv = compute(&locs, &mut fake());
        assert_eq!(lv.location(0), Level::Normal);
    }

    #[test]
    fn enum_values_match_poptracker() {
        let v: Vec<_> = Level::ALL.iter().map(|(_, l)| *l as i64).collect();
        assert_eq!(v, [0, 1, 3, 5, 6, 7]);
    }

    fn sec(level: Level) -> PinSection {
        PinSection {
            visible: true,
            cleared: false,
            item_count: 1,
            hosted: vec![],
            level,
            highlight: 0,
        }
    }

    fn cleared(mut s: PinSection) -> PinSection {
        s.cleared = true;
        s
    }

    #[test]
    fn pin_state_ors_the_open_sections_like_poptracker() {
        use Level::*;
        assert_eq!(
            pin_state(&[cleared(sec(Normal)), cleared(sec(None))]),
            0,
            "all cleared"
        );
        assert_eq!(
            pin_state(&[sec(Normal), sec(None), cleared(sec(Inspect))]),
            3,
            "mixed"
        );
        assert_eq!(pin_state(&[sec(Inspect)]), 8);
        assert_eq!(pin_state(&[sec(SequenceBreak)]), 4);
        assert_eq!(pin_state(&[]), -1);
    }

    #[test]
    fn pin_state_skips_invisible_and_empty_sections() {
        let mut hidden = sec(Level::None);
        hidden.visible = false;
        assert_eq!(pin_state(&[hidden.clone(), sec(Level::Normal)]), 1);
        assert_eq!(pin_state(&[hidden]), -1);
        let mut empty = cleared(sec(Level::Normal));
        empty.item_count = 0;
        assert_eq!(pin_state(&[empty]), -1, "no chests, no hosted items");
    }

    #[test]
    fn a_missing_hosted_item_keeps_a_cleared_section_counted() {
        let mut boss = cleared(sec(Level::None));
        boss.item_count = 0;
        boss.hosted = vec![true, false];
        boss.highlight = 3;
        assert_eq!(pin_state(&[boss.clone()]), 2);
        assert_eq!(pin_highlight(&[boss.clone()]), 3);
        boss.hosted = vec![true, true];
        assert_eq!(pin_state(&[boss.clone()]), 0);
        assert_eq!(pin_highlight(&[boss]), 0);
    }

    #[test]
    fn the_highest_open_visible_highlight_wins() {
        let hl = |h, visible, open: bool| PinSection {
            visible,
            cleared: !open,
            highlight: h,
            ..sec(Level::Normal)
        };
        assert_eq!(
            pin_highlight(&[hl(1, true, true), hl(3, true, true), hl(2, true, true)]),
            3
        );
        assert_eq!(
            pin_highlight(&[hl(-1, true, true), hl(3, false, true), hl(2, true, false)]),
            -1
        );
        assert_eq!(pin_highlight(&[]), 0);
    }

    #[test]
    fn visibility_resolves_like_poptracker() {
        let mut locs = Locations::default();
        locs.add_json(&serde_json::json!([
            { "name": "Shown", "sections": [{ "name": "S" }] },
            { "name": "Hidden", "visibility_rules": ["lamp"], "sections": [{ "name": "S" }] },
            { "name": "V", "sections": [
                { "name": "item", "visibility_rules": ["sword"] },
                { "name": "missing", "visibility_rules": ["lamp"] },
                { "name": "seqbreak", "visibility_rules": ["[lamp]"] },
                { "name": "inspect", "visibility_rules": ["{lamp}"] },
                { "name": "ref_hidden_loc", "visibility_rules": ["@Hidden"] },
                { "name": "ref_hidden_sec", "visibility_rules": ["@Hidden/S"] },
                { "name": "ref_later", "visibility_rules": ["@V/later"] },
                { "name": "later", "visibility_rules": ["sword"] },
                { "name": "shows_hidden", "ref": "Hidden/S" },
                { "name": "shows_missing", "ref": "Nowhere/S" }
            ]},
            { "name": "Pins", "sections": [{}], "map_locations": [
                { "map": "m" },
                { "map": "m", "restrict_visibility_rules": ["lamp", "@Hidden"] },
                { "map": "m", "restrict_visibility_rules": "sword", "force_invisibility_rules": ["lamp"] },
                { "map": "m", "force_invisibility_rules": ["sword"] }
            ]}
        ]))
        .unwrap();
        let vis = compute_visibility(&locs, &mut fake());
        let got: Vec<_> = locs.locations[2]
            .sections
            .iter()
            .map(|&i| (locs.sections[i].name.as_str(), vis.section(&locs, i)))
            .collect();
        assert_eq!(
            got,
            [
                ("item", true),
                ("missing", false),
                ("seqbreak", true),
                ("inspect", false),
                ("ref_hidden_loc", false),
                ("ref_hidden_sec", false),
                ("ref_later", true),
                ("later", true),
                ("shows_hidden", false),
                ("shows_missing", true),
            ]
        );
        assert_eq!(vis.map_locations[3], [true, false, true, false]);
    }
}
