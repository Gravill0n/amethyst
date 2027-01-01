# Amethyst — Archipelago multi-tracker

One desktop window that tracks all your slots in an Archipelago multiworld:
live status, inventory, hints, and **in-logic locations computed by each game's own apworld**.

M0 to M5 built the proof of concept on PopTracker packs. M6 to M8 reworked it: see [docs/v2-design.md](docs/v2-design.md).

## Decisions so far

| Topic | Decision | Why |
|---|---|---|
| Data source | AP websocket protocol with `tags: ["Tracker"]`. Self-hosted rooms: one connection per slot. Hosted rooms (a room page URL is saved): connections for your slots only, other players' checks from the WebHost tracker API (`/api/tracker`, polled every 30 s) | Works for archipelago.gg rooms *and* self-hosted servers; doesn't kick the game client; fewer connections on archipelago.gg (decided in M1 Phase 7) |
| Logic | The game's apworld, run by the user's installed Archipelago through the Universal Tracker apworld, in one helper process for all your slots. Neither is bundled | Packs were slow, buggy and missing for many games; same versions as the ones you play with |
| App | Tauri (Rust backend, web UI) | Small binary |
| Frontend | Vite + React + TanStack Router/Store, Tailwind, lucide-react, zod, Paraglide (i18n); Biome, Vitest, Playwright | Same stack as astral-tower / scorepad |
| Session shape | One big multiworld, many of your slots | One room config → N slot connections |
| Slots shown | **Everyone** in the room from M1: your slots get full tracking, others are status-only | Room-wide picture from day one |
| Room setup | Paste host:port (+ password) and one known slot name → app lists all room slots → tick yours | AP only reveals the player list after a successful `Connect` |
| Overview | Sortable table, one row per slot, your slots pinned on top; columns Player, Game, Connection, Checks, Status, Last item sent; room chat beside it (read + send) | Scales to 30+ slots |
| Overview filter + stuck | Filter All / With checks in logic / Stuck, kept in localStorage like the sort. A slot is stuck when it is yours, its logic is ready with 0 in logic, its goal is not done and locations are left (`room::is_stuck`, in Rust) | "Game unstuck" reuses the same rule (decided in M4) |
| Rooms | Several rooms saved, one active (connected) at a time | Simple switching, bounded connections |
| Languages | English + French via Paraglide from M1 | Public release, no retrofit later |
| Platforms | Linux + Windows (macOS later) | No Apple signing cost for v1 |
| Room editing | Edit screen for saved rooms; a changed server or password needs a re-check; a different seed is refused (add it as a new room); hosted rooms refresh their port from the room page, by button and automatically after 3 failed reconnects | archipelago.gg rooms change port when they restart |
| Room passwords | OS keyring (`keyring` crate: Secret Service / Credential Manager); `rooms.json` holds no secrets | Passwords never on disk in plain text (decided in M1) |
| Transport security | A room with a password and a bare `host:port` connects over `wss` only; plain `ws` needs an explicit `ws://` | The password never falls back to cleartext (decided in the M1 review) |
| Repo | Single Tauri app; recorded AP sessions are the test fixtures | No extra crate to maintain |
| Hints | Read **and request** from the app. Rows come from data storage (`_read_hints_{team}_{slot}`, read by your full connections, both directions); `!hint <item>` / `!hint_location <location>` go out on the requesting slot's own connection, after Rust checks the exact name and points ≥ cost | One place to manage hints; the hint row and the points are the success signal (decided in M4) |
| Notifications | Pop-ups and a history inside the app; system notifications only when switched on, off by default (since M8). A slot is compared with what was last reported or adopted, once quiet for 2 s (10 s at most). Two notifications of one slot, or two for goals, are at least 10 s apart | One per burst, and nothing is announced twice (decided in M5) |
| Notification state | `settings.json`: which types are on, and the system switch. Slot file: mute. `history/`: the last 200 of each room, with their read state. `last_seen/<room id>.json`: what was last reported, for the launch summary; a changed logic version starts silently. | A false notification at launch is worse than a missed one (decided in M5) |
| Tested games | Pokémon Emerald, Pokémon Platinum, Celeste (Open World), with recorded sessions. Any game with an installed apworld should work | Test set since M0 |
| In logic | Missing locations the apworld can reach with the items received. No sequence-break or glitched levels | One clear meaning on every page |
| Checks list | Grouped by apworld region, the same page for every game. No maps, no manual clicks | One screen to maintain; works without a pack |
| Archipelago setup | Found automatically or chosen in Settings. A "Set up" click copies one helper file into its worlds folder | Archipelago only loads worlds from there; nothing is written without a click |
| Look | Dark theme only, sidebar with your games, designed for a full window on a second screen | A white window is tiring beside a game |
| Navigation | Back and forward with Alt+Left / Alt+Right, Ctrl+K to go anywhere, one shortcut list | Usable without the mouse |
| Chat | Visible on every page of a connected room. On a game page: that slot's lines plus player messages, sent as that slot | Hints and items of the game you are playing |
| Audience | Public release (M9): cross-platform builds, user docs | |

## Scope boundaries

- **In:** read-only tracking of an Archipelago multiworld, plus chat and hint requests.
- **Out:** sending checks, memory autotracking, maps.
- **Not bundled:** Archipelago, Universal Tracker, apworlds, ROMs. Users install them.

## Architecture

```
             ┌──────────────────── Rust (Tauri core) ────────────────────┐
AP server ◄──┤ slot connections × N                                      │
 (ws/wss)    │   RoomInfo → DataPackage (cached by checksum) → Connect   │
             │   ReceivedItems / RoomUpdate / PrintJSON / SetReply       │
             │        │                                                  │
             │        ▼                                                  │
             │ SlotStatus (items, checked, missing, hints, logic)        │──► Tauri events ──► Web UI
             │        │ latest state            ▲ in logic, goal,        │
             │        ▼                         │ regions                │
             │ helper.rs ───────────────────────┘                        │
             └────────┬──────────────────────────────────────────────────┘
                      ▼ JSON lines
             Archipelago launcher (one process): Universal Tracker core + apworlds
```

- **We own the AP connection;** the helper only sees slot data, items and location ids. It never connects to a server.
- **Two connection kinds:** *your* slots run the full pipeline (items → logic); *other* slots are
  status-only Tracker connections (checked/total, goal). Cheap enough for a big room.
  Goal status is read by *your* full connections (`Get` + `SetNotify` on `_read_client_status_{team}_{slot}`
  for every player), so status-only connections stay silent after `Connect`.
- **Hosted rooms skip the status-only connections:** with a saved room page, other players' checked/total
  come from the WebHost tracker API (about a minute behind); goal status still comes from data storage.
- **Chat:** all your connections drop `NoText` and receive PrintJSON, so that a command sent as any slot shows its
  answer. Lines to everyone are read from one of them, the next connected one if it drops; equal lines within 2 s
  are one. `Say` and hint requests go out on the connection of the slot they are sent as.
  "Last item sent" comes from the `ItemSend` lines.
- **Slot save file** = per-slot choices (mute), keyed by room seed + slot.
- **Logic updates are batched:** only the latest state of a slot is computed. Big multiworlds release hundreds
  of items at once.

## Milestones

Each milestone ends with something runnable.
Reports up to M5 say "M6" for the public release, which is now M9. M0, M2 and M3 describe the PopTracker engine that
M6 removed; its API checklist is in this file's history (commit `47c1f7c`).

### M0 — Spike: PopTracker compat go/no-go
**Status:** done (2026-12-20, branch feat/m0-poptracker-spike) — GO, see docs/m0-report.md

- Rust `ApClient`: connect one slot (Tracker tag), fetch data package, receive items / checked locations / slot_data.
- Load the **Pokémon Emerald** pack in `mlua`, implement only what it calls (unimplemented API → loud log, not crash).
- Dev binary output: every location + accessibility level. Record the AP packets as fixtures → `cargo test` parity check.
- **Done when:** output matches PopTracker for the same slot at 3 points in the run (start, mid, near goal).
- **Also measure:** how many API calls the pack needed that weren't on the "must have" list → sizes M2.

### M1 — Multi-slot core + overview window
**Status:** done (2026-12-20, branch feat/m1-multi-slot-core) — 60 min live session with a forced drop, counts match the web tracker, see docs/m1-report.md. Phase 7 (2026-12-21): room chat, web tracker rows for hosted rooms, edit room, port refresh; ~4 h 45 min live session, counts match at both checks.

- Tauri + Vite/React app shell, EN/FR strings; saved room list, one active room, persisted locally.
- Room setup flow: host:port + password + one slot name → list all slots → tick yours.
- Connections for **every** slot (yours = full, others = status-only), auto-reconnect with backoff, per-slot connection state.
- Overview table: one row per slot — player, game, connection, checks done/total, status, last item sent;
  sortable; your slots pinned on top. Room chat beside the table (read + send, `!` commands).
- Edit saved rooms; room page URL fills host:port; hosted rooms read other players from the web tracker
  and refresh their port when the room restarts.
- **Done when:** a real multiworld stays connected for a session and every slot's counts match the web tracker.

### M2 — Pack engine
**Status:** done (2026-12-22, branch feat/m2-pack-engine) — Emerald, Platinum and Celeste match PopTracker at 3 points (0 diffs) and live; other games show "no logic", see docs/m2-report.md

- Full "must have" compat surface; pack variant selection; pack auto-matched per slot.
- In-logic count per slot added to the overview.
- Games without a pack: items + missing locations only (labelled "no logic").
- **Done when:** every target game with a pack matches PopTracker results; the others show the "no logic" view.

### M3 — Pack UI (items + maps)
**Status:** done (2026-12-23, branch feat/m3-pack-ui) — `ui_parity` 0 diffs for all three packs at 3 points, and the live side-by-side with PopTracker matched for Emerald, Platinum and both Celeste variants, see docs/m3-report.md

- Per-slot tab rendering the pack's `tracker_default` layout: item grids, maps, location pins coloured by accessibility.
- Location popover: sections, chest counts, rule-derived status.
- Manual clicks on items (left/right/middle, as in PopTracker) and on location sections; saved per slot, with
  a "reset to AP data" action.
- **Done when:** side-by-side with PopTracker, the same pack looks and colours the same for a live slot.

### M4 — Cross-slot views
**Status:** built (2026-12-23, branch feat/m4-cross-slot-views) — local server checks passed at the data level (hints equal the server's `!hint` listing for all 8 of your slots; an item and a location hint from a non-chat slot each spent the shown cost, 600 → 479 → 358), see docs/m4-report.md. Pending: a human pass in the real app on the local server, and the live read-only comparison with the WebHost tracker's hints.
- Overview sort/filter by in-logic checks; **stuck detector** (0 in-logic checks, goal not done).
- Hint panel across all slots: hints *for* you (where your items sit) and *against* you (what others need from your worlds); found/unfound; filter by slot.
- **Request hints:** pick a slot + item (autocomplete from the data package) → send `!hint`, or a slot + location
  of its own game → send `!hint_location`; show hint points / cost before sending. Sent on the requesting slot's
  own connection.
- **Done when:** on a local copy of the multiworld, the hint panel lists the same hints, for and against each of
  your slots, with the same found state, as the server's `!hint` output; a `!hint <item>` and a
  `!hint_location <location>` requested in the app for a slot that is not the chat slot each spend exactly the
  shown cost and appear in the panel; a slot with 0 checks in logic and its goal not done is flagged as stuck;
  the in-logic filter and sort work. On the live room, the hint panel matches the WebHost tracker's hints,
  read-only.

### M5 — Notifications
**Status:** built and merged (2026-12-30, PR #7) — "Done when" met with the real app on a local server, see docs/m5-report.md. Pending: a human pass over the two settings sections and the look of a toast, and Windows (with M9's installer).
- Desktop notifications (Tauri notification plugin, called from Rust), all on by default:
  | Trigger | How it's detected |
  |---|---|
  | **Item unlocked locations** — "Surf → 12 new checks" | Diff of the in-logic location set once a slot is quiet. New checks from in-game progress count too, without an item name |
  | **Game unstuck** | Slot's in-logic count goes from 0 to >0 |
  | **New hint** | New unfound hint for/against one of your slots; between two of your slots, one toast on each |
  | **Goal achievable** | Goal location becomes in-logic, already checked or not. Goal: your pick for the slot (saved), else the one `slot_data` gives for the three target games |
  | **Goal reached** | `ClientStatus` = GOAL, for everyone in the room |
- Per-slot mute (slot page) and per-type mute (app header), independent; batching so a release doesn't fire 200 toasts (one summary per slot).
- At launch, one "since last time" toast per slot of yours that changed while the app was closed.
- **Done when:** on a local copy of the multiworld, an item that opens checks gives one toast naming the item and
  the number of new checks; a new hint, a goal coming into logic and any player reaching their goal give one toast
  each; a stuck slot that gets checks again is announced; a release gives at most one toast per slot of yours;
  starting the app gives one catch-up toast per slot of yours that changed while it was closed, one for goals
  reached meanwhile, and none if nothing changed; the first run of a room, an uneventful reconnect, a manual click,
  a reset and a pack change give none; turning off a type or a slot silences exactly that, also after a restart.

### M6 — Apworld logic
Spec: [docs/v2-design.md § Apworld logic](docs/v2-design.md#apworld-logic-m6). The look doesn't change yet.

**Status:** built (2026-12-30, branch feat/m6-apworld-logic) — "Done when" met with the real Archipelago and the real app on a local server, see docs/m6-report.md. Pending: a human pass over the buttons and file dialogs in the real window, and Windows (with M9's installer).

- Helper process through the installed Archipelago: protocol, restarts, clean exit. First of all, start it once through
  the real AppImage file.
- Settings block: find or choose Archipelago, set up the helper, report a missing Universal Tracker.
- Find each slot's YAML, or let the user choose it.
- In-logic counts, stuck, goal and notifications follow the apworld; the goal picker goes.
- Slot page: checks by region with counts and a filter; without logic, a flat list, the reason and its action.
- Remove the PopTracker engine: packs, Lua, pack UI, maps, manual overrides, dump tools, their tests and docs.
- **Done when:** with a real Archipelago, the in-logic counts at the 9 recorded points equal those in the spec; on a
  local copy of the multiworld, all 8 of your slots show logic, and an item that opens checks updates the count and
  gives one notification; a missing Archipelago, Universal Tracker, apworld or YAML each shows its own reason, and the
  other slots keep their logic; a helper that is killed comes back by itself, and none is left after closing the app;
  nothing is written to the Archipelago folder before the "Set up" click; the first launch after the update gives no
  false notification; no PopTracker code, Lua dependency or pack fixture is left.

### M7 — New screens
**Status:** built (2026-12-31, branch feat/m7-new-screens) — "Done when" met on simulated data and in the real app, see docs/m7-report.md. Pending: a human pass on a live room and on the user's own desktop, and Windows (with M9's installer).

Spec: [docs/v2-design.md § Screens](docs/v2-design.md#screens-m7).

- Dark theme, fonts and shared parts; sidebar, top bar and room chat on every page of a connected room. The bell and
  the per-game chat come in M8.
- Back and forward, keyboard shortcuts and their list, "Go to anything" (Ctrl+K).
- New room overview, game page (with and without logic), hints, rooms, add and edit a room, settings.
- **Done when:** every screen of the spec exists and matches its mockup at 1440×900, and is usable at 900×600, in
  English and French; no white shows at any time, start-up included; every shortcut of the spec but Alt+N (M8) works, on
  AZERTY too, and does nothing wrong while typing; Alt+Left goes back exactly one page in the real app; every page can be reached
  and used with the keyboard alone; nothing the old screens could do is lost, except packs and the goal pick.

### M8 — Chat and notifications in the app
**Status:** built (2027-01-01, branch feat/m8-chat-and-notifications) — "Done when" met in the real app on a local server, see docs/m8-report.md. Pending: a human pass on a live room, with a locked keyring, and Windows (with M9's installer). M8 reworded the notifications of M5.

Spec: [docs/v2-design.md § Chat and notifications](docs/v2-design.md#chat-and-notifications-m8).

- Text on all your connections, without duplicate lines; chat filtered by game and sent as that slot.
- Notification history, notification center with unread count, pop-ups.
- System notifications behind a switch, off by default.
- A password that stays in the keyring after a save or a delete is told there, also when you have left the page.
- **Done when:** on a local copy of the multiworld, a line sent to everyone shows once; `!hint` sent from a game page
  spends that slot's points and shows its answer; the game's chat shows only its lines and player messages; a release
  gives one notification per slot of yours in the app and none from the system; with the switch on, the system shows
  them too; the history and its read state survive a restart, and a damaged history file loses nothing else.

### M9 — Public release
- CI builds (Linux AppImage/deb, Windows installer); first check of the helper and of system notifications on Windows.
- EN/FR user docs, including how to install Archipelago and Universal Tracker; README; list of tested games.
- Security pass: the helper's input and output, files written outside the config folder, the child's environment.

### Later / maybe
- Websocket compression (permessage-deflate): MultiServer 0.6.8 warns that clients without it "may stop working in the future".
- Compact always-on-top mode.
- Several rooms connected at once.
- macOS builds (signing + notarization).
- Sending checks for manual games, scouting hints from the tracker.

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| The installed Archipelago can't be started, or Universal Tracker changes its internals | No logic | Checks, items, hints and chat keep working; the reason is shown; one helper file to fix (M6) |
| Apworlds differ from what a player expects (Emerald ignores story events) | Some checks shown early | Said in the user docs; the apworld is the reference |
| Worlds that need the player's YAML | Wrong or no logic | Found by name and game, else asked for; warn when options may differ from the seed's (M6) |
| One connection per slot in a 50+ slot room | Server load, rate limits on archipelago.gg | Status-only connections send nothing after `Connect`; 4 concurrent handshakes. **M1 measured:** 9 slots on archipelago.gg, p50 ~330 ms / max ~510 ms handshake, no throttling (docs/m1-report.md); 50+ slots still unmeasured. Hosted rooms now connect your slots only (M1 Phase 7) |
| Apworlds are arbitrary Python | Security | Only those the user already installed for playing; run in a separate process |
| Licences: none found in Universal Tracker | Can't redistribute | Never bundled; the user installs it |

## Open questions

- ~~Hint requests: confirm a `Tracker`-tagged connection may send `Say` (`!hint`)?~~ → yes: MultiServer only blocks text *to* `NoText` clients; Say and `!hint` round-trip verified on a 0.6.8 server (M1 Phase 7).
- Does the helper's stdin and stdout work with the Windows console launcher? Checked in M9.
