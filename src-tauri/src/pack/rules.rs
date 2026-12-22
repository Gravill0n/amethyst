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
//! - No visibility rules and no `inspectable_sequence_break` (unused by Emerald).

use std::collections::BTreeSet;

use super::locations::{Locations, RuleGroup, TokenKind};

/// PopTracker's `AccessibilityLevel` enum, with its Lua values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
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
                let res = resolve(&loc.access_rules, locs, &lv, env, &mut missing);
                changed |= res != lv.locations[i];
                lv.locations[i] = res;
            }
            for &s in &loc.sections {
                if lv.sections[s] != Level::Normal {
                    let res = resolve(&locs.sections[s].access_rules, locs, &lv, env, &mut missing);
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

/// PopTracker `resolveRules` for access rules: an OR of AND groups.
fn resolve(
    groups: &[RuleGroup],
    locs: &Locations,
    lv: &Levels,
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
                    match ref_level(locs, lv, path) {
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
}
