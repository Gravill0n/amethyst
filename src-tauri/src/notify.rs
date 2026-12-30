//! Desktop notifications: which ones a change calls for, and their text, from the same
//! `messages/{en,fr}.json` as the UI. No Tauri here: `app.rs` shows the [`Note`]s.
//!
//! Player, item and location names come from the AP server and notification servers may render
//! markup, so the order matters: each value is cleaned and capped, then placeholders are filled in
//! one pass, then the finished body (not the title, which is plain text) goes through
//! [`escape_body`].

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ap::datapackage::GameNames;
use crate::ap::slot::HintRow;
use crate::room::{CLIENT_GOAL, CaughtUp, Goal, LogicView, PackId, SlotView, hint_key};
use crate::settings::NotifyTypes;
use crate::slots::Overrides;

/// A remote name longer than this is cut.
const VALUE_MAX_CHARS: usize = 80;

/// Players a "Goal reached" note names before it ends in "…".
const GOAL_NAMES: usize = 10;

/// A slot (or the goals) is reported once nothing about it changed for this long…
const QUIET: Duration = Duration::from_secs(2);
/// …or this long after its first pending change (see [`Notifier::slot_note`] for a slot's logic).
const MAX_WAIT: Duration = Duration::from_secs(10);
/// Least time between two notes of a slot, or two about goals reached. What is due meanwhile stays
/// pending and joins the next one.
const MIN_GAP: Duration = Duration::from_secs(10);
/// How long after a slot first connects its report about what came before the run waits for both its
/// hints and its logic.
const FIRST_WAIT: Duration = Duration::from_secs(60);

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

/// When to report the goals reached: [`QUIET`] after the last change, or [`MAX_WAIT`] after the
/// first pending one, but [`MIN_GAP`] after the last note at the earliest.
#[derive(Default)]
struct Window {
    /// None while nothing is pending.
    pending: Option<Times>,
    noted_at: Option<Instant>,
}

struct Times {
    first: Instant,
    last: Instant,
}

impl Window {
    /// Whether to report now, which closes the window. `changed`: since the last call.
    fn due(&mut self, now: Instant, pending: bool, changed: bool) -> bool {
        if !pending {
            self.pending = None;
            return false;
        }
        let t = self.pending.get_or_insert(Times {
            first: now,
            last: now,
        });
        if changed {
            t.last = now;
        }
        let due =
            !in_gap(self.noted_at, now) && (now >= t.last + QUIET || now >= t.first + MAX_WAIT);
        if due {
            (self.pending, self.noted_at) = (None, Some(now));
        }
        due
    }
}

/// Whether the last note, shown at `noted_at`, is less than [`MIN_GAP`] old.
fn in_gap(noted_at: Option<Instant>, now: Instant) -> bool {
    noted_at.is_some_and(|t| now < t + MIN_GAP)
}

/// One of your slots. Its baselines hold what was last reported, or adopted silently.
struct Slot {
    /// Its hints. None until its first list is read.
    hints: Option<Arc<Vec<HintRow>>>,
    /// Its logic. None until it is first caught up and quiet, and after a click made while a
    /// replay was settling, or an unmute without a state to compare: the next quiet state is then
    /// adopted.
    logic: Option<Base>,
    /// Whether `hints` or `logic` is an earlier run's and was not compared yet, with no note about
    /// that time shown either.
    hints_saved: bool,
    logic_saved: bool,
    /// When it was first seen connected.
    connected_at: Option<Instant>,
    /// The last caught-up logic seen: what is pending, while the slot is behind or once a click
    /// has mixed with it.
    last: Option<CaughtUp>,
    /// The types whose baseline can be compared. One that was off waits for a state of the
    /// baseline's connection, or for the next baseline, to be adopted from.
    comparable: NotifyTypes,
    /// The last view, to tell when anything about the slot changed.
    seen: SlotView,
    hints_at: Instant,
    /// When anything but its hints changed.
    changed_at: Instant,
    /// Since when a hint line is pending.
    hint_since: Option<Instant>,
    /// Since when a logic line is pending, moments when the slot is behind included.
    logic_since: Option<Instant>,
    /// When its last note was shown.
    noted_at: Option<Instant>,
}

/// A logic last reported or adopted.
#[derive(PartialEq)]
struct Base {
    /// The connection it comes from. None when that was in an earlier run, whose epochs count from
    /// the start too.
    epoch: Option<u64>,
    /// See [`CaughtUp::manual`]: 0, as at the start of a run, for an earlier run's.
    manual: u64,
    state: LogicBaseline,
}

impl From<&CaughtUp> for Base {
    fn from(l: &CaughtUp) -> Base {
        Base {
            epoch: Some(l.epoch),
            manual: l.manual,
            state: LogicBaseline {
                pack: l.pack.clone(),
                overrides: l.overrides.clone(),
                in_logic: Some(l.in_logic.clone()),
                items: l.items.len(),
                checked: l.checked,
                stuck: l.stuck,
                goal: l.goal,
            },
        }
    }
}

/// Whether something has been pending for [`MAX_WAIT`]. `since` follows `pending`.
fn overdue(since: &mut Option<Instant>, now: Instant, pending: bool) -> bool {
    if !pending {
        *since = None;
        return false;
    }
    now >= *since.get_or_insert(now) + MAX_WAIT
}

impl Slot {
    /// Whether its hints or its logic wait for time to pass. What is pending while the slot is
    /// behind waits for a new view instead. An earlier run's hints are compared after
    /// [`FIRST_WAIT`] at most, once there is a list.
    fn is_pending(&self) -> bool {
        self.hint_since.is_some()
            || (self.hints_saved && self.seen.hints.is_some())
            || matches!(&self.seen.logic, LogicView::CaughtUp(l) if self.logic != Some(l.into()))
    }

    /// Whether there are hints to compare with, and a logic, with whether it is this run's.
    fn known(&self) -> (bool, Option<bool>) {
        let logic = self.logic.as_ref().map(|base| base.epoch.is_some());
        (self.hints.is_some(), logic)
    }

    /// A slot first seen in `v`, with its baseline from an earlier run.
    fn new(now: Instant, v: &SlotView, saved: SlotBaseline) -> Slot {
        // Only what `hint_key` reads is saved.
        let row = |h: HintId| HintRow {
            receiving: h.receiving,
            finding: h.finding,
            item: h.item,
            location: h.location,
            entrance: String::new(),
            found: false,
            status: 0,
            item_flags: 0,
        };
        Slot {
            hints_saved: saved.hints.is_some(),
            logic_saved: saved.logic.is_some(),
            hints: (saved.hints).map(|hints| Arc::new(hints.into_iter().map(row).collect())),
            logic: saved.logic.map(|state| Base {
                epoch: None,
                manual: 0,
                state,
            }),
            last: None,
            comparable: NotifyTypes::default(),
            seen: v.clone(),
            hints_at: now,
            changed_at: now,
            connected_at: None,
            hint_since: None,
            logic_since: None,
            noted_at: None,
        }
    }

    fn baseline(&self) -> SlotBaseline {
        let id = |h| {
            let (receiving, item, finding, location) = hint_key(h);
            HintId {
                receiving: receiving.to_owned(),
                item: item.to_owned(),
                finding: finding.to_owned(),
                location: location.to_owned(),
            }
        };
        SlotBaseline {
            hints: (self.hints.as_ref()).map(|hints| hints.iter().map(id).collect()),
            logic: self.logic.as_ref().map(|base| base.state.clone()),
        }
    }
}

/// What a room's notifications last reported, or adopted silently, for the next run to compare with.
/// The file `last_seen` saves holds it as it is, so its fields keep their names. It has nothing that
/// only makes sense within a run (epochs, click counts), and nothing secret.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomBaseline {
    /// Each player's last known `ClientStatus`. A goal not reported yet leaves the one before it.
    goals: BTreeMap<String, i64>,
    /// Your slots, by name.
    slots: BTreeMap<String, SlotBaseline>,
}

/// A part that is missing can't be compared: the next state is adopted silently.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SlotBaseline {
    #[serde(skip_serializing_if = "Option::is_none")]
    hints: Option<BTreeSet<HintId>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    logic: Option<LogicBaseline>,
}

/// See [`hint_key`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct HintId {
    receiving: String,
    item: String,
    finding: String,
    location: String,
}

/// See [`CaughtUp`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct LogicBaseline {
    pack: PackId,
    overrides: Arc<Overrides>,
    /// None when it can't be compared, like `goal`. `stuck` is false then.
    #[serde(skip_serializing_if = "Option::is_none")]
    in_logic: Option<BTreeSet<i64>>,
    /// How many were received.
    items: usize,
    checked: usize,
    stuck: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    goal: Option<Goal>,
}

/// Compares a room's slots with the last state it reported. One per runner: it starts from what an
/// earlier one left, and the first value of anything not known there is adopted without a note.
#[derive(Default)]
pub struct Notifier {
    /// Each slot's last known `ClientStatus`, without the goals in `reached`. An unknown status
    /// never replaces a known one.
    goals: HashMap<String, i64>,
    /// Players whose goal is not reported yet, in the order they reached it. No muted slot.
    reached: Vec<String>,
    goal_window: Window,
    /// Whether [`NotifyTypes::goal_reached`] was on at the last update.
    goals_on: bool,
    /// Your slots, by name.
    slots: HashMap<String, Slot>,
    /// The players whose status in `goals` is an earlier run's. Empty once a note told what they
    /// reached since.
    goals_saved: HashSet<String>,
    /// An earlier run's slots, until the first update.
    slots_saved: BTreeMap<String, SlotBaseline>,
    /// See [`Self::take_urgent`].
    urgent: bool,
}

impl Notifier {
    /// `saved`: the [`Self::baseline`] of the room's last run, if any. What changed since then is
    /// reported too: the first note about it, for each slot and for the goals, says so in its title.
    pub fn new(saved: Option<RoomBaseline>) -> Notifier {
        let RoomBaseline { goals, slots } = saved.unwrap_or_default();
        Notifier {
            goals_saved: goals.keys().cloned().collect(),
            goals: goals.into_iter().collect(),
            // The first update may already have a goal to report.
            goals_on: true,
            slots_saved: slots,
            ..Notifier::default()
        }
    }

    /// What was last reported or adopted. What is pending is not in it, so that the next run
    /// reports it.
    pub fn baseline(&self) -> RoomBaseline {
        let mut slots = self.slots_saved.clone();
        slots.extend(self.slots.iter().map(|(n, s)| (n.clone(), s.baseline())));
        RoomBaseline {
            goals: self.goals.iter().map(|(n, s)| (n.clone(), *s)).collect(),
            slots,
        }
    }

    /// Whether, since the last call, something was reported (even if muted), a click, pin or reset
    /// was adopted, a slot was unmuted, or a slot's first state was adopted (or dropped):
    /// [`Self::baseline`] is then worth saving at once.
    pub fn take_urgent(&mut self) -> bool {
        std::mem::take(&mut self.urgent)
    }

    /// Takes `views` in and returns the notes due at `now`: one per slot of yours, and one shared
    /// by the players who reached their goal, yours or not. A type that is off in `types` has no
    /// line, nor has what changed before it was turned on. While [`Self::is_pending`], call it
    /// again even if nothing changes.
    pub fn update(
        &mut self,
        now: Instant,
        locale: Locale,
        types: NotifyTypes,
        views: &[SlotView],
    ) -> Vec<Note> {
        let mut notes = Vec::new();
        for v in views.iter().filter(|v| v.mine) {
            notes.extend(self.slot_note(now, locale, types, v));
        }
        // The slots that are no longer yours.
        self.slots_saved.clear();
        notes.extend(self.goal_note(now, locale, types.goal_reached, views));
        notes
    }

    /// Whether something waits for its quiet window to end.
    pub fn is_pending(&self) -> bool {
        self.goal_window.pending.is_some() || self.slots.values().any(Slot::is_pending)
    }

    /// A slot is reported, or adopted silently, once it is caught up and quiet. A line waits
    /// [`MAX_WAIT`] at most, except that:
    /// - the logic of a new connection is only looked at once quiet, since its replay goes through
    ///   partial states;
    /// - no logic is compared while the slot is behind. Its hints wait for it, so that both share
    ///   the note.
    ///
    /// With an earlier run's baseline, the first report also waits for both the hints and the logic
    /// to be known and quiet, up to [`FIRST_WAIT`] after connecting. What comes later has its own
    /// note.
    ///
    /// Lines due within [`MIN_GAP`] of the slot's last note wait for it to end. A state without a
    /// line is still adopted then. Only a click doesn't wait: what was pending before it could not
    /// be told from what it opens later, and no server can click.
    ///
    /// A muted slot follows the same rules without its note, so without a gap either. Unmuting it
    /// adopts at once what is pending, or the next quiet logic while there is none to compare.
    ///
    /// A type that is off adopts its own part of each state at once instead, so the other lines
    /// stay pending. They don't wait for the hints, or for the logic, once no type looks at them.
    fn slot_note(
        &mut self,
        now: Instant,
        locale: Locale,
        types: NotifyTypes,
        v: &SlotView,
    ) -> Option<Note> {
        let slot = self.slots.entry(v.name.clone()).or_insert_with(|| {
            let saved = self.slots_saved.remove(&v.name).unwrap_or_default();
            Slot::new(now, v, saved)
        });
        let known_before = slot.known();
        let on = &mut slot.comparable;
        // The part of a type that just went off, or is on again without a state adopted since, is
        // from before: it must not be compared, not even by the next run.
        if let Some(Base { state, .. }) = &mut slot.logic {
            if on.unlocked != types.unlocked {
                state.in_logic = None;
            }
            if on.unstuck != types.unstuck {
                state.stuck = false;
            }
            if on.goal_achievable != types.goal_achievable {
                state.goal = None;
            }
        }
        if on.hint != types.hint {
            slot.hints = None;
        }
        on.unlocked &= types.unlocked;
        on.unstuck &= types.unstuck;
        on.goal_achievable &= types.goal_achievable;
        on.hint &= types.hint;
        let on = *on;
        let mut seen = std::mem::replace(&mut slot.seen, v.clone());
        let unmuted = seen.muted && !v.muted;
        if seen.hints != v.hints {
            seen.hints = v.hints.clone();
            slot.hints_at = now;
        }
        if seen != *v {
            slot.changed_at = now;
        }
        let logic_on = types.unlocked || types.unstuck || types.goal_achievable;
        let logic_quiet = now >= slot.changed_at + QUIET;
        let quiet = (logic_quiet || !logic_on) && (now >= slot.hints_at + QUIET || !types.hint);
        let current = match &v.logic {
            LogicView::CaughtUp(l) => Some(l),
            LogicView::Unavailable | LogicView::Behind => None,
        };
        // A new pick is adopted at once, so that it is news if it comes into logic right after. Not
        // during a replay, whose partial states say nothing about it.
        if let (Some(base), Some(l)) = (&mut slot.logic, current)
            && base.epoch == Some(l.epoch)
            && base.state.goal.map(|g| g.location) != l.goal.map(|g| g.location)
        {
            base.state.goal = l.goal;
        }
        let base = slot.logic.as_ref();
        // A view after a click mixes the click with what was pending: use the last one before it.
        let clicked = current.is_some_and(|l| base.is_some_and(|b| b.manual != l.manual));
        let same_connection =
            current.is_some_and(|l| base.is_some_and(|b| b.epoch == Some(l.epoch)));
        let pending = current.filter(|_| !clicked).or(slot.last.as_ref());
        let logic_lines = match (base, pending) {
            (Some(base), Some(pending)) => logic_lines(locale, on, v, &base.state, pending),
            _ => Vec::new(),
        };
        let hint_line =
            hint_line(locale, slot.hints.as_deref(), v.hints.as_deref()).filter(|_| on.hint);

        let hint_overdue = overdue(&mut slot.hint_since, now, hint_line.is_some());
        let logic_overdue = overdue(&mut slot.logic_since, now, !logic_lines.is_empty());
        let behind = logic_on && v.logic == LogicView::Behind;
        // The names are read as the slot connects.
        if v.names != GameNames::default() || v.hints.is_some() {
            slot.connected_at.get_or_insert(now);
        }
        let late = slot.connected_at.is_some_and(|t| now >= t + FIRST_WAIT);
        let known = !behind && (v.hints.is_some() || !types.hint);
        let waiting = (slot.hints_saved || slot.logic_saved) && !late && !(known && quiet);
        let at_once = unmuted || (clicked && !logic_lines.is_empty());
        let held = !at_once && !v.muted && in_gap(slot.noted_at, now);
        let due = at_once
            || (!waiting
                && !held
                && ((quiet && !behind)
                    || hint_overdue
                    || (logic_overdue && same_connection)
                    || (late && slot.hints_saved && hint_line.is_some())));
        let mut settled = quiet && logic_quiet && !waiting;
        if settled && held && !logic_lines.is_empty() {
            settled = false;
            // The replay is over: what follows is compared as on the baseline's own connection.
            if let (Some(base), Some(l)) = (&mut slot.logic, current) {
                base.epoch = Some(l.epoch);
            }
        }
        let logic_due =
            unmuted || (current.is_some() && (settled || clicked || (due && same_connection)));

        let mut lines = Vec::new();
        // Whether a line is about what came before this run.
        let mut since = false;
        if logic_due {
            since |= slot.logic_saved && !logic_lines.is_empty();
            lines.extend(logic_lines);
            slot.logic = current
                .filter(|_| settled || same_connection)
                .map(Base::from);
            slot.logic_saved = false;
            slot.logic_since = None;
        }
        match (&mut slot.logic, current) {
            (Some(Base { epoch, state, .. }), Some(l)) if *epoch == Some(l.epoch) => {
                if !on.unlocked {
                    state.in_logic = Some(l.in_logic.clone());
                    state.items = l.items.len();
                }
                if !on.unstuck {
                    state.stuck = l.stuck;
                }
                if !on.goal_achievable {
                    state.goal = l.goal;
                }
                slot.comparable = types;
            }
            _ if v.logic == LogicView::Unavailable => slot.comparable.hint = types.hint,
            _ => {}
        }
        if unmuted || ((due || hint_line.is_none()) && v.hints.is_some()) {
            // While its type waits for a comparable state, the list may be the last connection's.
            slot.hints = (v.hints.clone()).filter(|_| slot.comparable.hint == types.hint);
        }
        if due {
            since |= slot.hints_saved && hint_line.is_some();
            lines.extend(hint_line);
            slot.hint_since = None;
        }
        slot.hints_saved &=
            v.hints.is_none() || (waiting && !due) || (held && slot.hint_since.is_some());
        if current.is_some() {
            slot.last = current.cloned();
        }
        if since {
            // The late part, if any, is not a second summary.
            (slot.hints_saved, slot.logic_saved) = (false, false);
        }
        self.urgent |= !lines.is_empty() || clicked || unmuted || slot.known() != known_before;
        if lines.is_empty() || v.muted || unmuted {
            return None;
        }
        slot.noted_at = Some(now);
        Some(Note {
            title: title(locale, &v.name, since),
            body: escape_body(&lines.join("\n")),
        })
    }

    /// `on`: whether its type is. Like a muted slot, one that was off reports nothing from before.
    fn goal_note(
        &mut self,
        now: Instant,
        locale: Locale,
        on: bool,
        views: &[SlotView],
    ) -> Option<Note> {
        let on = std::mem::replace(&mut self.goals_on, on) && on;
        for v in views.iter().filter(|v| v.muted || !on) {
            if let Some(i) = self.reached.iter().position(|n| *n == v.name) {
                self.goals.insert(self.reached.remove(i), CLIENT_GOAL);
            }
            // An earlier run's status is from before too. A goal stays reached.
            if self.goals_saved.remove(&v.name) && self.goals.get(&v.name) != Some(&CLIENT_GOAL) {
                self.goals.remove(&v.name);
            }
        }
        let before = self.reached.len();
        for v in views {
            let Some(status) = v.goal_status else {
                continue;
            };
            if self.reached.contains(&v.name) {
                continue;
            }
            let known = self.goals.get(&v.name);
            if status == CLIENT_GOAL && known.is_some_and(|k| *k != CLIENT_GOAL) && !v.muted && on {
                self.reached.push(v.name.clone());
            } else {
                // The server never undoes a goal: one that seems to must not make it news again.
                if known != Some(&CLIENT_GOAL) {
                    self.goals.insert(v.name.clone(), status);
                }
                self.goals_saved.remove(&v.name);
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
        let since = self.reached.iter().any(|n| self.goals_saved.contains(n));
        if since {
            self.goals_saved.clear();
        }
        for name in self.reached.drain(..) {
            self.goals.insert(name, CLIENT_GOAL);
        }
        self.urgent = true;
        Some(Note {
            title: title(locale, &text(locale, "notify_goal_reached", &[]), since),
            body: escape_body(&names.join(", ")),
        })
    }
}

/// `title` cleaned, marked when the note is about what came before this run.
fn title(locale: Locale, title: &str, since: bool) -> String {
    if since {
        text(locale, "notify_since_last_time", &[("title", title)])
    } else {
        clean(title)
    }
}

/// The lines of the types `on` about what `now` has that `before` had not: "No longer stuck", then
/// the goal, then the new checks. None when the server lost progress in between, or when the pack or
/// the overrides are not the same.
fn logic_lines(
    locale: Locale,
    on: NotifyTypes,
    view: &SlotView,
    before: &LogicBaseline,
    now: &CaughtUp,
) -> Vec<String> {
    let mut lines = Vec::new();
    let Some(items) = now.items.get(before.items..) else {
        return lines;
    };
    if now.checked < before.checked || now.pack != before.pack || now.overrides != before.overrides
    {
        return lines;
    }
    if on.unstuck && before.stuck && !now.in_logic.is_empty() {
        lines.push(text(locale, "notify_unstuck", &[]));
    }
    // Another goal than before is not news.
    if let (Some(was), Some(goal)) = (before.goal, now.goal)
        && on.goal_achievable
        && was.location == goal.location
        && !was.in_logic
        && goal.in_logic
        && view.goal_status != Some(CLIENT_GOAL)
    {
        let name = view.names.location_name(goal.location);
        lines.push(text(locale, "notify_goal_in_logic", &[("goal", &name)]));
    }
    let Some(in_logic) = before.in_logic.as_ref().filter(|_| on.unlocked) else {
        return lines;
    };
    let checks = match now.in_logic.difference(in_logic).count() {
        0 => return lines,
        1 => text(locale, "notify_checks_one", &[]),
        n => text(locale, "notify_checks_many", &[("count", &n.to_string())]),
    };
    lines.push(match items {
        [] => checks,
        [first, rest @ ..] => {
            let cause = if rest.iter().all(|id| id == first) {
                clean(&view.names.item_name(*first))
            } else {
                text(
                    locale,
                    "notify_items",
                    &[("count", &items.len().to_string())],
                )
            };
            format!("{cause} → {checks}")
        }
    });
    lines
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

/// The location of the goal that `slot_data` gives a slot of `game`, for the goals checked against
/// a pack and its game's data package. None for any other.
pub fn known_goal(game: &str, slot_data: &Value) -> Option<&'static str> {
    match game {
        // Emerald pack 2.1.1, scripts/autotracking/setting_mapping.lua:3-11 (`goal`) and
        // location_mapping.lua:177, 214 and 30. Goal 3, the Legendary Hunt, has no location.
        "Pokemon Emerald" => match slot_data["goal"].as_i64()? {
            0 => Some("Ever Grande City - Champion Wallace"),
            1 => Some("Meteor Falls 1F - Rival Steven"),
            2 => Some("Petalburg Gym - Leader Norman"),
            _ => None,
        },
        // Platinum pack 2.2.1, items/settings.json:526-537 (stage 0 of `opt_goal`, which
        // option_mapping.lua:25 sets from `goal`) and location_mapping.lua:946.
        "Pokemon Platinum" => {
            (slot_data["goal"] == 0).then_some("Pokemon League - Champion Cynthia")
        }
        // Celeste pack 2.1.3, scripts/autotracking/ap_mapping/slot_data_mapping.lua:4-17 and
        // scripts/logic/item_locations.lua:166-169. With `lock_goal_area` off, the pack leaves the
        // strawberries the goal needs out of its level (scripts/logic/logic.lua:94-97).
        "Celeste (Open World)" => (slot_data["goal_area"] == "7a"
            && slot_data["lock_goal_area"] == 1)
            .then_some("The Summit A - Level Clear"),
        _ => None,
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
    use crate::ap::datapackage::DataPackageCache;
    use crate::ap::protocol::GameData;
    use serde_json::json;

    fn names() -> GameNames {
        let ids = [("Potion", 13), ("Surf", 21), ("Cut", 22)];
        let game = GameData {
            item_name_to_id: ids.map(|(n, id)| (n.to_owned(), id)).into(),
            location_name_to_id: [("Hall & Fame".to_owned(), HALL)].into(),
            checksum: "c1".into(),
        };
        let mut cache = DataPackageCache::new("");
        cache.insert("Game", &game);
        cache.names("Game")
    }

    /// The slots `names` with their goal statuses; the first one is yours.
    fn views(rows: &[(&str, Option<i64>)]) -> Vec<SlotView> {
        rows.iter()
            .enumerate()
            .map(|(i, (name, goal_status))| SlotView {
                name: (*name).to_owned(),
                mine: i == 0,
                muted: false,
                goal_status: *goal_status,
                hints: None,
                names: GameNames::default(),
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
        types: NotifyTypes,
    }

    impl Run {
        fn new(locale: Locale) -> Run {
            Run {
                notifier: Notifier::default(),
                now: Instant::now(),
                locale,
                types: NotifyTypes::default(),
            }
        }

        /// The notes for `views`, seen `ms` after the last ones.
        fn after(&mut self, ms: u64, views: &[SlotView]) -> Vec<Note> {
            self.now += Duration::from_millis(ms);
            self.notifier
                .update(self.now, self.locale, self.types, views)
        }

        /// The notes for `views` once they stayed the same for 2 s. None come before that. The next
        /// ones are seen after the gap that a note starts.
        fn settle(&mut self, views: &[SlotView]) -> Vec<Note> {
            assert_eq!(self.after(0, views), [], "at once");
            assert_eq!(self.after(1999, views), [], "too early");
            let notes = self.after(1, views);
            assert!(!self.notifier.is_pending());
            if !notes.is_empty() {
                self.now += MIN_GAP;
            }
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
        run.now += MIN_GAP;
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
            muted: false,
            goal_status: Some(20),
            hints: Some(Arc::new(hints.to_vec())),
            names: names(),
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

    const HALL: i64 = 99;
    const POTION: i64 = 13;
    const SURF: i64 = 21;
    const CUT: i64 = 22;

    /// The first connection's logic: these locations in logic, these items received.
    fn logic(in_logic: impl IntoIterator<Item = i64>, items: &[i64]) -> CaughtUp {
        let in_logic: BTreeSet<_> = in_logic.into_iter().collect();
        CaughtUp {
            epoch: 1,
            stuck: in_logic.is_empty(),
            in_logic,
            items: Arc::new(items.to_vec()),
            checked: 10,
            manual: 0,
            goal: None,
            pack: PackId {
                uid: "pack".into(),
                variant: "standard".into(),
                version: "1.0".into(),
            },
            overrides: Arc::default(),
        }
    }

    /// `logic` with the Hall & Fame as the slot's goal.
    fn with_goal(in_logic: bool, logic: CaughtUp) -> CaughtUp {
        CaughtUp {
            goal: Some(Goal {
                location: HALL,
                in_logic,
            }),
            ..logic
        }
    }

    /// Your slot Alice with this logic and these hints.
    fn alice(logic: LogicView, hints: &[HintRow]) -> [SlotView; 1] {
        [SlotView {
            logic,
            ..hinted("Alice", hints)
        }]
    }

    /// Your slot Alice with this logic and no hints.
    fn at(logic: &CaughtUp) -> [SlotView; 1] {
        alice(LogicView::CaughtUp(logic.clone()), &[])
    }

    fn behind() -> [SlotView; 1] {
        alice(LogicView::Behind, &[])
    }

    /// A run whose baseline is `logic`, reported to nobody.
    fn run_from(logic: &CaughtUp) -> Run {
        let mut run = Run::new(Locale::En);
        assert_eq!(run.settle(&at(logic)), []);
        run
    }

    fn alices(body: &str) -> Note {
        note("Alice", body)
    }

    #[test]
    fn new_checks_name_the_item_or_count_the_items() {
        let (en, fr) = (Locale::En, Locale::Fr);
        for (locale, items, opened, body) in [
            (en, &[SURF][..], 12, "Surf → 12 new checks"),
            (en, &[SURF], 1, "Surf → 1 new check"),
            (en, &[SURF, SURF], 2, "Surf → 2 new checks"),
            (en, &[SURF, CUT, SURF], 12, "3 items → 12 new checks"),
            (en, &[], 12, "12 new checks"),
            (en, &[], 1, "1 new check"),
            (fr, &[SURF], 1, "Surf → 1 nouvelle vérification"),
            (fr, &[SURF, CUT], 2, "2 objets → 2 nouvelles vérifications"),
        ] {
            let mut run = Run::new(locale);
            assert_eq!(run.settle(&at(&logic([1], &[POTION]))), []);
            let received: Vec<_> = [&[POTION], items].concat();
            let after = at(&logic(1..=1 + opened, &received));
            assert_eq!(run.settle(&after), [alices(body)]);
            assert_eq!(run.settle(&after), [], "reported once");
        }
    }

    #[test]
    fn new_checks_are_counted_from_the_set() {
        let mut run = run_from(&logic([1, 2], &[]));
        // Location 1 checked: nothing opens.
        let mut l = logic([2], &[]);
        l.checked = 11;
        assert_eq!(run.settle(&at(&l)), []);
        // Location 2 checked while 3 others open.
        let mut l = logic([3, 4, 5], &[]);
        l.checked = 12;
        assert_eq!(run.settle(&at(&l)), [alices("3 new checks")]);
    }

    #[test]
    fn items_that_open_nothing_are_not_counted_later() {
        let mut run = run_from(&logic([1], &[]));
        assert_eq!(run.settle(&at(&logic([1], &[POTION, POTION]))), []);
        assert_eq!(
            run.settle(&at(&logic([1, 2], &[POTION, POTION, SURF]))),
            [alices("Surf → 1 new check")]
        );
    }

    #[test]
    fn a_location_that_leaves_logic_for_a_moment_is_not_new() {
        let mut run = run_from(&logic([1, 2], &[]));
        assert_eq!(run.after(0, &at(&logic([1], &[]))), []);
        assert_eq!(run.after(500, &at(&logic([1, 2], &[]))), []);
        assert_eq!(run.settle(&at(&logic([1, 2], &[]))), []);
    }

    #[test]
    fn a_release_gives_one_note_with_every_line() {
        for (locale, body) in [
            (
                Locale::En,
                "No longer stuck\n500 items → 500 new checks\n2 new hints",
            ),
            (
                Locale::Fr,
                "N'est plus bloqué\n500 objets → 500 nouvelles vérifications\n2 nouveaux indices",
            ),
        ] {
            let mut run = Run::new(locale);
            assert_eq!(run.settle(&at(&logic([], &[]))), []);
            let items: Vec<_> = (0..500).map(|i| [SURF, CUT][i % 2]).collect();
            // The engine lags behind the items.
            for n in (50..500).step_by(50) {
                assert_eq!(run.after(100, &behind()), []);
                let l = logic(0..n as i64, &items[..n]);
                assert_eq!(run.after(100, &at(&l)), []);
            }
            let l = LogicView::CaughtUp(logic(0..500, &items));
            let done = alice(l, &[hint("Lab"), hint("Cave")]);
            assert_eq!(run.settle(&done), [alices(body)]);
        }
    }

    /// The engine being behind at times doesn't restart the 10 s.
    #[test]
    fn a_stream_of_items_is_reported_10_s_after_its_first_new_check() {
        let mut run = run_from(&logic([], &[]));
        let mut shown = Vec::new();
        for second in 0..14 {
            let ms = if second == 0 { 0 } else { 500 };
            let l = logic(0..=second, &vec![SURF; second as usize + 1]);
            for n in run.after(ms, &at(&l)) {
                shown.push((second, n.body));
            }
            assert_eq!(run.after(500, &behind()), []);
        }
        assert_eq!(
            shown,
            [(10, "No longer stuck\nSurf → 11 new checks".to_owned())]
        );
    }

    #[test]
    fn a_slot_is_unstuck_only_by_checks_in_logic() {
        let mut run = run_from(&logic([], &[]));
        assert_eq!(run.settle(&at(&logic([], &[POTION]))), [], "still stuck");
        // Its goal is reached: not stuck, and nothing to do either.
        let mut done = logic([], &[POTION]);
        done.stuck = false;
        assert_eq!(run.settle(&at(&done)), []);
        // It wasn't stuck, so it can't stop being so.
        assert_eq!(
            run.settle(&at(&logic([1], &[POTION, SURF]))),
            [alices("Surf → 1 new check")]
        );
    }

    #[test]
    fn the_first_logic_is_adopted_once_caught_up_and_quiet() {
        let mut run = Run::new(Locale::En);
        assert_eq!(run.after(0, &behind()), []);
        assert_eq!(run.after(30_000, &behind()), []);
        // The levels still move after the first caught-up view.
        assert_eq!(run.after(0, &at(&logic([], &[]))), []);
        assert_eq!(run.after(1000, &at(&logic([1], &[POTION]))), []);
        let l = logic([1, 2, 3], &[POTION, SURF]);
        assert_eq!(run.settle(&at(&l)), []);
        assert_eq!(run.settle(&at(&l)), []);
        assert_eq!(
            run.settle(&at(&logic([1, 2, 3, 4], &[POTION, SURF, CUT]))),
            [alices("Cut → 1 new check")]
        );
    }

    #[test]
    fn an_uneventful_reconnect_gives_no_note() {
        let before = logic([1, 2], &[POTION, SURF]);
        let mut run = run_from(&before);
        assert_eq!(run.after(0, &behind()), []);
        assert_eq!(run.after(60_000, &behind()), []);
        assert!(!run.notifier.is_pending());
        // The replay, seen halfway.
        let replay = |in_logic: &[i64], items: &[i64]| CaughtUp {
            epoch: 2,
            ..logic(in_logic.iter().copied(), items)
        };
        assert_eq!(run.after(0, &at(&replay(&[], &[]))), []);
        assert_eq!(run.after(250, &at(&replay(&[1], &[POTION]))), []);
        assert_eq!(run.settle(&at(&replay(&[1, 2], &[POTION, SURF]))), []);
    }

    #[test]
    fn changes_made_during_a_reconnect_give_one_note() {
        let mut run = run_from(&logic([], &[POTION]));
        assert_eq!(run.after(0, &behind()), []);
        // The hints are read again before the pack catches up.
        let cave = [hint("Cave")];
        assert_eq!(run.after(60_000, &alice(LogicView::Behind, &cave)), []);
        assert_eq!(run.after(4000, &alice(LogicView::Behind, &cave)), []);
        let l = CaughtUp {
            epoch: 2,
            ..logic([1, 2], &[POTION, SURF])
        };
        let body = "No longer stuck\nSurf → 2 new checks\n\
                    New hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(
            run.settle(&alice(LogicView::CaughtUp(l), &cave)),
            [alices(body)]
        );
    }

    #[test]
    fn what_was_pending_when_the_connection_dropped_is_reported_after_it() {
        let mut run = run_from(&logic([1], &[]));
        let mut l = logic([1, 2], &[SURF]);
        assert_eq!(run.after(0, &at(&l)), []);
        assert_eq!(run.after(1000, &behind()), []);
        assert_eq!(run.after(60_000, &behind()), []);
        // The 10 s are long over, but the replay must still be quiet. A new hint waits for it.
        l.epoch = 2;
        let body = "Surf → 1 new check\nNew hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(
            run.settle(&alice(LogicView::CaughtUp(l), &[hint("Cave")])),
            [alices(body)]
        );
    }

    #[test]
    fn a_hint_due_during_a_replay_is_reported_without_the_logic() {
        let mut run = run_from(&logic([1, 2], &[POTION, SURF]));
        let cave = [hint("Cave")];
        assert_eq!(run.after(0, &alice(LogicView::Behind, &cave)), []);
        let replay = |l: CaughtUp| alice(LogicView::CaughtUp(CaughtUp { epoch: 2, ..l }), &cave);
        let halfway = replay(logic([1], &[POTION]));
        assert_eq!(run.after(9900, &halfway), []);
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(run.after(100, &halfway), [alices(body)]);
        run.now += MIN_GAP;
        // The logic is still compared with the state before the reconnect.
        let done = replay(logic([1, 2, 3], &[POTION, SURF, CUT]));
        assert_eq!(run.settle(&done), [alices("Cut → 1 new check")]);
    }

    #[test]
    fn a_hint_waits_10_s_at_most_for_the_logic() {
        let mut run = run_from(&logic([1], &[]));
        let cave = alice(LogicView::Behind, &[hint("Cave")]);
        assert_eq!(run.after(0, &cave), []);
        assert_eq!(run.after(9999, &cave), []);
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(run.after(1, &cave), [alices(body)]);
        assert!(!run.notifier.is_pending());
    }

    #[test]
    fn a_click_gives_no_note() {
        let mut run = run_from(&logic([], &[POTION]));
        let mut l = logic([1, 2, 3], &[POTION]);
        l.manual = 1;
        assert_eq!(run.settle(&at(&l)), [], "a click");
        l.in_logic.insert(4);
        l.manual = 2;
        assert_eq!(run.after(0, &at(&l)), []);
        // Adopted at once: an item right after it is still reported.
        l.in_logic.insert(5);
        l.items = Arc::new(vec![POTION, SURF]);
        assert_eq!(run.settle(&at(&l)), [alices("Surf → 1 new check")]);
        l.in_logic.clear();
        l.manual = 3;
        assert_eq!(run.settle(&at(&l)), [], "a reset");
    }

    #[test]
    fn a_click_reports_what_was_pending_before_it() {
        // At once, or through a moment when the engine is behind.
        for lag in [false, true] {
            let mut run = run_from(&logic([1], &[]));
            assert_eq!(run.after(0, &at(&logic([1, 2], &[SURF]))), []);
            if lag {
                assert_eq!(run.after(500, &behind()), []);
            }
            // The click opens 3 to 5, and closes what Surf opened.
            let mut l = logic([1, 3, 4, 5], &[SURF]);
            l.manual = 1;
            assert_eq!(run.after(500, &at(&l)), [alices("Surf → 1 new check")]);
            assert_eq!(run.settle(&at(&l)), []);
        }
    }

    #[test]
    fn a_click_leaves_a_pending_hint_to_its_own_window() {
        let mut run = run_from(&logic([1], &[]));
        let cave = [hint("Cave")];
        let mut l = logic([1], &[]);
        assert_eq!(
            run.after(0, &alice(LogicView::CaughtUp(l.clone()), &cave)),
            []
        );
        l.manual = 1;
        l.in_logic.insert(2);
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        let clicked = alice(LogicView::CaughtUp(l), &cave);
        assert_eq!(run.after(500, &clicked), []);
        assert_eq!(run.settle(&clicked), [alices(body)]);
    }

    #[test]
    fn a_click_during_a_reconnect_gives_no_note() {
        let mut run = run_from(&logic([1], &[POTION, SURF]));
        assert_eq!(run.after(0, &behind()), []);
        // The replay is seen halfway, with the click already in.
        let replay = |in_logic: &[i64], items: &[i64]| CaughtUp {
            epoch: 2,
            manual: 1,
            ..logic(in_logic.iter().copied(), items)
        };
        assert_eq!(run.after(5000, &at(&replay(&[], &[]))), []);
        let done = replay(&[1, 2, 3], &[POTION, SURF]);
        assert_eq!(run.settle(&at(&done)), []);
        assert_eq!(run.settle(&at(&done)), []);
    }

    #[test]
    fn a_server_that_lost_progress_gives_no_note() {
        let before = logic([5], &[POTION, SURF]);
        let mut fewer_items = logic([1, 2], &[POTION]);
        fewer_items.epoch = 2;
        let mut fewer_checks = logic([1, 2, 5], &[POTION, SURF]);
        (fewer_checks.epoch, fewer_checks.checked) = (2, 3);
        for mut lost in [fewer_items, fewer_checks] {
            let mut run = run_from(&before);
            assert_eq!(run.after(0, &behind()), []);
            assert_eq!(run.settle(&at(&lost)), []);
            // The next change is compared with the new state.
            lost.in_logic.insert(9);
            assert_eq!(run.settle(&at(&lost)), [alices("1 new check")]);
        }
    }

    #[test]
    fn a_goal_that_comes_into_logic_gives_one_line_after_no_longer_stuck() {
        let amp = if cfg!(target_os = "linux") {
            "&amp;"
        } else {
            "&"
        };
        for (locale, body) in [
            (
                Locale::En,
                format!("No longer stuck\nGoal in logic: Hall {amp} Fame\nSurf → 2 new checks"),
            ),
            (
                Locale::Fr,
                format!(
                    "N'est plus bloqué\nObjectif en logique : Hall {amp} Fame\n\
                     Surf → 2 nouvelles vérifications"
                ),
            ),
        ] {
            let mut run = Run::new(locale);
            assert_eq!(run.settle(&at(&with_goal(false, logic([], &[])))), []);
            let after = at(&with_goal(true, logic([1, 2], &[SURF])));
            assert_eq!(run.settle(&after), [alices(&body)]);
            assert_eq!(run.settle(&after), [], "reported once");
        }
    }

    /// The goal is not one of the slot's locations here: nothing else changes with it.
    #[test]
    fn a_goal_outside_the_slots_locations_is_reported_alone() {
        let mut run = run_from(&with_goal(false, logic([1], &[])));
        let after = at(&with_goal(true, logic([1], &[SURF])));
        let [note] = &run.settle(&after)[..] else {
            panic!("not one note");
        };
        assert!(note.body.starts_with("Goal in logic: ") && !note.body.contains('\n'));
    }

    #[test]
    fn a_goal_in_logic_gives_no_line_when_it_is_not_news() {
        let off = with_goal(false, logic([1], &[]));
        let on = with_goal(true, logic([1], &[]));
        let mut run = run_from(&on);
        assert_eq!(run.settle(&at(&on)), [], "in logic at first connect");
        assert_eq!(run.settle(&at(&off)), [], "out of logic again");

        let mut clicked = on.clone();
        clicked.manual = 1;
        assert_eq!(run_from(&off).settle(&at(&clicked)), [], "a click");

        let other = CaughtUp {
            goal: Some(Goal {
                location: 98,
                in_logic: false,
            }),
            ..on.clone()
        };
        assert_eq!(run_from(&other).settle(&at(&on)), [], "another goal");
        assert_eq!(
            run_from(&logic([1], &[])).settle(&at(&on)),
            [],
            "a goal known only now"
        );
    }

    #[test]
    fn a_goal_already_reached_is_not_reported_in_logic() {
        let done = |l: &CaughtUp| {
            let mut v = at(l);
            v[0].goal_status = Some(CLIENT_GOAL);
            v
        };
        let mut run = Run::new(Locale::En);
        assert_eq!(run.settle(&done(&with_goal(false, logic([1], &[])))), []);
        assert_eq!(run.settle(&done(&with_goal(true, logic([1], &[])))), []);
    }

    /// `logic` with `location` picked as the slot's goal.
    fn picked(location: i64, in_logic: bool, logic: &CaughtUp) -> CaughtUp {
        CaughtUp {
            goal: Some(Goal { location, in_logic }),
            ..logic.clone()
        }
    }

    fn is_goal_line(notes: &[Note]) -> bool {
        matches!(notes, [n] if n.body.starts_with("Goal in logic: ") && !n.body.contains('\n'))
    }

    #[test]
    fn picking_a_goal_already_in_logic_gives_no_note() {
        let l = logic([1], &[]);
        for before in [l.clone(), picked(HALL, false, &l), picked(HALL, true, &l)] {
            let on = picked(98, true, &l);
            // Caught up.
            let mut run = run_from(&before);
            assert_eq!(run.settle(&at(&on)), []);
            assert_eq!(run.settle(&at(&before)), [], "the pick cleared");

            // While the engine is behind.
            let mut run = run_from(&before);
            assert_eq!(run.after(0, &behind()), []);
            assert_eq!(run.settle(&at(&on)), []);

            // While offline: the replay goes through a state without it.
            let mut run = run_from(&before);
            assert_eq!(run.after(0, &behind()), []);
            let replay = |l| CaughtUp { epoch: 2, ..l };
            let halfway = replay(picked(98, false, &logic([], &[])));
            assert_eq!(run.after(5000, &at(&halfway)), []);
            assert_eq!(run.settle(&at(&replay(on))), []);
        }
    }

    #[test]
    fn picking_a_goal_keeps_the_other_pending_lines() {
        for lag in [false, true] {
            let mut run = run_from(&with_goal(false, logic([], &[])));
            // Surf opens 1 and the known goal. The new pick is already in logic.
            let opened = logic([1], &[SURF]);
            let cave = [hint("Cave")];
            let v = |goal: CaughtUp| alice(LogicView::CaughtUp(goal), &cave);
            assert_eq!(run.after(0, &v(picked(HALL, true, &opened))), []);
            if lag {
                assert_eq!(run.after(500, &alice(LogicView::Behind, &cave)), []);
            }
            let body = "No longer stuck\nSurf → 1 new check\n\
                        New hint: Alice's Potion is at Cave in Bob's world";
            assert_eq!(
                run.settle(&v(picked(98, true, &opened))),
                [alices(body)],
                "lag: {lag}"
            );
        }
    }

    #[test]
    fn a_picked_goal_that_comes_into_logic_later_is_reported() {
        let l = logic([1], &[]);
        for before in [l.clone(), picked(HALL, true, &l)] {
            for wait in [250, 60_000] {
                let mut run = run_from(&before);
                assert_eq!(run.after(0, &at(&picked(98, false, &l))), []);
                assert_eq!(run.after(wait, &at(&picked(98, false, &l))), []);
                let notes = run.settle(&at(&picked(98, true, &l)));
                assert!(is_goal_line(&notes), "{wait} ms after the pick: {notes:?}");
            }
        }
    }

    /// `views`, the slot `name` silenced.
    fn mute<const N: usize>(name: &str, mut views: [SlotView; N]) -> [SlotView; N] {
        views.iter_mut().find(|v| v.name == name).unwrap().muted = true;
        views
    }

    #[test]
    fn a_muted_slot_gives_no_note_and_unmuting_it_shows_nothing_of_it() {
        let both = |l: CaughtUp, hints: &[HintRow]| {
            let [alice] = alice(LogicView::CaughtUp(l), hints);
            let bob = SlotView {
                name: "Bob".into(),
                ..alice.clone()
            };
            [alice, bob]
        };
        let mut run = Run::new(Locale::En);
        let before = with_goal(false, logic([], &[]));
        assert_eq!(run.settle(&mute("Alice", both(before, &[]))), []);
        let cave = [hint("Cave")];
        let after = both(with_goal(true, logic([1, 2], &[SURF])), &cave);
        let [note] = &run.settle(&mute("Alice", after.clone()))[..] else {
            panic!("not one note");
        };
        assert_eq!((note.title.as_str(), note.body.lines().count()), ("Bob", 4));
        assert_eq!(run.settle(&after), [], "unmuted");

        let mut next = after;
        next[0].logic = LogicView::CaughtUp(with_goal(true, logic([1, 2, 3], &[SURF, CUT])));
        assert_eq!(run.settle(&next), [alices("Cut → 1 new check")]);
    }

    #[test]
    fn muting_a_slot_drops_what_is_pending() {
        let mut run = run_from(&logic([1], &[]));
        let l = LogicView::CaughtUp(logic([1, 2], &[SURF]));
        let v = alice(l, &[hint("Cave")]);
        assert_eq!(run.after(0, &v), []);
        assert_eq!(run.settle(&mute("Alice", v.clone())), []);
        assert_eq!(run.settle(&v), []);
    }

    #[test]
    fn unmuting_before_the_quiet_window_ends_shows_nothing_from_before() {
        let mut run = run_from(&logic([1], &[]));
        let cave = [hint("Cave")];
        let v = |l| alice(LogicView::CaughtUp(l), &cave);
        let surf = v(logic([1, 2], &[SURF]));
        assert_eq!(run.after(0, &mute("Alice", surf.clone())), []);
        assert_eq!(run.after(500, &surf), []);
        // What comes right after is news.
        assert_eq!(
            run.settle(&v(logic([1, 2, 3], &[SURF, CUT]))),
            [alices("Cut → 1 new check")]
        );
    }

    #[test]
    fn unmuting_a_slot_that_is_behind_shows_nothing_from_before() {
        let after = |epoch| CaughtUp {
            epoch,
            ..logic([1, 2], &[SURF])
        };
        for epoch in [1, 2] {
            // The change is not evaluated yet, or was made while offline.
            let mut run = run_from(&logic([], &[]));
            assert_eq!(run.after(0, &mute("Alice", behind())), []);
            assert_eq!(run.after(500, &behind()), []);
            assert_eq!(run.settle(&at(&after(epoch))), [], "connection {epoch}");
            let mut l = after(epoch);
            l.in_logic.insert(3);
            assert_eq!(run.settle(&at(&l)), [alices("1 new check")]);
        }
        // Unmuted during the replay.
        let mut run = run_from(&logic([], &[]));
        assert_eq!(run.after(0, &mute("Alice", behind())), []);
        assert_eq!(run.after(500, &mute("Alice", at(&after(2)))), []);
        assert_eq!(run.settle(&at(&after(2))), []);
    }

    #[test]
    fn a_muted_slots_own_goal_is_left_out_of_the_shared_note() {
        let goals = |alice, bob| {
            let v: [SlotView; 2] = (views(&[("Alice", Some(alice)), ("Bob", Some(bob))]))
                .try_into()
                .unwrap();
            v
        };
        // Muted all along, or once its goal is pending.
        for muted_first in [true, false] {
            let mut run = Run::new(Locale::En);
            assert_eq!(run.settle(&mute("Alice", goals(20, 20))), []);
            if !muted_first {
                assert_eq!(run.after(0, &goals(20, 20)), []);
                assert_eq!(run.after(0, &goals(30, 20)), []);
            }
            let reached = mute("Alice", goals(30, 30));
            assert_eq!(run.settle(&reached), [goal_note("Bob")]);
            assert_eq!(run.settle(&goals(30, 30)), [], "unmuted");
        }
        // Alone, and unmuted before the note was due.
        let mut run = Run::new(Locale::En);
        assert_eq!(run.settle(&goals(20, 20)), []);
        assert_eq!(run.after(0, &mute("Alice", goals(30, 20))), []);
        assert_eq!(run.settle(&goals(30, 20)), []);
    }

    /// Every type but these is on.
    fn without(off: &[&str]) -> NotifyTypes {
        let mut types = serde_json::to_value(NotifyTypes::default()).unwrap();
        for name in off {
            assert_eq!(types[*name], true, "{name}");
            types[*name] = false.into();
        }
        serde_json::from_value(types).unwrap()
    }

    const TYPES: [&str; 4] = ["unstuck", "goal_achievable", "unlocked", "hint"];

    /// A stuck slot, then all that can be said about it at once: a line for each of [`TYPES`].
    fn every_line(epoch: u64) -> (CaughtUp, [SlotView; 1]) {
        let after = CaughtUp {
            epoch,
            ..with_goal(true, logic([1], &[SURF]))
        };
        let after = alice(LogicView::CaughtUp(after), &[hint("Cave")]);
        (with_goal(false, logic([], &[])), after)
    }

    /// Which of [`TYPES`] the lines of `notes` are about.
    fn types_of(notes: &[Note]) -> Vec<&'static str> {
        let lines = notes.iter().flat_map(|n| n.body.lines());
        let starts = ["No longer stuck", "Goal in logic", "Surf", "New hint"];
        lines
            .map(|line| TYPES[starts.iter().position(|s| line.starts_with(s)).unwrap()])
            .collect()
    }

    fn all_but(off: &str) -> Vec<&'static str> {
        TYPES.into_iter().filter(|t| *t != off).collect()
    }

    #[test]
    fn a_type_that_is_off_loses_only_its_line_and_is_not_replayed() {
        let (before, after) = every_line(1);
        for off in TYPES {
            let mut run = run_from(&before);
            run.types = without(&[off]);
            assert_eq!(types_of(&run.settle(&after)), all_but(off));
            run.types = without(&[]);
            assert_eq!(run.settle(&after), [], "{off} on again");
        }
    }

    #[test]
    fn a_note_without_a_line_left_is_not_shown() {
        let mut run = run_from(&logic([1], &[]));
        run.types = without(&["unlocked"]);
        let surf = at(&logic([1, 2], &[SURF]));
        assert_eq!(run.settle(&surf), []);
        run.types = without(&[]);
        assert_eq!(run.after(0, &surf), []);
        // The next change is counted from the last state, not from when the type went off.
        assert_eq!(
            run.settle(&at(&logic([1, 2, 3], &[SURF, CUT]))),
            [alices("Cut → 1 new check")]
        );
    }

    #[test]
    fn a_line_needs_both_its_type_and_its_slot() {
        let (before, after) = every_line(1);
        for t in TYPES {
            for (on, muted) in [(true, false), (true, true), (false, false), (false, true)] {
                let mut run = run_from(&before);
                if !on {
                    run.types = without(&[t]);
                }
                let v = if muted {
                    mute("Alice", after.clone())
                } else {
                    after.clone()
                };
                let shown = types_of(&run.settle(&v)).contains(&t);
                assert_eq!(shown, on && !muted, "{t}: on {on}, muted {muted}");
            }
        }
    }

    /// Alice is yours, Bob is not.
    #[test]
    fn goal_reached_needs_its_type_and_for_your_slot_the_slot_too() {
        let goals = |status, muted| {
            let mut v = views(&[("Alice", Some(status)), ("Bob", Some(status))]);
            v[0].muted = muted;
            v
        };
        for (on, muted, want) in [
            (true, false, Some("Alice, Bob")),
            (true, true, Some("Bob")),
            (false, false, None),
            (false, true, None),
        ] {
            let mut run = Run::new(Locale::En);
            if !on {
                run.types = without(&["goal_reached"]);
            }
            assert_eq!(run.settle(&goals(20, muted)), []);
            let want: Vec<_> = want.into_iter().map(goal_note).collect();
            assert_eq!(run.settle(&goals(30, muted)), want);
            run.types = without(&[]);
            assert_eq!(run.settle(&goals(30, muted)), [], "nothing replayed");
        }
    }

    #[test]
    fn turning_goal_reached_off_drops_the_goals_that_are_pending() {
        let goals = |bob, cleo| views(&[("Alice", None), ("Bob", Some(bob)), ("Cleo", Some(cleo))]);
        let mut run = Run::new(Locale::En);
        run.settle(&goals(20, 20));
        assert_eq!(run.after(0, &goals(30, 20)), []);
        run.types = without(&["goal_reached"]);
        assert_eq!(run.after(500, &goals(30, 20)), []);
        assert!(!run.notifier.is_pending());
        run.types = without(&[]);
        assert_eq!(run.after(500, &goals(30, 20)), []);
        assert_eq!(run.settle(&goals(30, 30)), [goal_note("Cleo")]);
    }

    #[test]
    fn a_type_turned_on_in_a_quiet_window_keeps_the_other_lines_only() {
        let (before, after) = every_line(1);
        for off in TYPES {
            let mut run = run_from(&before);
            run.types = without(&[off]);
            assert_eq!(run.after(0, &after), []);
            run.types = without(&[]);
            assert_eq!(run.after(500, &after), []);
            assert_eq!(types_of(&run.after(1500, &after)), all_but(off));
            assert_eq!(run.settle(&after), []);
        }
    }

    #[test]
    fn what_comes_right_after_a_type_is_turned_on_is_news() {
        let mut run = run_from(&logic([1], &[]));
        run.types = without(&["unlocked"]);
        let surf = at(&logic([1, 2], &[SURF]));
        assert_eq!(run.after(0, &surf), []);
        run.types = without(&[]);
        assert_eq!(run.after(500, &surf), []);
        assert_eq!(
            run.settle(&at(&logic([1, 2, 3], &[SURF, CUT]))),
            [alices("Cut → 1 new check")]
        );
    }

    #[test]
    fn a_type_turned_on_while_the_slot_is_behind_replays_nothing() {
        for off in TYPES {
            // On the same connection, or on the next one.
            for epoch in [1, 2] {
                let (before, after) = every_line(epoch);
                let mut run = run_from(&before);
                run.types = without(&[off]);
                assert_eq!(run.after(0, &behind()), []);
                run.types = without(&[]);
                assert_eq!(run.after(500, &behind()), []);
                let shown = types_of(&run.settle(&after));
                assert_eq!(shown, all_but(off), "connection {epoch}");
            }
        }
    }

    #[test]
    fn a_type_turned_on_during_a_replay_replays_nothing() {
        let (before, after) = every_line(2);
        let halfway = CaughtUp {
            epoch: 2,
            ..before.clone()
        };
        for off in TYPES {
            let mut run = run_from(&before);
            run.types = without(&[off]);
            assert_eq!(run.after(0, &behind()), []);
            assert_eq!(run.after(5000, &at(&halfway)), []);
            run.types = without(&[]);
            assert_eq!(run.after(250, &at(&halfway)), []);
            assert_eq!(types_of(&run.settle(&after)), all_but(off));
            assert_eq!(run.settle(&after), []);
        }
    }

    /// The replay is long enough to look quiet to the hints.
    #[test]
    fn a_replay_with_the_logic_types_off_is_not_adopted_halfway() {
        let mut run = run_from(&logic([1, 2, 3], &[POTION, SURF]));
        run.types = without(&["unlocked", "unstuck", "goal_achievable"]);
        assert_eq!(run.after(0, &behind()), []);
        let replay = |n: i64| {
            let l = logic(1..=n, &vec![POTION; n as usize]);
            at(&CaughtUp { epoch: 2, ..l })
        };
        for n in 0..5 {
            assert_eq!(run.after(1000, &replay(n)), []);
        }
        run.types = without(&[]);
        assert_eq!(run.after(250, &replay(5)), []);
        assert_eq!(run.settle(&replay(8)), []);
    }

    #[test]
    fn a_type_that_is_off_does_not_delay_the_others() {
        // Hints keep coming while new checks wait to be shown.
        let mut run = run_from(&logic([1], &[]));
        run.types = without(&["hint"]);
        let rows: Vec<_> = (0..3).map(|i| hint(&format!("Spot {i}"))).collect();
        let v = |n: usize| alice(LogicView::CaughtUp(logic([1, 2], &[SURF])), &rows[..n]);
        assert_eq!(run.after(0, &v(0)), []);
        assert_eq!(run.after(1000, &v(1)), []);
        assert_eq!(run.after(1000, &v(2)), [alices("Surf → 1 new check")]);

        // The logic keeps moving, or is behind, while a hint waits to be shown.
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        let cave = [hint("Cave")];
        let moved = |n: i64| alice(LogicView::CaughtUp(logic(1..n, &[])), &cave);
        let late = alice(LogicView::Behind, &cave);
        for [a, b, c] in [
            [moved(2), moved(3), moved(4)],
            [(); 3].map(|()| late.clone()),
        ] {
            let mut run = run_from(&logic([], &[]));
            run.types = without(&["unlocked", "unstuck", "goal_achievable"]);
            assert_eq!(run.after(0, &a), []);
            assert_eq!(run.after(1000, &b), []);
            assert_eq!(run.after(1000, &c), [alices(body)]);
        }
    }

    #[test]
    fn a_click_right_after_a_type_is_turned_on_keeps_the_other_lines_only() {
        let (before, after) = every_line(1);
        let mut run = run_from(&before);
        run.types = without(&["unlocked"]);
        assert_eq!(run.after(0, &after), []);
        run.types = without(&[]);
        let mut clicked = after.clone();
        if let LogicView::CaughtUp(l) = &mut clicked[0].logic {
            l.manual = 1;
            l.in_logic.insert(2);
        }
        assert_eq!(types_of(&run.after(500, &clicked)), all_but("unlocked"));
        assert_eq!(run.settle(&clicked), []);
    }

    #[test]
    fn an_uneventful_reconnect_does_not_report_the_goal_again() {
        let mut run = run_from(&with_goal(true, logic([1], &[SURF])));
        assert_eq!(run.after(0, &behind()), []);
        let replay = |l| CaughtUp { epoch: 2, ..l };
        let halfway = replay(with_goal(false, logic([], &[])));
        assert_eq!(run.after(5000, &at(&halfway)), []);
        let done = replay(with_goal(true, logic([1], &[SURF])));
        assert_eq!(run.settle(&at(&done)), []);
    }

    impl Run {
        /// The app closes, then starts again on the baseline as saved. Epochs and clicks are
        /// counted from the start again.
        fn restart(&self) -> Run {
            let saved = serde_json::to_string(&self.notifier.baseline()).unwrap();
            Run {
                notifier: Notifier::new(Some(serde_json::from_str(&saved).unwrap())),
                ..*self
            }
        }
    }

    /// `body` as the first note of a run about what came before it.
    fn since(title: &str, body: &str) -> Note {
        note(&format!("{title} · since last time"), body)
    }

    /// Your slot Alice before it connects.
    fn offline() -> [SlotView; 1] {
        let [v] = behind();
        [SlotView {
            goal_status: None,
            hints: None,
            names: GameNames::default(),
            ..v
        }]
    }

    #[test]
    fn a_new_run_sums_up_what_changed_in_one_note() {
        let (before, after) = every_line(1);
        let cave = [hint("Cave")];
        for (locale, title) in [
            (Locale::En, "Alice · since last time"),
            (Locale::Fr, "Alice · depuis la dernière fois"),
        ] {
            let mut run = run_from(&before).restart();
            run.locale = locale;
            assert_eq!(run.after(0, &offline()), []);
            assert_eq!(run.after(300_000, &offline()), [], "a server that is down");
            // The pack loads slowly.
            for ms in [1000, 10_000, 30_000] {
                assert_eq!(run.after(ms, &alice(LogicView::Behind, &cave)), []);
            }
            let [note] = &run.settle(&after)[..] else {
                panic!("not one note");
            };
            assert_eq!((note.title.as_str(), note.body.lines().count()), (title, 4));
            assert_eq!(run.settle(&after), [], "reported once");
        }
    }

    #[test]
    fn only_the_first_note_of_a_run_is_about_last_time() {
        let mut run = run_from(&logic([1], &[])).restart();
        assert_eq!(
            run.settle(&at(&logic([1, 2], &[SURF]))),
            [since("Alice", "Surf → 1 new check")]
        );
        assert_eq!(
            run.settle(&at(&logic([1, 2, 3], &[SURF, CUT]))),
            [alices("Cut → 1 new check")]
        );
        // Nothing changed: the first note is about this run.
        let mut run = run.restart();
        assert_eq!(run.settle(&at(&logic([1, 2, 3], &[SURF, CUT]))), []);
        let more = logic([1, 2, 3, 4], &[SURF, CUT, CUT]);
        assert_eq!(run.settle(&at(&more)), [alices("Cut → 1 new check")]);
    }

    #[test]
    fn a_new_run_says_nothing_of_a_slot_that_is_the_same_or_has_no_baseline() {
        let (before, after) = every_line(1);
        let same = alice(LogicView::CaughtUp(before.clone()), &[]);
        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &offline()), []);
        assert_eq!(run.settle(&same), [], "unchanged");

        let [mut bob] = after.clone();
        bob.name = "Bob".into();
        let mut run = run_from(&before).restart();
        assert_eq!(run.settle(&[same[0].clone(), bob]), [], "newly yours");

        for saved in [None, Some(RoomBaseline::default())] {
            let mut run = Run::new(Locale::En);
            run.notifier = Notifier::new(saved);
            assert_eq!(run.settle(&after), [], "first run");
        }
    }

    #[test]
    fn another_pack_or_other_overrides_silence_the_logic_only() {
        type Change = fn(&mut CaughtUp);
        let changes: [Change; 4] = [
            |l| l.pack.uid = "other".into(),
            |l| l.pack.variant = "other".into(),
            |l| l.pack.version = String::new(),
            |l| {
                l.overrides = Arc::new(Overrides {
                    sections: [("Cave/A".to_owned(), 1)].into(),
                    ..Default::default()
                });
            },
        ];
        let (before, after) = every_line(1);
        for change in changes {
            let mut now = after.clone();
            let LogicView::CaughtUp(l) = &mut now[0].logic else {
                unreachable!()
            };
            change(l);
            let mut run = run_from(&before).restart();
            let notes = run.settle(&now);
            assert_eq!(types_of(&notes), ["hint"]);
            // The next change is compared with the new state, in the next run too.
            let mut run = run.restart();
            let LogicView::CaughtUp(l) = &mut now[0].logic else {
                unreachable!()
            };
            l.in_logic.insert(9);
            assert_eq!(run.settle(&now), [since("Alice", "1 new check")]);
        }
    }

    #[test]
    fn packs_without_a_version_are_the_same_pack() {
        let unversioned = |mut l: CaughtUp| {
            l.pack.version.clear();
            l
        };
        let mut run = run_from(&unversioned(logic([1], &[]))).restart();
        assert_eq!(
            run.settle(&at(&unversioned(logic([1, 2], &[])))),
            [since("Alice", "1 new check")]
        );
    }

    #[test]
    fn another_goal_silences_the_goal_line_only() {
        let (before, _) = every_line(1);
        let now = picked(98, true, &logic([1], &[SURF]));
        let mut run = run_from(&before).restart();
        let notes = run.settle(&alice(LogicView::CaughtUp(now), &[hint("Cave")]));
        assert_eq!(types_of(&notes), all_but("goal_achievable"));
    }

    #[test]
    fn a_new_run_reports_the_goals_reached_meanwhile_in_one_note() {
        let goals = |[a, b, c]: [Option<i64>; 3]| views(&[("Alice", a), ("Bob", b), ("Cleo", c)]);
        let mut before = Run::new(Locale::En);
        before.settle(&goals([Some(20), Some(20), Some(30)]));
        let mut run = before.restart();
        assert_eq!(run.settle(&goals([None; 3])), [], "not known yet");
        let reached = goals([Some(20), Some(30), Some(30)]);
        assert_eq!(run.settle(&reached), [since("Goal reached", "Bob")]);
        assert_eq!(run.settle(&goals([Some(30); 3])), [goal_note("Alice")]);

        // One reached in front of you, before any was reported.
        let mut run = before.restart();
        assert_eq!(run.settle(&goals([Some(20), Some(20), Some(30)])), []);
        assert_eq!(run.settle(&reached), [goal_note("Bob")]);

        // A player the baseline doesn't know, and one who is gone.
        let mut run = before.restart();
        let renamed = views(&[("Alice", Some(20)), ("Bobby", Some(30))]);
        assert_eq!(run.settle(&renamed), []);
    }

    #[test]
    fn what_was_pending_when_the_app_closed_is_reported_by_the_next_run() {
        let (before, after) = every_line(1);
        let mut reached = after.clone();
        reached[0].goal_status = Some(CLIENT_GOAL);
        let mut run = run_from(&before);
        assert_eq!(run.after(0, &reached), []);
        assert_eq!(run.after(1000, &reached), []);
        let mut next = run.restart();
        let notes = next.settle(&reached);
        let titles: Vec<_> = notes.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Alice · since last time", "Goal reached · since last time"]
        );
        assert_eq!(types_of(&notes[..1]), all_but("goal_achievable"));
        assert_eq!(next.restart().settle(&reached), [], "reported once");
    }

    #[test]
    fn a_run_silenced_all_along_leaves_nothing_for_the_next_one() {
        let (before, after) = every_line(1);
        let mut run = run_from(&before);
        assert_eq!(run.settle(&mute("Alice", after.clone())), []);
        assert_eq!(run.restart().settle(&after), [], "muted");
        for off in TYPES {
            let mut run = run_from(&before);
            run.types = without(&[off]);
            assert_eq!(types_of(&run.settle(&after)), all_but(off));
            let mut run = run.restart();
            run.types = without(&[]);
            assert_eq!(run.settle(&after), [], "{off} off");
        }
        let goals = |status| views(&[("Alice", Some(20)), ("Bob", Some(status))]);
        let mut run = Run::new(Locale::En);
        run.types = without(&["goal_reached"]);
        run.settle(&goals(20));
        assert_eq!(run.settle(&goals(30)), []);
        let mut run = run.restart();
        run.types = without(&[]);
        assert_eq!(run.settle(&goals(30)), []);
    }

    /// A type goes off while the slot is behind, and may be on again before it has caught up.
    #[test]
    fn a_type_that_still_waits_for_a_state_waits_in_the_next_run_too() {
        let (before, after) = every_line(1);
        let caught_up = alice(LogicView::CaughtUp(before.clone()), &[]);
        for off in ["unstuck", "goal_achievable", "unlocked"] {
            for (adopted, on_again) in [(false, false), (false, true), (true, true)] {
                let mut run = run_from(&before);
                run.types = without(&[off]);
                if adopted {
                    assert_eq!(run.after(0, &caught_up), []);
                }
                assert_eq!(run.after(0, &behind()), []);
                if on_again {
                    run.types = without(&[]);
                    assert_eq!(run.after(0, &behind()), []);
                }
                let mut run = run.restart().restart();
                run.types = without(&[]);
                let shown = types_of(&run.settle(&after));
                assert_eq!(shown, all_but(off), "{adopted} {on_again}");
            }
        }
        // Its hints can come late too.
        let mut run = run_from(&before);
        run.types = without(&["hint"]);
        assert_eq!(run.after(0, &behind()), []);
        run.types = without(&[]);
        assert_eq!(run.after(0, &behind()), []);
        assert_eq!(types_of(&run.restart().settle(&after)), all_but("hint"));
    }

    #[test]
    fn a_type_turned_on_or_a_slot_unmuted_before_the_first_state_replays_nothing() {
        let (before, after) = every_line(1);
        for off in TYPES {
            let mut run = run_from(&before).restart();
            run.types = without(&[off]);
            assert_eq!(run.after(0, &offline()), []);
            run.types = without(&[]);
            assert_eq!(run.after(0, &offline()), []);
            assert_eq!(types_of(&run.settle(&after)), all_but(off));
        }
        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &mute("Alice", offline())), []);
        assert_eq!(run.after(0, &offline()), []);
        assert_eq!(run.settle(&after), [], "unmuted");

        // Unmuted while the pack loads: what comes next is about this run.
        let mut run = run_from(&before).restart();
        let read = |hints: &[HintRow]| alice(LogicView::Behind, hints);
        assert_eq!(run.after(0, &mute("Alice", read(&[]))), []);
        assert_eq!(run.after(0, &read(&[])), []);
        assert_eq!(run.after(0, &read(&[hint("Cave")])), []);
        assert_eq!(run.after(10_000, &read(&[hint("Cave")]))[0].title, "Alice");
    }

    #[test]
    fn goal_reached_turned_on_or_a_slot_unmuted_before_its_status_is_known_replays_nothing() {
        let goals = |status, muted| {
            let mut v = views(&[("Alice", status), ("Bob", status)]);
            v[0].muted = muted;
            v
        };
        let mut before = Run::new(Locale::En);
        before.settle(&goals(Some(20), false));

        let mut run = before.restart();
        run.types = without(&["goal_reached"]);
        assert_eq!(run.after(0, &goals(None, false)), []);
        run.types = without(&[]);
        assert_eq!(run.after(0, &goals(None, false)), []);
        assert_eq!(run.settle(&goals(Some(30), false)), []);

        let mut run = before.restart();
        assert_eq!(run.after(0, &goals(None, true)), []);
        assert_eq!(run.after(0, &goals(None, false)), []);
        assert_eq!(
            run.settle(&goals(Some(30), false)),
            [since("Goal reached", "Bob")]
        );
    }

    #[test]
    fn a_first_report_waits_60_s_for_the_logic_at_most() {
        let (before, after) = every_line(1);
        let cave = alice(LogicView::Behind, &[hint("Cave")]);
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &cave), []);
        assert_eq!(run.after(59_999, &cave), []);
        assert!(run.notifier.is_pending());
        assert_eq!(run.after(1, &cave), [since("Alice", body)]);
        assert!(!run.notifier.is_pending());
        // The late part is not lost, and is no second summary.
        run.now += MIN_GAP;
        let notes = run.settle(&after);
        assert_eq!(types_of(&notes), all_but("hint"));
        assert_eq!(notes[0].title, "Alice");

        // From when it connected, not from its first hint.
        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &behind()), []);
        assert_eq!(run.after(55_000, &cave), []);
        assert_eq!(run.after(5000, &cave), [since("Alice", body)]);

        // With nothing to say at 60 s, the summary is the late part.
        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &behind()), []);
        assert_eq!(run.after(180_000, &behind()), []);
        assert_eq!(run.after(0, &cave), []);
        assert_eq!(run.after(10_000, &cave), [alices(body)], "a live hint");
        run.now += MIN_GAP;
        let notes = run.settle(&after);
        assert_eq!(types_of(&notes), all_but("hint"));
        assert_eq!(notes[0].title, "Alice · since last time");
    }

    #[test]
    fn a_first_report_waits_for_the_hints() {
        let (before, after) = every_line(1);
        let mut unread = after.clone();
        unread[0].hints = None;
        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &unread), []);
        assert_eq!(run.after(20_000, &unread), []);
        assert_eq!(types_of(&run.settle(&after)), TYPES);

        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &unread), []);
        assert_eq!(types_of(&run.after(60_000, &unread)), all_but("hint"));
        run.now += MIN_GAP;
        let notes = run.settle(&after);
        assert_eq!(
            (types_of(&notes), &*notes[0].title),
            (vec!["hint"], "Alice")
        );
    }

    /// Without its pack, a slot sums up its hints, and keeps the logic for a run that has it.
    #[test]
    fn a_pack_that_fails_in_a_new_run_leaves_the_logic_to_a_later_one() {
        let (before, after) = every_line(1);
        let failed = alice(LogicView::Unavailable, &[hint("Cave")]);
        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &alice(LogicView::Behind, &[])), []);
        assert_eq!(types_of(&run.settle(&failed)), ["hint"]);
        assert_eq!(types_of(&run.restart().settle(&after)), all_but("hint"));
    }

    #[test]
    fn a_run_that_never_connects_keeps_the_baseline() {
        let (before, after) = every_line(1);
        let saved = run_from(&before).notifier.baseline();
        let mut run = Run::new(Locale::En);
        run.notifier = Notifier::new(Some(saved.clone()));
        assert_eq!(run.notifier.baseline(), saved);
        assert_eq!(run.settle(&offline()), []);
        assert_eq!(run.notifier.baseline(), saved);
        assert_eq!(types_of(&run.restart().settle(&after)), TYPES);
    }

    #[test]
    fn a_click_before_the_first_report_adopts_the_logic() {
        // As many clicks as in the run that was saved, or not.
        for (saved, manual) in [(0, 1), (1, 1), (2, 1)] {
            let before = CaughtUp {
                manual: saved,
                ..logic([1], &[])
            };
            let mut run = run_from(&before).restart();
            assert_eq!(run.after(0, &behind()), []);
            let clicked = CaughtUp {
                manual,
                ..logic([1, 2, 3], &[SURF])
            };
            assert_eq!(run.settle(&at(&clicked)), [], "{saved} then {manual}");
            let mut next = clicked;
            next.in_logic.insert(4);
            assert_eq!(run.settle(&at(&next)), [alices("1 new check")]);
        }
        // Halfway through the first replay, on a connection numbered like the saved one.
        let mut run = run_from(&logic([1], &[POTION, SURF])).restart();
        let replay = |in_logic: &[i64], items: &[i64]| CaughtUp {
            manual: 1,
            ..logic(in_logic.iter().copied(), items)
        };
        assert_eq!(run.after(0, &at(&replay(&[], &[]))), []);
        let done = replay(&[1, 2, 3], &[POTION, SURF]);
        assert_eq!(run.settle(&at(&done)), []);

        // What was seen before the click is reported at once.
        let mut run = run_from(&logic([1], &[])).restart();
        assert_eq!(run.after(0, &at(&logic([1, 2], &[SURF]))), []);
        let mut clicked = logic([1, 2, 3], &[SURF]);
        clicked.manual = 1;
        let body = "Surf → 1 new check";
        assert_eq!(run.after(500, &at(&clicked)), [since("Alice", body)]);
        assert_eq!(run.settle(&at(&clicked)), []);

        // Clicks of the last run are none of this one's.
        let before = CaughtUp {
            manual: 3,
            ..logic([1], &[])
        };
        assert_eq!(
            run_from(&before).restart().settle(&at(&logic([1, 2], &[]))),
            [since("Alice", "1 new check")]
        );
    }

    /// The first connection of each run has the same number.
    #[test]
    fn the_first_replay_of_a_run_is_not_compared_before_it_is_quiet() {
        let before = logic([1, 2], &[POTION, SURF]);
        let mut run = run_from(&before).restart();
        assert_eq!(run.after(0, &at(&logic([], &[]))), []);
        assert_eq!(run.after(1500, &at(&logic([1], &[POTION]))), []);
        assert_eq!(run.after(1500, &at(&logic([2], &[POTION, SURF]))), []);
        assert_eq!(run.settle(&at(&before)), []);
    }

    #[test]
    fn a_server_that_lost_progress_since_last_time_gives_no_note() {
        let before = logic([5], &[POTION, SURF]);
        let fewer_items = logic([1, 2], &[POTION]);
        let mut fewer_checks = logic([1, 2, 5], &[POTION, SURF]);
        fewer_checks.checked = 3;
        for lost in [fewer_items, fewer_checks] {
            let mut run = run_from(&before).restart();
            assert_eq!(run.settle(&at(&lost)), []);
            assert_eq!(run.restart().settle(&at(&lost)), []);
        }
    }

    #[test]
    fn a_slot_that_is_no_longer_yours_leaves_the_baseline() {
        let (before, after) = every_line(1);
        let mut run = run_from(&before).restart();
        let mut theirs = after.clone();
        theirs[0].mine = false;
        assert_eq!(run.settle(&theirs), []);
        assert_eq!(run.restart().settle(&after), [], "yours again");
    }

    #[test]
    fn a_report_or_a_click_makes_the_baseline_urgent_to_save() {
        let (before, after) = every_line(1);
        for muted in [false, true] {
            let mut run = run_from(&before);
            assert!(run.notifier.take_urgent(), "its first state");
            let mut v = after.clone();
            v[0].muted = muted;
            assert_eq!(run.after(0, &v), []);
            assert!(!run.notifier.take_urgent(), "not due yet");
            run.after(2000, &v);
            assert!(run.notifier.take_urgent(), "muted: {muted}");
            assert!(!run.notifier.take_urgent(), "once");
        }
        let mut run = run_from(&before);
        run.notifier.take_urgent();
        let clicked = CaughtUp {
            manual: 1,
            ..before.clone()
        };
        run.after(0, &at(&clicked));
        assert!(run.notifier.take_urgent(), "a click");
        run.settle(&at(&clicked));
        assert!(!run.notifier.take_urgent());

        let goals = |status| views(&[("Alice", Some(status))]);
        let mut run = Run::new(Locale::En);
        run.settle(&goals(20));
        assert!(!run.notifier.take_urgent());
        run.settle(&goals(30));
        assert!(run.notifier.take_urgent(), "a goal");
    }

    /// The app may close before a save that can wait: these would be lost for the next run, or would
    /// make it report what was silenced.
    #[test]
    fn a_first_state_or_an_unmute_makes_the_baseline_urgent_to_save() {
        let before = logic([1], &[]);
        let mut run = Run::new(Locale::En);
        run.settle(&offline());
        assert!(!run.notifier.take_urgent(), "nothing is known");
        run.settle(&alice(LogicView::Behind, &[]));
        assert!(run.notifier.take_urgent(), "the first hints");
        run.settle(&at(&before));
        assert!(run.notifier.take_urgent(), "the first logic");
        run.settle(&at(&logic([1], &[SURF])));
        assert!(!run.notifier.take_urgent(), "an item that opens nothing");

        // Another pack than the last run's is adopted silently.
        let mut run = run.restart();
        let mut other = before.clone();
        other.pack.variant = "other".into();
        assert_eq!(run.settle(&at(&other)), []);
        assert!(run.notifier.take_urgent(), "the first logic of a run");

        // The goal of a muted slot is adopted silently too.
        let goals = |muted, status| {
            let mut v = at(&other);
            v[0].muted = muted;
            v[0].goal_status = Some(status);
            v
        };
        run.settle(&goals(true, 20));
        run.settle(&goals(true, 30));
        run.notifier.take_urgent();
        run.after(0, &goals(false, 30));
        assert!(run.notifier.take_urgent(), "an unmute");
        assert_eq!(run.restart().settle(&goals(false, 30)), []);
    }

    impl Run {
        /// When notes come (in ms) and their bodies, over 10 minutes of a server that switches
        /// between these two states every 2.25 s, the time for each to be quiet.
        fn flap(&mut self, states: [&[SlotView]; 2]) -> Vec<(u64, String)> {
            let mut shown = Vec::new();
            for step in 0..=2400 {
                let ms = if step == 0 { 0 } else { 250 };
                for n in self.after(ms, states[step / 9 % 2]) {
                    shown.push((step as u64 * 250, n.body));
                }
            }
            shown
        }
    }

    #[test]
    fn a_goal_is_never_undone() {
        let goal = |status| views(&[("Alice", Some(status))]);
        let mut run = Run::new(Locale::En);
        run.settle(&goal(20));
        assert_eq!(run.flap([&goal(30), &goal(20)]).len(), 1);
        // Nor by the next run, whether it is silenced or not.
        for off in [&[][..], &["goal_reached"]] {
            let mut run = run.restart();
            run.types = without(off);
            assert_eq!(run.settle(&goal(20)), []);
            run.types = without(&[]);
            assert_eq!(run.settle(&goal(20)), []);
            assert_eq!(run.settle(&goal(30)), [], "off: {off:?}");
        }
    }

    #[test]
    fn a_server_that_flaps_gives_a_note_every_10_s_at_most() {
        let hints = |rows: &[HintRow]| [hinted("Alice", rows)];
        let opened = |ids: &[i64]| at(&logic(ids.iter().copied(), &[]));
        for [before, after] in [
            [hints(&[]), hints(&[hint("Cave")])],
            [opened(&[1]), opened(&[1, 2])],
        ] {
            let mut run = Run::new(Locale::En);
            assert_eq!(run.settle(&before), []);
            let shown = run.flap([&after, &before]);
            assert!((2..=61).contains(&shown.len()), "{} notes", shown.len());
            for pair in shown.windows(2) {
                assert!(pair[1].0 >= pair[0].0 + 10_000, "{pair:?}");
            }
        }
    }

    #[test]
    fn what_is_due_within_10_s_of_a_note_joins_the_next_one() {
        let mut run = run_from(&logic([1], &[]));
        let surf = at(&logic([1, 2], &[SURF]));
        assert_eq!(run.after(0, &surf), []);
        assert_eq!(run.after(2000, &surf), [alices("Surf → 1 new check")]);
        // 4 s after the first change, then 8 s.
        let mut l = logic([1, 2, 3], &[SURF, CUT]);
        assert_eq!(run.after(2000, &at(&l)), []);
        assert_eq!(run.after(3000, &at(&l)), []);
        l.in_logic.insert(4);
        let last = alice(LogicView::CaughtUp(l), &[hint("Cave")]);
        assert_eq!(run.after(1000, &last), []);
        assert_eq!(run.after(3999, &last), []);
        assert!(run.notifier.is_pending());
        let body = "Cut → 2 new checks\nNew hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(
            run.restart().settle(&last),
            [since("Alice", body)],
            "closed before the note"
        );
        assert_eq!(run.after(1, &last), [alices(body)]);
        assert!(!run.notifier.is_pending());
        assert_eq!(run.restart().settle(&last), []);
    }

    #[test]
    fn goals_reached_within_10_s_of_a_note_share_the_next_one() {
        let goals = |b, c, d| views(&[("Bob", Some(b)), ("Cleo", Some(c)), ("Dan", Some(d))]);
        let mut run = Run::new(Locale::En);
        run.settle(&goals(20, 20, 20));
        assert_eq!(run.after(0, &goals(30, 20, 20)), []);
        assert_eq!(run.after(2000, &goals(30, 20, 20)), [goal_note("Bob")]);
        assert_eq!(run.after(2000, &goals(30, 30, 20)), []);
        assert_eq!(run.after(4000, &goals(30, 30, 30)), []);
        assert_eq!(run.after(3999, &goals(30, 30, 30)), []);
        assert!(run.notifier.is_pending());
        assert_eq!(
            run.restart().settle(&goals(30, 30, 30)),
            [since("Goal reached", "Cleo, Dan")]
        );
        assert_eq!(run.after(1, &goals(30, 30, 30)), [goal_note("Cleo, Dan")]);
        assert!(!run.notifier.is_pending());
    }

    /// A run that just showed Alice's note about location 2, with 1 and 2 in logic.
    fn just_noted() -> Run {
        let mut run = run_from(&with_goal(false, logic([1], &[])));
        let v = at(&with_goal(false, logic([1, 2], &[])));
        assert_eq!(run.after(0, &v), []);
        assert_eq!(run.after(2000, &v), [alices("1 new check")]);
        run
    }

    #[test]
    fn a_change_undone_within_10_s_of_a_note_is_not_reported() {
        let mut run = just_noted();
        let before = with_goal(false, logic([1, 2], &[]));
        let more = CaughtUp {
            in_logic: [1, 2, 3].into(),
            ..before.clone()
        };
        let more = alice(LogicView::CaughtUp(more), &[hint("Cave")]);
        assert_eq!(run.after(1000, &more), []);
        assert_eq!(run.after(4000, &more), []);
        assert_eq!(run.after(1000, &at(&before)), []);
        assert_eq!(run.after(10_000, &at(&before)), []);
        assert!(!run.notifier.is_pending());
    }

    #[test]
    fn what_is_silenced_starts_no_gap() {
        let cut = at(&logic([1, 2, 3], &[SURF, CUT]));
        let surf = at(&logic([1, 2], &[SURF]));
        for muted in [true, false] {
            let mut run = run_from(&logic([1], &[]));
            let mut v = surf.clone();
            v[0].muted = muted;
            if !muted {
                run.types = without(&["unlocked"]);
            }
            assert_eq!(run.after(0, &v), []);
            assert_eq!(run.after(2000, &v), []);
            run.types = without(&[]);
            assert_eq!(run.after(0, &surf), []);
            assert_eq!(run.after(0, &cut), []);
            assert_eq!(run.after(2000, &cut), [alices("Cut → 1 new check")]);
        }
    }

    /// Only you can click, so a server can't use this to show more notes.
    #[test]
    fn a_click_within_10_s_of_a_note_reports_at_once_what_was_pending() {
        let mut run = just_noted();
        let mut l = with_goal(false, logic([1, 2, 3], &[SURF]));
        assert_eq!(run.after(1000, &at(&l)), []);
        assert_eq!(run.after(3000, &at(&l)), []);
        l.manual = 1;
        l.in_logic.insert(4);
        assert_eq!(run.after(250, &at(&l)), [alices("Surf → 1 new check")]);
        // What comes after the click is news, 10 s after that note.
        l.in_logic.insert(5);
        assert_eq!(run.after(250, &at(&l)), []);
        assert_eq!(run.after(9749, &at(&l)), []);
        assert_eq!(run.after(1, &at(&l)), [alices("1 new check")]);

        // With nothing pending, the click is adopted and shows nothing.
        let mut run = just_noted();
        let mut l = with_goal(false, logic([1, 2, 3], &[]));
        l.manual = 1;
        assert_eq!(run.after(250, &at(&l)), []);
        assert!(!run.notifier.is_pending());
        assert_eq!(run.after(20_000, &at(&l)), []);
    }

    #[test]
    fn a_goal_picked_within_10_s_of_a_note_is_reported_only_if_it_comes_into_logic_later() {
        let l = logic([1, 2], &[]);
        for at_once in [true, false] {
            let mut run = just_noted();
            assert_eq!(run.after(1000, &at(&picked(98, at_once, &l))), []);
            assert_eq!(run.after(1000, &at(&picked(98, true, &l))), []);
            assert_eq!(run.after(7999, &at(&picked(98, true, &l))), []);
            let notes = run.after(1, &at(&picked(98, true, &l)));
            assert_eq!(is_goal_line(&notes), !at_once, "{notes:?}");
        }
    }

    #[test]
    fn muting_and_unmuting_within_10_s_of_a_note_drops_what_was_pending() {
        // Unmuted at once, or once quiet.
        for wait in [250, 3000] {
            let mut run = just_noted();
            let v = |ids: &[i64]| at(&with_goal(false, logic(ids.iter().copied(), &[])));
            let three = v(&[1, 2, 3]);
            assert_eq!(run.after(250, &three), []);
            assert_eq!(run.after(250, &mute("Alice", three.clone())), []);
            assert_eq!(run.after(wait, &mute("Alice", three.clone())), []);
            // Its baseline moves without waiting for the gap.
            assert_eq!(run.notifier.is_pending(), wait < 2000);
            assert_eq!(run.after(250, &three), []);
            assert!(!run.notifier.is_pending());
            // The gap is still the one of the note that was shown.
            assert_eq!(run.after(250, &v(&[1, 2, 3, 4, 5])), []);
            assert_eq!(run.after(8999 - wait, &v(&[1, 2, 3, 4, 5])), []);
            let notes = run.after(1, &v(&[1, 2, 3, 4, 5]));
            assert_eq!(notes, [alices("2 new checks")]);
        }
    }

    #[test]
    fn a_type_switched_within_10_s_of_a_note_loses_only_its_line() {
        let (before, after) = every_line(1);
        for off in TYPES {
            let mut run = run_from(&before);
            // A first note, about a hint.
            let lab = [hint("Lab")];
            let noted = alice(LogicView::CaughtUp(before.clone()), &lab);
            assert_eq!(run.after(0, &noted), []);
            assert_eq!(run.after(2000, &noted).len(), 1);
            let mut after = after.clone();
            after[0].hints = Some(Arc::new(vec![hint("Lab"), hint("Cave")]));
            assert_eq!(run.after(1000, &after), []);
            run.types = without(&[off]);
            assert_eq!(run.after(3000, &after), []);
            run.types = without(&[]);
            assert_eq!(run.after(250, &after), []);
            assert_eq!(run.after(5749, &after), []);
            assert_eq!(types_of(&run.after(1, &after)), all_but(off));
            assert_eq!(run.settle(&after), []);
        }
    }

    #[test]
    fn a_reconnect_within_10_s_of_a_note_is_compared_once_quiet() {
        let replay = |l| CaughtUp { epoch: 2, ..l };
        let done = replay(with_goal(false, logic([1, 2, 3], &[SURF])));
        let halfway = replay(with_goal(false, logic([1], &[])));
        // Quiet within the gap, or after it.
        let mut run = just_noted();
        assert_eq!(run.after(250, &behind()), []);
        assert_eq!(run.after(250, &at(&halfway)), []);
        assert_eq!(run.after(250, &at(&done)), []);
        assert_eq!(run.after(3000, &at(&done)), []);
        assert_eq!(run.after(6249, &at(&done)), []);
        assert_eq!(run.after(1, &at(&done)), [alices("Surf → 1 new check")]);
        let mut run = just_noted();
        assert_eq!(run.after(9000, &behind()), []);
        assert_eq!(run.after(500, &at(&halfway)), []);
        assert_eq!(run.after(499, &at(&done)), []);
        assert_eq!(run.after(1999, &at(&done)), []);
        assert_eq!(run.after(1, &at(&done)), [alices("Surf → 1 new check")]);

        // Once quiet, it is a connection like any other for a pick or a click.
        let reconnected = || {
            let mut run = just_noted();
            assert_eq!(run.after(250, &behind()), []);
            assert_eq!(run.after(250, &at(&done)), []);
            assert_eq!(run.after(2000, &at(&done)), []);
            run
        };
        let mut run = reconnected();
        assert_eq!(run.after(250, &at(&picked(98, false, &done))), []);
        assert_eq!(run.after(250, &at(&picked(98, true, &done))), []);
        let notes = run.after(7000, &at(&picked(98, true, &done)));
        assert!(notes[0].body.starts_with("Goal in logic: "), "{notes:?}");
        let mut run = reconnected();
        let mut l = done.clone();
        l.manual = 1;
        assert_eq!(run.after(250, &at(&l)), [alices("Surf → 1 new check")]);
        l.in_logic.insert(4);
        assert_eq!(run.after(250, &at(&l)), []);
        assert_eq!(run.after(10_000, &at(&l)), [alices("1 new check")]);
    }

    /// The hints can come so late that this run already had a note.
    #[test]
    fn a_summary_held_back_by_a_note_keeps_its_title() {
        let mut run = run_from(&logic([1], &[])).restart();
        let unread = |l: &CaughtUp| {
            let mut v = at(l);
            v[0].hints = None;
            v
        };
        assert_eq!(run.after(0, &unread(&logic([1], &[]))), []);
        assert_eq!(run.after(60_000, &unread(&logic([1], &[]))), []);
        let l = logic([1, 2], &[]);
        assert_eq!(run.after(0, &unread(&l)), []);
        assert_eq!(run.after(2000, &unread(&l)), [alices("1 new check")]);
        let read = alice(LogicView::CaughtUp(l), &[hint("Cave")]);
        assert_eq!(run.after(1000, &read), []);
        assert_eq!(run.after(5000, &read), []);
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(run.after(4000, &read), [since("Alice", body)]);
    }

    #[test]
    fn a_live_hint_of_a_slot_without_a_pack_is_not_about_last_time() {
        let mut before = Run::new(Locale::En);
        before.settle(&[hinted("Alice", &[])]);
        // The watcher only looks again while something is pending.
        let mut run = before.restart();
        assert_eq!(run.after(0, &[hinted("Alice", &[])]), []);
        assert!(run.notifier.is_pending());
        assert_eq!(run.after(2000, &[hinted("Alice", &[])]), []);
        assert!(!run.notifier.is_pending());
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(
            run.settle(&[hinted("Alice", &[hint("Cave")])]),
            [alices(body)]
        );

        // It looks for 60 s at most: whatever the hints, the types or the mute.
        for off in [
            &[][..],
            &["hint"],
            &["unlocked", "unstuck", "goal_achievable"],
        ] {
            for v in [behind(), mute("Alice", behind()), offline()] {
                let mut run = before.restart();
                run.types = without(off);
                assert_eq!(run.after(0, &v), []);
                assert_eq!(run.after(60_000, &v), []);
                assert!(!run.notifier.is_pending());
            }
        }
    }

    #[test]
    fn hints_turned_on_again_without_a_pack_are_news_from_then_on() {
        let v = |rows: &[HintRow]| [hinted("Alice", rows)];
        let mut run = Run::new(Locale::En);
        assert_eq!(run.settle(&v(&[])), []);
        run.types = without(&["hint"]);
        assert_eq!(run.settle(&v(&[hint("Lab")])), []);
        run.types = without(&[]);
        assert_eq!(run.settle(&v(&[hint("Lab")])), []);
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        let after = v(&[hint("Lab"), hint("Cave")]);
        assert_eq!(run.settle(&after), [alices(body)]);
        assert_eq!(run.settle(&after), []);
    }

    /// A file format: a change here needs a new version of the file.
    #[test]
    fn a_baseline_is_saved_as_this_json() {
        let mut l = with_goal(true, logic([2, 7], &[POTION, SURF]));
        l.manual = 4;
        l.overrides = Arc::new(Overrides {
            sections: [("Cave/A".to_owned(), 1)].into(),
            ..Default::default()
        });
        let mut run = Run::new(Locale::En);
        run.settle(&alice(LogicView::CaughtUp(l), &[hint("Cave")]));
        let saved = run.notifier.baseline();
        let json = json!({
            "goals": {"Alice": 20},
            "slots": {"Alice": {
                "hints": [{
                    "receiving": "Alice", "item": "Potion",
                    "finding": "Bob", "location": "Cave",
                }],
                "logic": {
                    "pack": {"uid": "pack", "variant": "standard", "version": "1.0"},
                    "overrides": {"sections": {"Cave/A": 1}},
                    "in_logic": [2, 7],
                    "items": 2,
                    "checked": 10,
                    "stuck": false,
                    "goal": {"location": HALL, "in_logic": true},
                },
            }},
        });
        assert_eq!(serde_json::to_value(&saved).unwrap(), json);
        assert_eq!(serde_json::from_value::<RoomBaseline>(json).unwrap(), saved);
        // What is not known is left out.
        let mut run = Run::new(Locale::En);
        run.settle(&offline());
        assert_eq!(
            serde_json::to_value(run.notifier.baseline()).unwrap(),
            json!({"goals": {}, "slots": {"Alice": {}}})
        );
    }

    #[test]
    fn a_goal_is_known_only_from_the_values_seen_in_the_packs() {
        let (emerald, platinum) = ("Pokemon Emerald", "Pokemon Platinum");
        let celeste = "Celeste (Open World)";
        for (game, slot_data, goal) in [
            (
                emerald,
                json!({"goal": 1}),
                Some("Meteor Falls 1F - Rival Steven"),
            ),
            (
                emerald,
                json!({"goal": 2}),
                Some("Petalburg Gym - Leader Norman"),
            ),
            (emerald, json!({"goal": 3}), None),
            (emerald, json!({"goal": -1}), None),
            (emerald, json!({"goal": "0"}), None),
            (emerald, json!({}), None),
            (emerald, Value::Null, None),
            (emerald, json!([0]), None),
            (platinum, json!({"goal": 1}), None),
            (
                celeste,
                json!({"goal_area": "7a", "lock_goal_area": 0}),
                None,
            ),
            (celeste, json!({"goal_area": "7a"}), None),
            (
                celeste,
                json!({"goal_area": "9a", "lock_goal_area": 1}),
                None,
            ),
            ("Pokemon FireRed and LeafGreen", json!({"goal": 0}), None),
        ] {
            assert_eq!(known_goal(game, &slot_data), goal, "{game} {slot_data}");
        }
    }

    /// `tests/parity_emerald.rs` checks the same levels against PopTracker's.
    #[test]
    #[ignore = "needs AMETHYST_EMERALD_PACK"]
    fn emeralds_goal_comes_into_logic_between_mid_and_near_goal() {
        use crate::engine::PackEngine;
        use crate::pack::{Pack, rules::AccessibilityLevel};
        let pack = std::env::var_os("AMETHYST_EMERALD_PACK").expect("set AMETHYST_EMERALD_PACK");
        let fixtures =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/emerald");
        let read = |file: &str| std::fs::read_to_string(fixtures.join(file)).unwrap();
        for (point, in_logic) in [("mid", false), ("near_goal", true)] {
            let goal = crate::ap::slot::tests::recorded("emerald", point).goal;
            let engine = PackEngine::load(Pack::open(pack.as_ref()).unwrap()).unwrap();
            let frames = read(&format!("{point}.jsonl"));
            crate::dump::replay(&engine, &frames, &read("datapackage.json"), "".as_ref()).unwrap();
            engine.settle();
            let level = crate::logic::location_levels(&engine).unwrap().0[&goal.unwrap()];
            assert_eq!(level == AccessibilityLevel::Normal, in_logic, "{point}");
        }
    }

    #[test]
    fn a_pack_that_fails_leaves_the_hints() {
        let mut run = run_from(&logic([1], &[]));
        assert_eq!(run.settle(&[hinted("Alice", &[])]), []);
        let body = "New hint: Alice's Potion is at Cave in Bob's world";
        assert_eq!(
            run.settle(&[hinted("Alice", &[hint("Cave")])]),
            [alices(body)]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_items_name_is_cleaned_and_escaped() {
        let game = GameData {
            item_name_to_id: [("<b>Rock & Roll</b>\n".to_owned(), 1)].into(),
            location_name_to_id: Default::default(),
            checksum: "c1".into(),
        };
        let mut cache = DataPackageCache::new("");
        cache.insert("Game", &game);
        let named = |l| {
            let mut v = at(&l);
            v[0].names = cache.names("Game");
            v
        };
        let mut run = Run::new(Locale::En);
        assert_eq!(run.settle(&named(logic([1], &[]))), []);
        assert_eq!(
            run.settle(&named(logic([1, 2], &[1]))),
            [alices("&lt;b&gt;Rock &amp; Roll&lt;/b&gt;  → 1 new check")]
        );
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
