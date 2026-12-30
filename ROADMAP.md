# Amethyst — Archipelago multi-tracker

One desktop window that tracks all your slots in an Archipelago multiworld:
live status, inventory, hints, and **in-logic locations computed by PopTracker packs**.

## Decisions so far

| Topic | Decision | Why |
|---|---|---|
| Data source | AP websocket protocol with `tags: ["Tracker"]`. Self-hosted rooms: one connection per slot. Hosted rooms (a room page URL is saved): connections for your slots only, other players' checks from the WebHost tracker API (`/api/tracker`, polled every 30 s) | Works for archipelago.gg rooms *and* self-hosted servers; doesn't kick the game client; fewer connections on archipelago.gg (decided in M1 Phase 7) |
| Logic | Run existing PopTracker packs (JSON + Lua) through our own API compat layer | Reuses community logic + maps; no Python/apworld dependency |
| App | Tauri (Rust backend, web UI), `mlua` with Lua 5.3 (matches PopTracker 0.35.4) | Small binary, native Lua |
| Frontend | Vite + React + TanStack Router/Store, Tailwind, lucide-react, zod, Paraglide (i18n); Biome, Vitest, Playwright | Same stack as astral-tower / scorepad |
| Session shape | One big multiworld, many of your slots | One room config → N slot connections |
| Slots shown | **Everyone** in the room from M1: your slots get full tracking, others are status-only | Room-wide picture from day one |
| Room setup | Paste host:port (+ password) and one known slot name → app lists all room slots → tick yours | AP only reveals the player list after a successful `Connect` |
| Manual items | Pack items and location chests are clickable as in PopTracker; a click pins the final state (one pin per item), saved per seed, slot and pack uid; "Reset to AP data" replays the slot's engine, no reconnect | Some packs need options AP doesn't send (decided in M3) |
| Pack images | A `pack:` URI scheme serves the current pack's images through `Pack::read_bytes` | Same trust boundary as pack loading; no copy on disk (decided in M3) |
| Pack UI updates | One `PackUi` + `PackState` snapshot per evaluation on the engine thread; the Tracker tab pulls it on overview events, gated by revision | No new event, popover consistent with pins (decided in M3) |
| Map zoom/pan | PopTracker's `mapwidget.cpp` semantics, kept per map instance; the pack's `ActivateTab`/`Zoom`/`Pan`/`reset` hints applied in order | Packs drive the view (Celeste) (decided in M3) |
| Pin parity | Lua UI dumps plus a patched PopTracker (`AmethystPins()`) as oracle, diffed by `ui_parity_*` tests | Pin state and visibility aren't exposed to Lua (decided in M3) |
| Overview | Sortable table, one row per slot, your slots pinned on top; columns Player, Game, Connection, Checks, Status, Last item sent; room chat beside it (read + send) | Scales to 30+ slots |
| Overview filter + stuck | Filter All / With checks in logic / Stuck, kept in localStorage like the sort. A slot is stuck when it is yours, its pack is Ready with 0 in logic, its goal is not done and locations are left (`room::is_stuck`, in Rust) | M5's "Game unstuck" reuses the same rule (decided in M4) |
| Rooms | Several rooms saved, one active (connected) at a time | Simple switching, bounded connections |
| Languages | English + French via Paraglide from M1 | Public release, no retrofit later |
| Platforms | Linux + Windows (macOS later) | No Apple signing cost for v1 |
| Room editing | Edit screen for saved rooms; a changed server or password needs a re-check; a different seed is refused (add it as a new room); hosted rooms refresh their port from the room page, by button and automatically after 3 failed reconnects | archipelago.gg rooms change port when they restart |
| Room passwords | OS keyring (`keyring` crate: Secret Service / Credential Manager); `rooms.json` holds no secrets | Passwords never on disk in plain text (decided in M1) |
| Transport security | A room with a password and a bare `host:port` connects over `wss` only; plain `ws` needs an explicit `ws://` | The password never falls back to cleartext (decided in the M1 review) |
| Repo | Single Tauri app; the M0 parity check lives on as a `cargo test` with recorded AP fixtures | No extra crate to maintain |
| Hints | Read **and request** from the app. Rows come from data storage (`_read_hints_{team}_{slot}`, read by your full connections, both directions); `!hint <item>` / `!hint_location <location>` go out on the requesting slot's own connection, after Rust checks the exact name and points ≥ cost | One place to manage hints; the `NoText` text reply is lost, so the hint row and the points are the success signal (decided in M4) |
| Notifications | Fire even when the window is focused. A slot is compared with what was last reported or adopted, once quiet for 2 s (10 s at most). Two toasts of one slot, or two for goals, are at least 10 s apart | One toast per burst, and nothing is announced twice (decided in M5) |
| Notification state | `settings.json`: which types are on. Slot file: mute and goal pick. `last_seen/<room id>.json`: what was last reported, for the launch summary; another pack version or other manual pins start silently | A false toast at launch is worse than a missed one (decided in M5) |
| Target games | Pokémon Emerald, Pokémon Platinum, Celeste (Open World) | Your current multiworld = M0/M2 test set |
| Packs folder | `AMETHYST_PACKS_DIR`, else PopTracker's default folders; folders and zips; auto-matched per slot by game name, overridable per slot (saved per seed + slot) | No settings UI before M6 (decided in M2) |
| In logic | Missing locations whose best section is `Normal`; overview column + a slot page with items, missing locations and levels, pack and variant chooser | Sequence break / Inspect shown on the slot page only (decided in M2) |
| Instruction cap | 600k per `$func` rule and frame handler, like PopTracker; init, watches and handlers uncapped | Packs build big tables at init (FRLG) (decided in M2) |

## Target games & packs

| Game | PopTracker pack | Ver. | Lua lines | Notable | Role |
|---|---|---|---|---|---|
| Pokémon Emerald | [seto10987/Archipelago-Emerald-AP-Tracker](https://github.com/seto10987/Archipelago-Emerald-AP-Tracker) (the AliceMousie repo linked by the AP guide is gone) | 2.1.1 | ~7.9k | Smallest API surface; plain `$func` rules, `[]` sequence breaks | ✅ **M0 spike pack** |
| Pokémon Platinum | [palex00/platinum-ap-tracker](https://github.com/palex00/platinum-ap-tracker) | 2.2.1 | ~7.3k | Heavy `^$func` rules returning `AccessibilityLevel`, `{}` inspect rules, `Highlight`, `LuaItem`, `AddOnFrameHandler` | M2 |
| Celeste (Open World) | [Zeeveez/CelesteOpenWorldPoptracker](https://github.com/Zeeveez/CelesteOpenWorldPoptracker) | 2.1.3 | ~57k | Logic generated in background with `RunScriptAsync`; ~110 maps, very large layouts (~10k itemgrids); `composite_toggle`; needs PopTracker ≥ 0.35.4 | M2 stress test |

All three are MIT (Celeste has extra third-party image copyrights → never bundle).
Games without a pack still get the "no logic" view (items + missing locations) from M2.

**Gotchas found in the packs:**
- Emerald's `game_name` is `Pokémon Emerald` but the AP game is `Pokemon Emerald` → pack matching needs normalisation
  (strip accents, case-fold) + a manual "choose pack" override.
- Emerald's `manifest.json` starts with a UTF-8 BOM → JSON loader must strip it.
- Celeste's layouts are huge → the React layout renderer needs virtualisation / lazy tabs from M3.
| Audience | Public release | Pack management, sandboxing, cross-platform builds, docs |

## Scope boundaries

- **In:** PopTracker packs' `"ap"` variants (Archipelago autotracking). Read-only tracking.
- **Out:** PopTracker's memory autotrackers (SNES/UAT/LuaConnector/`AddMemoryWatch`) — the AP server already gives us the items.
- **Out (for now):** `apmanual` / `aphintgame` variants (they *send* checks/scouts to the server). Revisit after M6.
- **Not bundled:** packs. Licenses vary per pack; users install them (see M6).

## Architecture

```
             ┌──────────────────── Rust (Tauri core) ────────────────────┐
AP server ◄──┤ ApClient × N slots                                        │
 (ws/wss)    │   RoomInfo → DataPackage (cached by checksum) → Connect   │
             │   ReceivedItems / RoomUpdate / PrintJSON(hint) / SetReply │
             │        │                                                  │
             │        ▼                                                  │
             │ SlotState (items, checked, missing, hints, slot_data)     │──► Tauri events ──► Web UI
             │        │ replayed into                                    │     overview · slot tab
             │        ▼                                                  │     maps · hints · notifs
             │ PackEngine × N  (one sandboxed Lua state per slot)        │
             │   Pack loader (manifest, variant, JSON, images)           │
             │   Lua API compat (Tracker, ScriptHost, Archipelago, …)    │
             │   Rule evaluator → AccessibilityLevel per location        │
             └───────────────────────────────────────────────────────────┘
```

- **We own the AP connection; packs only see handlers.** `ApClient` fires the pack's registered
  `Clear/Item/Location/Retrieved/SetReply` handlers exactly as PopTracker would.
- **Two connection kinds:** *your* slots run the full pipeline (items → pack engine); *other* slots are
  status-only Tracker connections (checked/total, goal) with no pack loaded. Cheap enough for a big room.
  Goal status is read by *your* full connections (`Get` + `SetNotify` on `_read_client_status_{team}_{slot}`
  for every player), so status-only connections stay silent after `Connect`.
- **Hosted rooms skip the status-only connections:** with a saved room page, other players' checked/total
  come from the WebHost tracker API (about a minute behind); goal status still comes from data storage.
- **Chat:** exactly one of your connections per room drops `NoText` and receives PrintJSON; it also sends
  `Say` (chat and `!` commands). "Last item sent" comes from the `ItemSend` lines it sees.
  Hint requests are the exception: `!hint` / `!hint_location` go out on the requesting slot's own
  connection, which keeps `NoText` (the server's text reply is not received; the new hint row is).
- **One Lua state per slot** — packs use globals; two slots of the same game must not collide.
- **Slot save file** = manual item overrides + pack id/variant, keyed by room seed + slot. Survives restarts.
- **Pack auto-selection:** slot `game` (from `Connected.slot_info`) ↔ `manifest.json` `game_name`, variant with the `ap` flag.
- **Logic re-evaluation** is batched (one pass after each item packet, respecting `Tracker.BulkUpdate`),
  not per item — big multiworlds release hundreds of items at once.

## PopTracker compat surface (checklist for M0/M2)

Source of truth: `api/lua/definition/poptracker.lua` in the PopTracker repo + `doc/PACKS.md`, `doc/AUTOTRACKING.md`.

| Area | Must have (M0/M2) | Later |
|---|---|---|
Measured against the three target packs (E = Emerald, P = Platinum, C = Celeste).

| Area | M0 (Emerald) | M2 (all three) | Later / unused by targets |
|---|---|---|---|
| Pack files | `manifest.json` (BOM-safe), variants + per-variant search path, `scripts/init.lua`, items/locations/maps/layouts JSON, `settings.json` | — | `classes` |
| `Tracker` | `AddItems/Locations/Maps/Layouts`, `FindObjectForCode`, `ProviderCountForCode`, `BulkUpdate`, `AllowDeferredLogicUpdate`, `UiHint` (no-op ok); item `.Active`/`.CurrentStage`, section `.AvailableChestCount`/`.ChestCount` (measured in M0, see docs/m0-report.md) | `ActiveVariantUID` (P,C), `OpenLink` (C) | `AddClasses` |
| `ScriptHost` | `LoadScript`, `AddWatchForCode` | `require` (P,C), `CreateLuaItem` (P,C), `AddOnLocationSectionChangedHandler` (P,C), `AddOnFrameHandler` (P), `RunScriptAsync` (C) | memory/variable watches |
| `Archipelago` | `Add{Clear,Item,Location,Bounced,Retrieved,SetReply}Handler`, `PlayerNumber`, `TeamNumber`, `Get`, `SetNotify` | `GetPlayerGame` (P,C), `GetPlayerAlias`, `GetItemName`, `Seed`, `ClientStatus`, `CheckedLocations`, `MissingLocations` (C) | `AddScoutHandler`, `LocationChecks/Scouts`, `StatusUpdate` |
| Enums | — | `AccessibilityLevel.*` (P), `Highlight.*` (P,C), `ImageReference:FromPackRelativePath` (P) | — |
| Items | `toggle`, `progressive` | `consumable`, `static`, `progressive_toggle` (P), `composite_toggle` (C), `LuaItem` | `toggle_badged` |
| Rules | AND `,` / OR list, `$func\|args`, `[]`, `{}`, `@loc/section` | `^$func` (P: 246, C: 745) | — |
| Layouts (M3) | — | `array`, `itemgrid`, `group`, `dock`, `tabbed`, `map`, `layout`, `container`, `item`, `canvas` — done in M3, with `visibility_rules`, `restrict_visibility_rules`, `force_invisibility_rules` and `UiHint` `ActivateTab`/`Zoom`/`Pan`/`reset` | `tracker_broadcast`, `recentpins`, `text`, layout `class`, other hints |
| M2 extras | — | JSONC, zip packs (case-insensitive entries), `PopVersion`, `AutoTracker:GetConnectionState`, nested `LOCATION_MAPPING` entries (PMD EoS), nil watch callbacks | `JsonItem` `SetOverlay*`, `IgnoreUserInput` (logged stubs) |
| Lua stdlib | Lua 5.3 (as PopTracker 0.35.4): `string`, `table` | `math` (incl. `random`), `require` | `io`, `os`, `debug` — none of the targets use them → sandbox can drop them |

## Milestones

Each milestone ends with something runnable.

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

- Full "must have" compat surface above; pack variant selection; pack auto-matched per slot.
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
**Status:** built (2026-12-30, branch feat/m5-notifications) — "Done when" met with the real app on a local server, see docs/m5-report.md. Pending: a human pass over the two settings sections and the look of a toast, and Windows (with M6's installer).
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

### M6 — Public release
- Pack manager: point at an existing PopTracker packs folder, install from zip/URL.
- Updates: check every pack's `versions_url` on start, show what's new, update on click (never mid-run silently).
- Lua sandbox audit (no `io`/`os`/`debug`/`loadfile` outside the pack dir; CPU/memory limits per state).
- Settings screen, CI builds (Linux AppImage/deb, Windows installer), EN/FR user docs, compatibility list of tested packs.

### Later / maybe
- Websocket compression (permessage-deflate): MultiServer 0.6.8 warns that clients without it "may stop working in the future".
- Universal Tracker fallback for games with no pack.
- Compact always-on-top mode.
- Several rooms connected at once.
- macOS builds (signing + notarization).
- `apmanual` / `aphintgame` support (send checks, scout hints from the tracker).

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| Packs rely on undocumented PopTracker behaviour | Logic diverges silently | M0 diff-against-PopTracker test; keep a per-pack compat list |
| Large API surface (`LuaItem`, async scripts, layouts) | M2/M3 balloon | Implement on demand, driven by the packs you actually play |
| Packs expect manual clicks for things AP doesn't send (settings toggles, options) | Wrong logic | Manual clicks as saved per-slot overrides (M3) |
| One connection per slot in a 50+ slot room | Server load, rate limits on archipelago.gg | Status-only connections send nothing after `Connect`; 4 concurrent handshakes. **M1 measured:** 9 slots on archipelago.gg, p50 ~330 ms / max ~510 ms handshake, no throttling (docs/m1-report.md); 50+ slots still unmeasured. Hosted rooms now connect your slots only (M1 Phase 7) |
| Packs are arbitrary third-party Lua | Security issue for a public app | Sandboxed state from day one, audited in M6 |
| PopTracker / pack licences | Can't redistribute | Reimplement the API from docs, never bundle packs; confirm PopTracker licence before M6 |

## Open questions

- ~~`RunScriptAsync` (Celeste): run on a worker Lua state, or synchronously on load as a first cut?~~ → synchronously at the call in a sandboxed child state, callback after the evaluation (`settle()`); parity-tested, Celeste evaluates in ~250 ms (M2).
- ~~Hint requests: confirm a `Tracker`-tagged connection may send `Say` (`!hint`)?~~ → yes: MultiServer only blocks text *to* `NoText` clients; Say and `!hint` round-trip verified on a 0.6.8 server (M1 Phase 7).
- ~~Which PopTracker version to diff against in M0 (packs target 0.35.4)?~~ → 0.35.4 (runs Lua 5.3); fixtures need an AP server ≥ 0.6.1.
