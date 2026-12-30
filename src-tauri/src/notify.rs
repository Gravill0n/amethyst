//! Desktop notifications: which ones a change calls for, and their text, from the same
//! `messages/{en,fr}.json` as the UI. No Tauri here: `app.rs` shows the [`Note`]s.
//!
//! Player, item and location names come from the AP server and notification servers may render
//! markup, so the order matters: each value is cleaned and capped, then placeholders are filled in
//! one pass, then the finished body (not the title, which is plain text) goes through
//! [`escape_body`].

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::ap::slot::HintRow;
use crate::room::{CLIENT_GOAL, SlotView, hint_key};

/// A remote name longer than this is cut.
const VALUE_MAX_CHARS: usize = 80;

/// Players a "Goal reached" note names before it ends in "…".
const GOAL_NAMES: usize = 10;

/// A slot (or the goals) is reported once nothing about it changed for this long…
const QUIET: Duration = Duration::from_secs(2);
/// …or this long after its first pending change.
const MAX_WAIT: Duration = Duration::from_secs(10);

/// `HintStatus` of a found hint.
const HINT_FOUND: i64 = 40;

static EN: LazyLock<Map<String, Value>> =
    LazyLock::new(|| parse(include_str!("../../messages/en.json")));
static FR: LazyLock<Map<String, Value>> =
    LazyLock::new(|| parse(include_str!("../../messages/fr.json")));

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Locale {
    #[default]
    En,
    Fr,
}

/// One desktop notification, ready to show: `body` already went through [`escape_body`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub body: String,
}

/// When to report what is pending: [`QUIET`] after the last change, or [`MAX_WAIT`] after the
/// first pending one. None while nothing is pending.
#[derive(Default)]
struct Window(Option<Times>);

struct Times {
    first: Instant,
    last: Instant,
}

impl Window {
    /// Whether to report now, which closes the window. `changed`: since the last call.
    fn due(&mut self, now: Instant, pending: bool, changed: bool) -> bool {
        if !pending {
            self.0 = None;
            return false;
        }
        let t = self.0.get_or_insert(Times {
            first: now,
            last: now,
        });
        if changed {
            t.last = now;
        }
        let due = now >= t.last + QUIET || now >= t.first + MAX_WAIT;
        if due {
            self.0 = None;
        }
        due
    }
}

/// One of your slots.
struct Slot {
    /// The baseline: its hints when last reported, or when nothing was pending. None until its
    /// first list is read.
    hints: Option<Arc<Vec<HintRow>>>,
    /// The last view, to tell when anything about the slot changed.
    seen: SlotView,
    window: Window,
}

/// Compares a room's slots with the last state it reported. One per runner: it starts knowing
/// nothing, and the first known value of anything is adopted without a note.
#[derive(Default)]
pub struct Notifier {
    /// Each slot's last known `ClientStatus`, without the goals in `reached`. An unknown status
    /// never replaces a known one.
    goals: HashMap<String, i64>,
    /// Players whose goal is not reported yet, in the order they reached it.
    reached: Vec<String>,
    goal_window: Window,
    /// Your slots, by name.
    slots: HashMap<String, Slot>,
}

impl Notifier {
    /// Takes `views` in and returns the notes due at `now`: one per slot of yours, and one shared
    /// by the players who reached their goal, yours or not. While [`Self::is_pending`], call it
    /// again even if nothing changes.
    pub fn update(&mut self, now: Instant, locale: Locale, views: &[SlotView]) -> Vec<Note> {
        let mut notes = Vec::new();
        for v in views.iter().filter(|v| v.mine) {
            notes.extend(self.slot_note(now, locale, v));
        }
        notes.extend(self.goal_note(now, locale, views));
        notes
    }

    /// Whether something waits for its quiet window to end.
    pub fn is_pending(&self) -> bool {
        self.goal_window.0.is_some() || self.slots.values().any(|s| s.window.0.is_some())
    }

    fn slot_note(&mut self, now: Instant, locale: Locale, v: &SlotView) -> Option<Note> {
        let slot = self.slots.entry(v.name.clone()).or_insert_with(|| Slot {
            hints: None,
            seen: v.clone(),
            window: Window::default(),
        });
        let changed = slot.seen != *v;
        if changed {
            slot.seen = v.clone();
        }
        let line = hint_line(locale, slot.hints.as_deref(), v.hints.as_deref());
        let due = slot.window.due(now, line.is_some(), changed);
        if (due || line.is_none()) && v.hints.is_some() {
            slot.hints = v.hints.clone();
        }
        line.filter(|_| due).map(|line| Note {
            title: clean(&v.name),
            body: escape_body(&line),
        })
    }

    fn goal_note(&mut self, now: Instant, locale: Locale, views: &[SlotView]) -> Option<Note> {
        let before = self.reached.len();
        for v in views {
            let Some(status) = v.goal_status else {
                continue;
            };
            if self.reached.contains(&v.name) {
                continue;
            }
            let known = self.goals.get(&v.name);
            if status == CLIENT_GOAL && known.is_some_and(|k| *k != CLIENT_GOAL) {
                self.reached.push(v.name.clone());
            } else {
                self.goals.insert(v.name.clone(), status);
            }
        }
        let count = self.reached.len();
        if !self.goal_window.due(now, count > 0, count > before) {
            return None;
        }
        let mut names: Vec<_> = self.reached.iter().map(|n| clean(n)).collect();
        if count > GOAL_NAMES {
            names.truncate(GOAL_NAMES);
            names.push("…".to_owned());
        }
        for name in self.reached.drain(..) {
            self.goals.insert(name, CLIENT_GOAL);
        }
        Some(Note {
            title: text(locale, "notify_goal_reached", &[]),
            body: escape_body(&names.join(", ")),
        })
    }
}

/// The line about the unfound hints of `now` that are not in `before`: None without one, or
/// without a list to compare.
fn hint_line(
    locale: Locale,
    before: Option<&Vec<HintRow>>,
    now: Option<&Vec<HintRow>>,
) -> Option<String> {
    let known: HashSet<_> = before?.iter().map(hint_key).collect();
    let new: Vec<_> = now?
        .iter()
        .filter(|h| !h.found && h.status != HINT_FOUND && !known.contains(&hint_key(h)))
        .collect();
    match new[..] {
        [] => None,
        [h] => Some(text(
            locale,
            "notify_hint_one",
            &[
                ("receiving", &h.receiving),
                ("item", &h.item),
                ("finding", &h.finding),
                ("location", &h.location),
            ],
        )),
        _ => Some(text(
            locale,
            "notify_hint_many",
            &[("count", &new.len().to_string())],
        )),
    }
}

/// The message `key` with each `{name}` replaced by its cleaned value from `args`. Not escaped: see
/// [`escape_body`]. An unknown key gives the key itself.
pub fn text(locale: Locale, key: &str, args: &[(&str, &str)]) -> String {
    fill(message(locale, key).unwrap_or(key), args)
}

/// `value` on one line, at most [`VALUE_MAX_CHARS`] characters.
///
/// Control characters, line and paragraph separators and the bidi controls (marks, embeddings,
/// overrides, isolates) become spaces: a remote name could otherwise reorder the text around it.
/// Other format characters stay, since emoji and some scripts need the zero-width joiners.
pub fn clean(value: &str) -> String {
    value
        .chars()
        .take(VALUE_MAX_CHARS)
        .map(|c| match c {
            '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// Escapes the markup of a finished notification body. Linux only: the plugin passes the body
/// through there, and its Windows backend already escapes.
pub fn escape_body(body: &str) -> String {
    if cfg!(target_os = "linux") {
        body.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    } else {
        body.to_owned()
    }
}

fn parse(json: &str) -> Map<String, Value> {
    serde_json::from_str(json).expect("the embedded messages are a JSON object")
}

fn message(locale: Locale, key: &str) -> Option<&'static str> {
    let messages = match locale {
        Locale::En => &EN,
        Locale::Fr => &FR,
    };
    messages.get(key)?.as_str()
}

/// One pass over `template`, so a value containing `{other}` is never expanded. A placeholder
/// without an argument stays as it is.
fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        out.push_str(before);
        let hit = after.split_once('}').and_then(|(name, tail)| {
            let (_, value) = args.iter().find(|(k, _)| *k == name)?;
            Some((value, tail))
        });
        if let Some((value, tail)) = hit {
            out.push_str(&clean(value));
            rest = tail;
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::LogicView;

    /// The slots `names` with their goal statuses; the first one is yours.
    fn views(rows: &[(&str, Option<i64>)]) -> Vec<SlotView> {
        rows.iter()
            .enumerate()
            .map(|(i, (name, goal_status))| SlotView {
                name: (*name).to_owned(),
                mine: i == 0,
                goal_status: *goal_status,
                hints: None,
                logic: LogicView::Unavailable,
            })
            .collect()
    }

    fn goal_note(body: &str) -> Note {
        Note {
            title: "Goal reached".into(),
            body: body.into(),
        }
    }

    /// A notifier and its clock.
    struct Run {
        notifier: Notifier,
        now: Instant,
        locale: Locale,
    }

    impl Run {
        fn new(locale: Locale) -> Run {
            Run {
                notifier: Notifier::default(),
                now: Instant::now(),
                locale,
            }
        }

        /// The notes for `views`, seen `ms` after the last ones.
        fn after(&mut self, ms: u64, views: &[SlotView]) -> Vec<Note> {
            self.now += Duration::from_millis(ms);
            self.notifier.update(self.now, self.locale, views)
        }

        /// The notes for `views` once they stayed the same for 2 s. None come before that.
        fn settle(&mut self, views: &[SlotView]) -> Vec<Note> {
            assert_eq!(self.after(0, views), [], "at once");
            assert_eq!(self.after(1999, views), [], "too early");
            let notes = self.after(1, views);
            assert!(!self.notifier.is_pending());
            notes
        }
    }

    #[test]
    fn a_goal_reached_by_any_player_gives_one_note() {
        for player in ["Alice", "Bob"] {
            let status = |s| views(&[("Alice", s), ("Bob", s)]);
            let mut run = Run::new(Locale::En);
            assert_eq!(run.settle(&status(Some(20))), []);
            let mut reached = status(Some(20));
            reached
                .iter_mut()
                .find(|v| v.name == player)
                .unwrap()
                .goal_status = Some(30);
            assert_eq!(run.settle(&reached), [goal_note(player)]);
            assert_eq!(run.settle(&reached), [], "reported once");
        }
    }

    #[test]
    fn goals_reached_together_share_one_note_in_the_given_language() {
        let mut run = Run::new(Locale::Fr);
        run.settle(&views(&[
            ("Alice", Some(20)),
            ("Bob", Some(5)),
            ("Cleo", Some(20)),
        ]));
        let notes = run.settle(&views(&[
            ("Alice", Some(30)),
            ("Bob", Some(30)),
            ("Cleo", Some(20)),
        ]));
        assert_eq!(
            notes,
            [Note {
                title: "Objectif atteint".into(),
                body: "Alice, Bob".into(),
            }]
        );
    }

    #[test]
    fn goals_reached_within_2_s_of_each_other_share_one_note() {
        let goals = |a, b, c| views(&[("Alice", Some(a)), ("Bob", Some(b)), ("Cleo", Some(c))]);
        let mut run = Run::new(Locale::En);
        assert_eq!(run.after(0, &goals(20, 20, 20)), []);
        assert_eq!(run.after(500, &goals(20, 30, 20)), []);
        assert_eq!(run.after(1900, &goals(30, 30, 20)), []);
        assert_eq!(run.after(1900, &goals(30, 30, 20)), []);
        assert_eq!(
            run.after(100, &goals(30, 30, 20)),
            [goal_note("Bob, Alice")]
        );
        assert_eq!(run.settle(&goals(30, 30, 30)), [goal_note("Cleo")]);
    }

    /// `ClientStatus` 0 is a real value: the server sets it when a slot's last client leaves.
    #[test]
    fn a_goal_right_after_the_players_client_was_away_is_reported() {
        let mut run = Run::new(Locale::En);
        run.settle(&views(&[("Alice", Some(0))]));
        assert_eq!(
            run.settle(&views(&[("Alice", Some(30))])),
            [goal_note("Alice")]
        );
    }

    #[test]
    fn the_first_status_read_is_adopted_silently() {
        let mut run = Run::new(Locale::En);
        // Bob is read later than Alice; both had already reached their goal.
        for bob in [None, Some(30), Some(30)] {
            let v = views(&[("Alice", Some(30)), ("Bob", bob)]);
            assert_eq!(run.settle(&v), []);
        }
    }

    #[test]
    fn an_unknown_status_never_replaces_a_known_one() {
        let mut run = Run::new(Locale::En);
        let mut goal = |status| run.settle(&views(&[("Alice", status)]));
        assert_eq!(goal(Some(20)), []);
        assert_eq!(goal(None), []);
        assert_eq!(goal(Some(30)), [goal_note("Alice")], "reached while away");
        assert_eq!(goal(None), []);
        assert_eq!(goal(Some(30)), [], "the same goal read again");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn player_names_are_cleaned_and_escaped_in_the_body() {
        let (a, b) = ("<b>A & B</b>\n", "x".repeat(500));
        let mut run = Run::new(Locale::En);
        run.settle(&views(&[(a, Some(20)), (&b, Some(20))]));
        assert_eq!(
            run.settle(&views(&[(a, Some(30)), (&b, Some(30))])),
            [goal_note(&format!(
                "&lt;b&gt;A &amp; B&lt;/b&gt; , {}",
                "x".repeat(80)
            ))]
        );
    }

    #[test]
    fn a_long_list_of_players_is_cut() {
        let names: Vec<String> = (1..=12).map(|i| format!("P{i}")).collect();
        let all = |count: usize, status| {
            let rows: Vec<_> = names[..count]
                .iter()
                .map(|n| (n.as_str(), status))
                .collect();
            views(&rows)
        };
        for (count, body) in [
            (10, "P1, P2, P3, P4, P5, P6, P7, P8, P9, P10"),
            (11, "P1, P2, P3, P4, P5, P6, P7, P8, P9, P10, …"),
            (12, "P1, P2, P3, P4, P5, P6, P7, P8, P9, P10, …"),
        ] {
            let mut run = Run::new(Locale::En);
            run.settle(&all(count, Some(20)));
            assert_eq!(run.settle(&all(count, Some(30))), [goal_note(body)]);
        }
    }

    /// Bob's Potion for Alice, at `location` of Bob's world.
    fn hint(location: &str) -> HintRow {
        HintRow {
            receiving: "Alice".into(),
            finding: "Bob".into(),
            item: "Potion".into(),
            location: location.into(),
            entrance: String::new(),
            found: false,
            status: 0,
            item_flags: 0,
        }
    }

    /// Your slot `name` with these hints.
    fn hinted(name: &str, hints: &[HintRow]) -> SlotView {
        SlotView {
            name: name.into(),
            mine: true,
            goal_status: Some(20),
            hints: Some(Arc::new(hints.to_vec())),
            logic: LogicView::Unavailable,
        }
    }

    fn note(title: &str, body: &str) -> Note {
        Note {
            title: title.into(),
            body: body.into(),
        }
    }

    #[test]
    fn one_new_hint_is_spelled_out() {
        for (locale, body) in [
            (
                Locale::En,
                "New hint: Alice's Potion is at Cave in Bob's world",
            ),
            (
                Locale::Fr,
                "Nouvel indice : Potion pour Alice, chez Bob (lieu : Cave)",
            ),
        ] {
            let mut run = Run::new(locale);
            assert_eq!(run.settle(&[hinted("Alice", &[hint("Lab")])]), []);
            let v = [hinted("Alice", &[hint("Lab"), hint("Cave")])];
            assert_eq!(run.settle(&v), [note("Alice", body)]);
            assert_eq!(run.settle(&v), [], "reported once");
        }
    }

    #[test]
    fn several_new_hints_give_one_count() {
        let mut run = Run::new(Locale::Fr);
        run.settle(&[hinted("Alice", &[])]);
        // The same item in two places: two hints.
        let two = [hinted("Alice", &[hint("Lab"), hint("Cave")])];
        assert_eq!(run.settle(&two), [note("Alice", "2 nouveaux indices")]);

        let mut run = Run::new(Locale::En);
        run.settle(&[hinted("Alice", &[])]);
        let rows: Vec<_> = (0..200).map(|i| hint(&format!("Spot {i}"))).collect();
        for n in 1..200 {
            assert_eq!(run.after(5, &[hinted("Alice", &rows[..n])]), []);
        }
        assert_eq!(
            run.settle(&[hinted("Alice", &rows)]),
            [note("Alice", "200 new hints")]
        );
    }

    #[test]
    fn a_hint_between_two_of_your_slots_gives_one_note_on_each() {
        let both = |rows: &[HintRow]| [hinted("Alice", rows), hinted("Bob", rows)];
        let mut run = Run::new(Locale::En);
        run.settle(&both(&[]));
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(
            run.settle(&both(&[hint("Cave")])),
            [note("Alice", body), note("Bob", body)]
        );
    }

    #[test]
    fn a_found_hint_or_a_new_status_gives_no_note() {
        let found = |location| HintRow {
            found: true,
            status: 40,
            ..hint(location)
        };
        let mut run = Run::new(Locale::En);
        run.settle(&[hinted("Alice", &[hint("Lab")])]);
        let priority = HintRow {
            status: 30,
            ..hint("Lab")
        };
        assert_eq!(run.settle(&[hinted("Alice", &[priority])]), []);
        assert_eq!(run.settle(&[hinted("Alice", &[found("Lab")])]), []);
        let arrived = [hinted("Alice", &[found("Lab"), found("Cave")])];
        assert_eq!(run.settle(&arrived), [], "already found on arrival");

        // Found before it could be reported.
        let mut rows = vec![found("Lab"), found("Cave"), hint("Shop")];
        assert_eq!(run.after(0, &[hinted("Alice", &rows)]), []);
        assert!(run.notifier.is_pending());
        rows[2] = found("Shop");
        assert_eq!(run.settle(&[hinted("Alice", &rows)]), []);
    }

    #[test]
    fn the_first_hint_list_and_a_list_read_again_give_no_note() {
        let mut run = Run::new(Locale::En);
        let unread = SlotView {
            hints: None,
            ..hinted("Alice", &[])
        };
        assert_eq!(run.settle(&[unread]), []);
        let rows = [hint("Lab"), hint("Cave")];
        assert_eq!(run.settle(&[hinted("Alice", &rows)]), [], "first list");
        assert_eq!(
            run.settle(&[hinted("Alice", &rows)]),
            [],
            "after a reconnect"
        );
    }

    #[test]
    fn a_stream_of_hints_is_reported_10_s_after_its_first() {
        let rows: Vec<_> = (0..30).map(|i| hint(&format!("Spot {i}"))).collect();
        let mut run = Run::new(Locale::En);
        run.settle(&[hinted("Alice", &[])]);
        let mut shown = Vec::new();
        // One more hint each second, from second 0.
        for second in 0..22 {
            let v = [hinted("Alice", &rows[..=second])];
            let ms = if second == 0 { 0 } else { 1000 };
            for n in run.after(ms, &v) {
                shown.push((second, n.body));
            }
        }
        assert_eq!(
            shown,
            [(10, "11 new hints".to_owned()), (21, "11 new hints".into())]
        );
    }

    #[test]
    fn each_slot_has_its_own_window() {
        let v = |a: &[HintRow], b: &[HintRow]| [hinted("Alice", a), hinted("Bob", b)];
        let one = [hint("Cave")];
        let titles =
            |notes: Vec<Note>| -> Vec<String> { notes.into_iter().map(|n| n.title).collect() };
        let mut run = Run::new(Locale::En);
        run.settle(&v(&[], &[]));
        assert_eq!(run.after(0, &v(&one, &[])), []);
        assert_eq!(run.after(1500, &v(&one, &one)), []);
        assert_eq!(titles(run.after(500, &v(&one, &one))), ["Alice"]);
        assert_eq!(titles(run.after(1500, &v(&one, &one))), ["Bob"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_hints_names_are_cleaned_and_escaped_in_the_body_only() {
        let row = HintRow {
            item: "<i>{location}</i>\n".into(),
            ..hint("Rock & Roll")
        };
        let mut run = Run::new(Locale::En);
        run.settle(&[hinted("<b>A</b>\n", &[])]);
        assert_eq!(
            run.settle(&[hinted("<b>A</b>\n", &[row])]),
            [note(
                "<b>A</b> ",
                "New hint: Alice's &lt;i&gt;{location}&lt;/i&gt;  is at Rock &amp; Roll in Bob's world"
            )]
        );
    }

    #[test]
    fn text_follows_the_locale() {
        assert_eq!(text(Locale::En, "notify_goal_reached", &[]), "Goal reached");
        assert_eq!(
            text(Locale::Fr, "notify_goal_reached", &[]),
            "Objectif atteint"
        );
    }

    #[test]
    fn text_fills_the_placeholders_of_a_message() {
        let args = [("name", "Lab\nroom")];
        assert_eq!(text(Locale::En, "rooms_open_room", &args), "Open Lab room");
        assert_eq!(
            text(Locale::Fr, "rooms_open_room", &args),
            "Ouvrir Lab room"
        );
    }

    /// Reads this file, so a key added later is checked without being listed here.
    #[test]
    fn every_notification_key_is_a_plain_string_in_both_languages() {
        let keys: Vec<&str> = include_str!("notify.rs")
            .split('"')
            .filter(|s| s.strip_prefix("notify_").is_some_and(|k| !k.is_empty()))
            .collect();
        assert!(keys.contains(&"notify_goal_reached"));
        for key in keys {
            for locale in [Locale::En, Locale::Fr] {
                assert!(
                    message(locale, key).is_some_and(|m| !m.is_empty()),
                    "{key} in {locale:?}"
                );
            }
        }
    }

    #[test]
    fn a_value_that_looks_like_a_placeholder_is_not_expanded() {
        let args = [("player", "{item}"), ("item", "{player}")];
        assert_eq!(
            fill("{player} found {item}, {item}!", &args),
            "{item} found {player}, {player}!"
        );
    }

    #[test]
    fn braces_that_match_no_argument_stay() {
        assert_eq!(fill("{a} {b {n} {", &[("n", "1")]), "{a} {b 1 {");
    }

    #[test]
    fn filled_values_are_cleaned() {
        let long = "é".repeat(500);
        assert_eq!(
            fill("<{n}>", &[("n", &long)]),
            format!("<{}>", "é".repeat(80))
        );
    }

    #[test]
    fn clean_keeps_a_value_on_one_line() {
        assert_eq!(
            clean("a\nb\tc\u{1b}d\u{85}e\u{2028}f\u{2029}g"),
            "a b c d e f g"
        );
    }

    #[test]
    fn clean_neutralises_bidi_controls() {
        for c in "\u{61c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}".chars() {
            assert_eq!(clean(&format!("a{c}b")), "a b", "U+{:04X}", c as u32);
        }
    }

    #[test]
    fn clean_keeps_ordinary_names() {
        // The family emoji is held together by zero-width joiners.
        for name in ["Zoé & <Max>", "שלום", "👨\u{200d}👩\u{200d}👧"] {
            assert_eq!(clean(name), name);
        }
    }

    #[test]
    fn clean_caps_characters_not_bytes() {
        assert_eq!(clean(&"é".repeat(80)), "é".repeat(80));
        assert_eq!(clean(&"é".repeat(81)), "é".repeat(80));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_body_is_escaped_on_linux() {
        assert_eq!(
            escape_body(r#"<a href="x">A & B</a>"#),
            r#"&lt;a href="x"&gt;A &amp; B&lt;/a&gt;"#
        );
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_body_is_left_to_the_backend_elsewhere() {
        assert_eq!(escape_body("<b>A & B</b>"), "<b>A & B</b>");
    }

    /// A title is the output of `text` or `clean`, never of `escape_body`.
    #[test]
    fn a_title_is_not_escaped() {
        assert_eq!(
            fill("{slot} · new", &[("slot", "<b>A & B</b>")]),
            "<b>A & B</b> · new"
        );
    }

    /// Capping comes first, so it can't cut `&amp;` in half.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_capped_value_is_escaped_whole() {
        assert_eq!(
            escape_body(&fill("{n}", &[("n", &"&".repeat(500))])),
            "&amp;".repeat(80)
        );
    }
}
