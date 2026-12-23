//! Location JSON: the location/section tree, parsed rules and section lookups.
//!
//! Semantics follow PopTracker 0.35.4 (`doc/PACKS.md` "Locations", behaviour of
//! `src/core/location.cpp`, `locationsection.cpp`, `rule.h`, and the rule
//! resolution and lookups in `tracker.cpp`):
//! - IDs are `Parent/Child` paths of exact names; a section's full ID is `<location id>/<name>`.
//! - Rules are an OR of AND groups. A rules array holds groups, each a comma string or an
//!   array of strings (not split); a plain rules string is one group with one token.
//! - A node with its own rules gets, for each own group and each inherited group,
//!   `inherited ++ own`; a node without rules inherits its parent's groups unchanged.
//! - `item_count` defaults to 1, or 0 with `hosted_item` or `ref`.
//! - `chest_unopened_img`, `chest_opened_img` and `overlay_background` are inherited from
//!   the parent location by children and sections unless set to a string.

use std::io::{Error, ErrorKind, Result};

use serde_json::Value;

/// AND group of tokens; a node's rules are an OR of these.
pub type RuleGroup = Vec<Token>;

/// One test of a rule group, after stripping its `{`, `}`, `[`, `]` and `^` markers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// A `{` opened in this group at or before this token: it counts toward "inspectable".
    pub inspect: bool,
    /// Wrapped in `[...]`: failing it gives a sequence break.
    pub optional: bool,
    pub kind: TokenKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    /// Empty token (e.g. `{}`): always true.
    Always,
    /// Item code, met when `ProviderCountForCode(code) >= count`.
    Code { code: String, count: i64 },
    /// `$name|arg|...`, met when the Lua result `>= count`.
    Func {
        name: String,
        args: Vec<String>,
        count: i64,
    },
    /// `^$name|arg|...`: the Lua result is the AccessibilityLevel.
    Level { name: String, args: Vec<String> },
    /// `@path`: another location's or section's result.
    Ref(String),
    /// `^` not followed by `$`: the group fails.
    Invalid,
}

#[derive(Debug, Clone)]
pub struct Location {
    pub id: String,
    pub name: String,
    pub access_rules: Vec<RuleGroup>,
    pub visibility_rules: Vec<RuleGroup>,
    pub map_locations: Vec<MapLocation>,
    /// Indexes into [`Locations::sections`].
    pub sections: Vec<usize>,
}

/// One pin of a location on a map (`MapLocation::FromJSON`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapLocation {
    pub map: String,
    pub x: i64,
    pub y: i64,
    /// −1: the map's `location_size`.
    pub size: i64,
    /// −1: the map's `location_border_thickness`.
    pub border_thickness: i64,
    pub shape: Shape,
    pub restrict_visibility_rules: Vec<RuleGroup>,
    pub force_invisibility_rules: Vec<RuleGroup>,
}

/// Pin shape; `Unspecified` uses the map's `location_shape`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Unspecified,
    Rect,
    Diamond,
    Trapezoid,
}

#[derive(Debug, Clone)]
pub struct Section {
    pub full_id: String,
    pub name: String,
    pub item_count: i64,
    pub hosted_items: Vec<String>,
    /// Click behaviour only; kept for the UI.
    pub clear_as_group: bool,
    /// Section path this one displays instead of itself.
    pub ref_path: Option<String>,
    pub access_rules: Vec<RuleGroup>,
    pub visibility_rules: Vec<RuleGroup>,
    /// Image paths; empty when unset.
    pub chest_unopened_img: String,
    pub chest_opened_img: String,
    /// Chest count background colour, `#(AA)RRGGBB`; empty when unset.
    pub overlay_background: String,
    cleared: i64,
}

impl Section {
    pub fn available_chest_count(&self) -> i64 {
        self.item_count - self.cleared
    }

    /// Lua `.AvailableChestCount = v`; returns whether the state changed.
    /// Like PopTracker, values above `item_count` uncheck all and negative values are ignored.
    pub fn set_available_chest_count(&mut self, v: i64) -> bool {
        let cleared = (self.item_count - v).max(0);
        if cleared > self.item_count || cleared == self.cleared {
            return false;
        }
        self.cleared = cleared;
        true
    }

    /// Chests cleared so far.
    pub fn cleared(&self) -> i64 {
        self.cleared
    }

    /// A manual click: clears one chest, or un-clears one; with `clear_as_group`, all of
    /// them (PopTracker 0.35.4 locationsection.cpp:153-173). Returns whether it changed.
    pub fn click(&mut self, clear: bool) -> bool {
        let cleared = match (clear, self.clear_as_group) {
            (true, _) if self.cleared >= self.item_count => return false,
            (false, _) if self.cleared == 0 => return false,
            (true, true) => self.item_count,
            (true, false) => self.cleared + 1,
            (false, true) => 0,
            (false, false) => self.cleared - 1,
        };
        self.cleared = cleared;
        true
    }
}

/// All loaded locations, in load order (parents before their children).
#[derive(Debug, Clone, Default)]
pub struct Locations {
    pub locations: Vec<Location>,
    pub sections: Vec<Section>,
}

type RawRules = Vec<Vec<String>>;

impl Locations {
    /// Adds the locations of one JSON file. Returns the unsupported keys met
    /// (e.g. `parent`), so the caller can report them.
    pub fn add_json(&mut self, json: &Value) -> Result<Vec<String>> {
        if !json.is_array() {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "locations json is not an array",
            ));
        }
        let mut unsupported = Vec::new();
        self.add_node(json, "", &[], &[], ["", "", ""], &mut unsupported);
        Ok(unsupported)
    }

    fn add_node(
        &mut self,
        j: &Value,
        parent_id: &str,
        parent_access: &[Vec<String>],
        parent_visibility: &[Vec<String>],
        parent_imgs: [&str; 3],
        unsupported: &mut Vec<String>,
    ) {
        if let Some(arr) = j.as_array() {
            for v in arr {
                self.add_node(
                    v,
                    parent_id,
                    parent_access,
                    parent_visibility,
                    parent_imgs,
                    unsupported,
                );
            }
            return;
        }
        if !j.is_object() {
            return;
        }
        // ponytail: `parent` (rule source override) is reported, not applied; Emerald does not use it.
        if j.get("parent").is_some() {
            unsupported.push("location parent".into());
        }
        let name = j["name"].as_str().unwrap_or("").to_owned();
        let id = if parent_id.is_empty() {
            name.clone()
        } else {
            format!("{parent_id}/{name}")
        };
        // A taken ID becomes `ID[n]` (tracker.cpp:426-455); children still use `id`.
        let own_id = self.free_id(&id);
        let access = combine_rules(&j["access_rules"], parent_access);
        let visibility = combine_rules(&j["visibility_rules"], parent_visibility);
        let imgs = inherit_imgs(j, parent_imgs);
        let mut sections = Vec::new();
        for s in j["sections"].as_array().into_iter().flatten() {
            if !s.is_object() {
                continue;
            }
            let sec_name = s["name"].as_str().unwrap_or("").to_owned();
            let hosted_items = commasplit(s["hosted_item"].as_str().unwrap_or(""));
            let ref_path = s["ref"].as_str().map(str::to_owned);
            let default_count = i64::from(hosted_items.is_empty() && ref_path.is_none());
            let sec_imgs = inherit_imgs(s, imgs);
            sections.push(self.sections.len());
            self.sections.push(Section {
                full_id: format!("{own_id}/{sec_name}"),
                name: sec_name,
                item_count: s["item_count"].as_i64().unwrap_or(default_count),
                hosted_items,
                clear_as_group: s["clear_as_group"].as_bool().unwrap_or(false),
                ref_path,
                access_rules: parse_rules(&combine_rules(&s["access_rules"], &access)),
                visibility_rules: parse_rules(&combine_rules(&s["visibility_rules"], &visibility)),
                chest_unopened_img: sec_imgs[0].to_owned(),
                chest_opened_img: sec_imgs[1].to_owned(),
                overlay_background: sec_imgs[2].to_owned(),
                cleared: 0,
            });
        }
        self.locations.push(Location {
            id: own_id,
            name,
            access_rules: parse_rules(&access),
            visibility_rules: parse_rules(&visibility),
            map_locations: j["map_locations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m.is_object())
                .map(map_location)
                .collect(),
            sections,
        });
        self.add_node(&j["children"], &id, &access, &visibility, imgs, unsupported);
    }

    /// `id`, or if a loaded location has it, `id[n]` with the lowest `n` no loaded location has.
    // ponytail: linear scans, O(n²) over a pack's locations; fine at a few thousand.
    fn free_id(&self, id: &str) -> String {
        let taken = |c: &str| self.locations.iter().any(|l| l.id == c);
        if !taken(id) {
            return id.to_owned();
        }
        (1..)
            .map(|n| format!("{id}[{n}]"))
            .find(|c| !taken(c))
            .unwrap()
    }

    /// Location by exact ID, else (PopTracker's partial match) by name when `id` has no
    /// `/`, else by ID suffix `/<id>`. First match in load order wins.
    pub fn find_location(&self, id: &str) -> Option<usize> {
        let ls = &self.locations;
        ls.iter().position(|l| l.id == id).or_else(|| {
            if id.contains('/') {
                let suffix = format!("/{id}");
                ls.iter().position(|l| l.id.ends_with(&suffix))
            } else {
                ls.iter().position(|l| l.name == id)
            }
        })
    }

    /// Section by `<location>/<section>` (split at the last `/`; location as in
    /// [`Self::find_location`]).
    pub fn find_section(&self, path: &str) -> Option<usize> {
        let (loc, name) = path.rsplit_once('/')?;
        let loc = &self.locations[self.find_location(loc)?];
        loc.sections
            .iter()
            .copied()
            .find(|&i| self.sections[i].name == name)
    }

    /// The section whose state `idx` shows: its `ref` target, or itself.
    /// `None` for a `ref` that does not resolve.
    pub fn real_section(&self, idx: usize) -> Option<usize> {
        match &self.sections[idx].ref_path {
            Some(path) => self.find_section(path),
            None => Some(idx),
        }
    }
}

/// The node's chest images and overlay background, each its own string value or else inherited.
fn inherit_imgs<'a>(j: &'a Value, parent: [&'a str; 3]) -> [&'a str; 3] {
    let keys = [
        "chest_unopened_img",
        "chest_opened_img",
        "overlay_background",
    ];
    std::array::from_fn(|i| j[keys[i]].as_str().unwrap_or(parent[i]))
}

fn map_location(j: &Value) -> MapLocation {
    // A rules string is one group with one token (not split), even when empty.
    let rules = |v: &Value| match v {
        Value::String(s) => vec![parse_group(&[s])],
        _ => parse_rules(&combine_rules(v, &[])),
    };
    MapLocation {
        map: j["map"].as_str().unwrap_or("").to_owned(),
        x: to_int(&j["x"], 0),
        y: to_int(&j["y"], 0),
        size: to_int(&j["size"], -1),
        border_thickness: to_int(&j["border_thickness"], -1),
        shape: parse_shape(&j["shape"]),
        restrict_visibility_rules: rules(&j["restrict_visibility_rules"]),
        force_invisibility_rules: rules(&j["force_invisibility_rules"]),
    }
}

/// PopTracker's `to_int`: an integer, or a string `strtol` reads completely; else `dflt`.
fn parse_shape(v: &Value) -> Shape {
    match v.as_str() {
        Some("rect") => Shape::Rect,
        Some("diamond") => Shape::Diamond,
        Some("trapezoid") => Shape::Trapezoid,
        _ => Shape::Unspecified,
    }
}

/// One entry of a `Tracker:AddMaps` file (PopTracker 0.35.4 `map.cpp:19-27`, defaults `map.h:18-21`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapDef {
    pub img: String,
    pub location_size: i64,
    pub location_border_thickness: i64,
    pub location_shape: Shape,
}

impl MapDef {
    pub fn from_json(j: &Value) -> MapDef {
        MapDef {
            img: j["img"].as_str().unwrap_or("").to_owned(),
            location_size: to_int(&j["location_size"], 65),
            location_border_thickness: to_int(&j["location_border_thickness"], 8),
            location_shape: parse_shape(&j["location_shape"]),
        }
    }
}

fn to_int(v: &Value, dflt: i64) -> i64 {
    match v {
        Value::Number(n) => n.as_i64().unwrap_or(dflt),
        Value::String(s) => s
            .trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b')
            .parse()
            .unwrap_or(dflt),
        _ => dflt,
    }
}

/// Own rules combined with the inherited groups (see the module docs).
fn combine_rules(own: &Value, parent: &[Vec<String>]) -> RawRules {
    let own: RawRules = match own {
        Value::Array(groups) if !groups.is_empty() => groups
            .iter()
            .filter_map(|g| match g {
                Value::String(s) => Some(commasplit(s)),
                Value::Array(parts) => Some(
                    parts
                        .iter()
                        .filter_map(|p| p.as_str())
                        .map(str::to_owned)
                        .collect(),
                ),
                _ => None,
            })
            .collect(),
        Value::String(s) if !s.is_empty() => vec![vec![s.clone()]],
        _ => return parent.to_vec(),
    };
    if parent.is_empty() {
        return own;
    }
    own.iter()
        .flat_map(|g| parent.iter().map(move |p| [p.as_slice(), g].concat()))
        .collect()
}

/// PopTracker's comma split: parts trimmed of spaces, empty parts kept except a trailing one.
fn commasplit(s: &str) -> Vec<String> {
    let mut parts: Vec<String> = s
        .split(',')
        .map(|p| p.trim_matches(' ').to_owned())
        .collect();
    if parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts
}

fn parse_rules(raw: &[Vec<String>]) -> Vec<RuleGroup> {
    raw.iter().map(|g| parse_group(g)).collect()
}

/// Parses one AND group. A `{` token makes it and every later token of the group
/// "inspect" tokens, whose trailing `}` is dropped.
pub fn parse_group<S: AsRef<str>>(group: &[S]) -> RuleGroup {
    let mut inspect = false;
    group
        .iter()
        .map(|raw| {
            let mut s = raw.as_ref();
            if let Some(rest) = s.strip_prefix('{') {
                inspect = true;
                s = rest;
            }
            if inspect {
                s = s.strip_suffix('}').unwrap_or(s);
            }
            let optional = s.len() > 1 && s.starts_with('[') && s.ends_with(']');
            if optional {
                s = &s[1..s.len() - 1];
            }
            Token {
                inspect,
                optional,
                kind: parse_token(s),
            }
        })
        .collect()
}

fn parse_token(s: &str) -> TokenKind {
    if s.is_empty() {
        return TokenKind::Always;
    }
    if let Some(rest) = s.strip_prefix('^') {
        return match rest.strip_prefix('$') {
            Some(f) if !f.is_empty() => {
                let (name, args) = split_func(f);
                TokenKind::Level { name, args }
            }
            _ => TokenKind::Invalid,
        };
    }
    if let Some(path) = s.strip_prefix('@') {
        return TokenKind::Ref(path.to_owned());
    }
    let (s, count) = match s.split_once(':') {
        Some((s, n)) => (s, atoi(n)),
        None => (s, 1),
    };
    match s.strip_prefix('$') {
        Some(f) => {
            let (name, args) = split_func(f);
            TokenKind::Func { name, args, count }
        }
        None => TokenKind::Code {
            code: s.to_owned(),
            count,
        },
    }
}

/// `name|a|b` → (`name`, [`a`, `b`]).
fn split_func(f: &str) -> (String, Vec<String>) {
    let mut parts = f.split('|').map(str::to_owned);
    let name = parts.next().unwrap_or_default();
    (name, parts.collect())
}

/// C `atoi`: optional leading whitespace and sign, then digits; anything else gives 0.
fn atoi(s: &str) -> i64 {
    let s = s.trim_start();
    let (neg, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let n = digits
        .bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |n, d| {
            n.saturating_mul(10).saturating_add(i64::from(d - b'0'))
        });
    if neg { -n } else { n }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minipack() -> Locations {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/minipack/locations/locations.json"
        );
        let mut locs = Locations::default();
        let unsupported = locs
            .add_json(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
            .unwrap();
        assert_eq!(unsupported, ["location parent"]);
        locs
    }

    fn loc<'a>(locs: &'a Locations, id: &str) -> &'a Location {
        locs.locations.iter().find(|l| l.id == id).unwrap()
    }

    fn sec<'a>(locs: &'a Locations, path: &str) -> &'a Section {
        &locs.sections[locs.find_section(path).unwrap()]
    }

    fn code(code: &str, count: i64) -> TokenKind {
        TokenKind::Code {
            code: code.into(),
            count,
        }
    }

    #[test]
    fn ids_are_nested_paths_with_exact_names() {
        let locs = minipack();
        let ids: Vec<_> = locs.locations.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "Overworld",
                "Overworld/Cave",
                "Overworld/Cave/\u{200b}Inner",
                "Overworld/Town",
                "Forms",
                "Forms/Str",
                "Forms/Arr",
                "Forms/Parent",
            ]
        );
        assert_eq!(
            sec(&locs, "Overworld/Cave/\u{200b}Inner/\u{200b}Item").full_id,
            "Overworld/Cave/\u{200b}Inner/\u{200b}Item"
        );
    }

    /// PopTracker 0.35.4 (`Tracker::AddLocations`, tracker.cpp:426-455) renames a location whose
    /// ID is taken to `ID[n]`, lowest free `n`, and its sections follow. Children are named
    /// from the original ID, so they may be renamed in turn.
    #[test]
    fn duplicate_location_ids_are_renamed_with_a_free_index() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/minipack/locations/duplicate.json"
        );
        let mut locs = Locations::default();
        locs.add_json(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
            .unwrap();
        let ids: Vec<_> = locs.locations.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["Dup", "Dup/Kid", "Dup[1]", "Dup[2]", "Dup/Kid[1]"]);
        let secs: Vec<_> = locs.sections.iter().map(|s| s.full_id.as_str()).collect();
        assert_eq!(
            secs,
            ["Dup/S", "Dup/Kid/K", "Dup[1]/S", "Dup[2]/S", "Dup/Kid[1]/K"]
        );
        assert_eq!(locs.find_section("Dup[2]/S"), Some(3));
        assert_eq!(locs.locations[3].name, "Dup");
    }

    #[test]
    fn child_rules_are_parent_groups_combined_with_its_own() {
        let locs = minipack();
        let cave = loc(&locs, "Overworld/Cave");
        assert_eq!(
            cave.access_rules,
            [
                parse_group(&["sword", "$has|lamp|2", "[shield]"]),
                parse_group(&["bow", "$has|lamp|2", "[shield]"]),
                parse_group(&["sword", "mode:2", "a,b"]),
                parse_group(&["bow", "mode:2", "a,b"]),
            ]
        );
        assert_eq!(
            cave.visibility_rules,
            [parse_group(&["map_on"])],
            "inherited unchanged"
        );
        let inner = loc(&locs, "Overworld/Cave/\u{200b}Inner");
        assert_eq!(inner.access_rules, cave.access_rules);
        assert_eq!(
            sec(&locs, "Overworld/Cave/Chest").access_rules,
            cave.access_rules
        );
        let boss = &sec(&locs, "Overworld/Cave/Boss").access_rules;
        assert_eq!(boss.len(), 4);
        assert_eq!(
            boss[0],
            parse_group(&["sword", "$has|lamp|2", "[shield]", "{}"])
        );
    }

    #[test]
    fn string_and_array_rule_forms_parse_identically() {
        let locs = minipack();
        assert_eq!(
            loc(&locs, "Forms/Str").access_rules,
            [vec![Token {
                inspect: false,
                optional: false,
                kind: code("sword", 1),
            }]]
        );
        assert_eq!(
            loc(&locs, "Forms/Str").access_rules,
            loc(&locs, "Forms/Arr").access_rules
        );
    }

    #[test]
    fn tokens_parse_markers_counts_funcs_and_refs() {
        let g = parse_group(&["[$has|lamp|2]", "mode:2", "a,b", "@A/B", "x:y"]);
        let kinds: Vec<_> = g.iter().map(|t| (t.optional, t.kind.clone())).collect();
        assert_eq!(
            kinds,
            [
                (
                    true,
                    TokenKind::Func {
                        name: "has".into(),
                        args: vec!["lamp".into(), "2".into()],
                        count: 1,
                    }
                ),
                (false, code("mode", 2)),
                (false, code("a,b", 1)),
                (false, TokenKind::Ref("A/B".into())),
                (false, code("x", 0)),
            ]
        );
        assert!(g.iter().all(|t| !t.inspect));
    }

    #[test]
    fn inspect_braces_and_level_rules() {
        let locs = minipack();
        let odd = &sec(&locs, "Overworld/Cave/Odd").access_rules;
        // each of Cave's 4 groups ++ ["^$level|x", "{@Overworld/Cave/Chest}"], then each ++ ["^nope"]
        assert_eq!(odd.len(), 8);
        assert_eq!(
            odd[0][3..],
            [
                Token {
                    inspect: false,
                    optional: false,
                    kind: TokenKind::Level {
                        name: "level".into(),
                        args: vec!["x".into()],
                    },
                },
                Token {
                    inspect: true,
                    optional: false,
                    kind: TokenKind::Ref("Overworld/Cave/Chest".into()),
                },
            ]
        );
        assert_eq!(odd[4].last().unwrap().kind, TokenKind::Invalid);
        let g = parse_group(&["{a", "[b]}", "c}"]);
        assert!(g.iter().all(|t| t.inspect));
        assert_eq!(g[1].kind, code("b", 1));
        assert!(g[1].optional);
        assert_eq!(g[2].kind, code("c", 1));
        assert_eq!(parse_group(&["{}"])[0].kind, TokenKind::Always);
    }

    #[test]
    fn item_count_defaults_and_hosted_items() {
        let locs = minipack();
        assert_eq!(sec(&locs, "Overworld/Cave/Chest").item_count, 3);
        let boss = sec(&locs, "Overworld/Cave/Boss");
        assert_eq!((boss.item_count, boss.clear_as_group), (0, true));
        assert_eq!(boss.hosted_items, ["boss_a", "boss_b"]);
        assert_eq!(sec(&locs, "Overworld/Cave/Odd").item_count, 1);
        assert_eq!(sec(&locs, "Overworld/Town/").item_count, 0, "ref");
    }

    #[test]
    fn lookups_match_exact_then_name_then_suffix() {
        let locs = minipack();
        assert_eq!(
            locs.find_location("Cave"),
            locs.find_location("Overworld/Cave")
        );
        assert_eq!(
            locs.find_section("Cave/\u{200b}Inner/\u{200b}Item"),
            locs.find_section("Overworld/Cave/\u{200b}Inner/\u{200b}Item")
        );
        assert!(
            locs.find_section("Cave/\u{200b}Inner/Item").is_none(),
            "exact names"
        );
        assert!(
            locs.find_section("ave/Chest").is_none(),
            "suffix starts at a /"
        );
    }

    #[test]
    fn ref_section_resolves_to_its_target() {
        let locs = minipack();
        let r = locs.find_section("Overworld/Town/").unwrap();
        assert_eq!(
            locs.real_section(r),
            locs.find_section("Overworld/Cave/Chest")
        );
        let lost = locs.find_section("Overworld/Town/Lost").unwrap();
        assert_eq!(locs.real_section(lost), None);
    }

    #[test]
    fn available_chest_count_follows_poptracker_clamping() {
        let mut locs = minipack();
        let i = locs.find_section("Cave/Chest").unwrap();
        let s = &mut locs.sections[i];
        assert!(s.set_available_chest_count(1));
        assert_eq!(s.available_chest_count(), 1);
        assert!(!s.set_available_chest_count(-2), "negative is ignored");
        assert!(s.set_available_chest_count(9));
        assert_eq!(s.available_chest_count(), 3, "above the count unchecks all");
    }

    #[test]
    fn map_locations_parse_with_poptracker_defaults() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/minipack/locations/map.json"
        );
        let mut locs = Locations::default();
        locs.add_json(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
            .unwrap();
        assert!(loc(&locs, "Map").map_locations.is_empty());
        assert_eq!(
            loc(&locs, "Map/Hut").map_locations,
            [
                MapLocation {
                    map: "world".into(),
                    x: 10,
                    y: 20,
                    size: 16,
                    border_thickness: -1,
                    shape: Shape::Diamond,
                    restrict_visibility_rules: vec![
                        parse_group(&["sword", "bow"]),
                        parse_group(&["map_on"])
                    ],
                    force_invisibility_rules: vec![parse_group(&["hidden"])],
                },
                MapLocation {
                    map: "inset".into(),
                    x: 0,
                    y: 0,
                    size: -1,
                    border_thickness: 3,
                    shape: Shape::Unspecified,
                    restrict_visibility_rules: vec![],
                    force_invisibility_rules: vec![parse_group(&[""])],
                },
            ],
            "a float x is 0, an unknown shape unspecified, a non-object skipped"
        );
    }

    #[test]
    fn chest_images_and_overlay_background_inherit_from_parents() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/minipack/locations/map.json"
        );
        let mut locs = Locations::default();
        locs.add_json(&serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap())
            .unwrap();
        let imgs = |s: &Section| {
            (
                s.chest_unopened_img.clone(),
                s.chest_opened_img.clone(),
                s.overlay_background.clone(),
            )
        };
        assert_eq!(
            imgs(sec(&locs, "Map/Hut/Pot")),
            (
                "images/closed.png".into(),
                "images/hut_open.png".into(),
                "#80000000".into()
            )
        );
        assert_eq!(
            imgs(sec(&locs, "Map/Hut/Bed")),
            (
                "images/bed.png".into(),
                "images/hut_open.png".into(),
                "#80000000".into()
            ),
            "a non-string value inherits"
        );
        assert_eq!(
            imgs(sec(&minipack(), "Overworld/Cave/Chest")),
            (String::new(), String::new(), String::new())
        );
    }

    #[test]
    fn commasplit_keeps_inner_empties_and_drops_a_trailing_one() {
        assert_eq!(commasplit(" a , ,b,"), ["a", "", "b"]);
        assert!(commasplit("").is_empty());
    }
}
