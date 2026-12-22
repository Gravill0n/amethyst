# M2 report: pack engine

Branch `feat/m2-pack-engine`, 2026-12-22. Verified against PopTracker 0.35.4 and a scratch
copy of the multiworld on a local Archipelago 0.6.8 server (`--disable_save`, 127.0.0.1).
Host, password and spoiler content are left out on purpose.

## Summary: Done when is met

- **Every target game with a pack matches PopTracker.** Recorded parity (every
  `LOCATION_MAPPING` section's level and available count, `amethyst-dev dump` vs
  PopTracker's own dump) is 0 diffs at start, mid and near goal for all three packs,
  from extracted folders and from the zips. The real app's in-logic count equals the
  count derived from PopTracker's dump at the same point (see the live check).
- **The others show the "no logic" view.** With only the three target packs installed,
  the other six of your slots show "No logic" on the overview, and their slot page lists
  items and missing locations without levels.

## Parity

| Pack | Version, variant | Sections | start | mid | near_goal | Recorded |
|---|---|---|---|---|---|---|
| Pokémon Emerald | 2.1.1, `standard` | 909 | 0 | 0 | 0 | M0 (docs/m0-fixtures.md) |
| Pokémon Platinum | 2.2.1, `standard` | 1219 | 0 | 0 | 0 | M2 (docs/m2-fixtures.md) |
| Celeste (Open World) | 2.1.3, `map_tracker` | 1215 | 0 | 0 | 0 | M2 (docs/m2-fixtures.md) |

`cargo test --test parity_<pack> -- --include-ignored` with `AMETHYST_<PACK>_PACK` set
replays the recorded AP transcript and diffs against the recorded PopTracker dump.

Celeste timings (release build): load ~60 ms, one evaluation ~250 ms, AP handlers
106–143 ms; a debug build evaluates in ~1.8 s. Each pack runs on its own thread, so the
UI never waits on it.

## Live check

The real app (`pnpm tauri dev`, debug build) on the local server, every slot ticked as
yours, `AMETHYST_PACKS_DIR` pointing at a folder with copies of the three target packs.

**Method.** "In logic" = missing locations whose best `LOCATION_MAPPING` section is
`Normal`. The expected value is computed from the recorded fixtures alone: the missing
locations come from the recorded AP transcript (`Connected.missing_locations` minus later
`RoomUpdate.checked_locations`), the levels from PopTracker's dump (`<point>.expected.json`).
Each "mid" point ran on a fresh server with only that pack's commands, as recorded, so
the server state equals the recording.

| Point | Emerald | Platinum | Celeste |
|---|---|---|---|
| start (all three at once) | 59 = 59 | 33 = 33 | 29 = 29 |
| mid (fresh server per pack) | 300 = 300 | 32 = 32 | 27 = 27 |

App value = PopTracker-derived value in every cell.

- After each server restart the app reconnected by itself and the other packs went back
  to their start values (Emerald 59 with Platinum at mid, Platinum 33 with Celeste at mid).
- Celeste switched to the `map_tracker_with_logic` variant (room restart, same 27) and
  back to Automatic.
- The other six of your slots showed "No logic"; the other player's slot shows "—".

### Your full packs folder

Same server, no `AMETHYST_PACKS_DIR`, so `~/PopTracker/packs` with every installed pack.
Non-target packs auto-load, and parity is only claimed for the three targets.

| Slot's game | Pack | First run | After Tasks 27–28 |
|---|---|---|---|
| Black and White | 4.2.1 | 24 | 24 |
| Black 2 and White 2 | 0.0.1 | 35 | 35 |
| FireRed and LeafGreen | 4.1.3 | 0, init errors | 11 |
| Explorers of Sky | 0.2.5 | "No logic", handler errors | 47, warning "2 pack errors" |
| HeartGold and SoulSilver | — | "No logic" | "No logic" |

The first run found three compat gaps, closed in Task 27:

- **Instruction cap scope.** We capped every pack call at 600k instructions; PopTracker
  caps only `$func` rules and frame handlers (`tracker.cpp:126-153`,
  `scripthost.cpp:525-528`). FRLG's `scripts/init/custom_items.lua` goes over at init.
- **Nil callbacks.** FRLG's `scripts/init/watch.lua:42` passes a function the pack never
  defines. PopTracker accepts nil and only fails if the watch fires; we now do the same.
- **Nested `LOCATION_MAPPING`.** Explorers of Sky uses `{{"@code"}, {"item", "type"}}`
  entries; we only read flat ones, so its mapping came out empty ("No logic").
- **`AutoTracker` global.** Explorers of Sky calls `AutoTracker:GetConnectionState("SNES")`.

Explorers of Sky still logs `$hasBags` errors: `locations/town.json:253` writes two rules
as one string, which PopTracker doesn't split either, so it's a pack bug. BW2 calls three
`JsonItem` display setters we log as unimplemented (`IgnoreUserInput`, `SetOverlay`,
`SetOverlayBackground`); they don't touch logic.

HG/SS isn't auto-matched: its manifest says "Pokemon Heartgold/Soulsilver", the server
"Pokemon HeartGold and SoulSilver". Pick it by hand on the slot page.

## What M2 added

- **Compat surface:** JSONC; `consumable`, `static`, `progressive_toggle`,
  `composite_toggle` items; `LuaItem`; `require` (`.LUA` before `.lua`, like PopTracker);
  `PopVersion`, `AccessibilityLevel`, `Highlight`, `ImageReference`; `^$func` level rules;
  `"*"` watches; `AddOnFrameHandler`; `AddOnLocationSectionChangedHandler`;
  `RunScriptAsync`; `ActiveVariantUID`, `OpenLink`; the Archipelago session API
  (`GetPlayerAlias`, `GetPlayerGame`, `GetItemName`, `Seed`, `CheckedLocations`,
  `MissingLocations`, `ClientStatus`); `AutoTracker:GetConnectionState`; the 600k
  instruction cap on rules and frame handlers.
- **Packs:** folders and zips (case-insensitive entries, like PopTracker); scanned from
  `AMETHYST_PACKS_DIR`, else PopTracker's default folders; matched to each slot by
  normalised game name (BOM-safe); highest version wins.
- **Runtime:** one Lua state per slot with a pack, each on its own thread; AP packets fed
  in as they arrive, re-evaluated in batches that respect `Tracker.BulkUpdate`; pack
  packets tagged with the connection epoch so none crosses a reconnect.
- **UI:** "In logic" overview column (sortable, your slots pinned, "No logic", "Pack error"
  with the reason, a warning mark when a pack logs errors); a slot page with items, missing
  locations with their level, pack errors, and a pack and variant chooser. The choice is
  saved per seed and slot (`slots/<seed>/<slot>.json`) and restarts the room.

## Decisions

- **`RunScriptAsync`** runs synchronously at the call in a sandboxed child state; its
  callback runs in `settle()` after the evaluation. Deterministic and parity-tested;
  Celeste's evaluation is fast enough that no worker state is needed.
- **In logic** counts `Normal` only; Sequence break and Inspect show as badges on the
  slot page.
- **Pack errors** never crash: they're logged, listed on the slot page and flagged on the
  overview.

## Behaviour worth knowing

- A pack that loops forever at init, in a watch or in an AP handler hangs its own engine
  thread, as it hangs PopTracker. The rest of the app keeps running.
- Async scripts are uncapped and run on the engine thread.
- Changing a slot's pack restarts the whole room (every connection reconnects once).
- `list_packs` rescans the packs folders on each call (~0.1 s, debug).
- PopTracker restores its autosave on launch. Move it aside before recording fixtures
  (docs/m2-fixtures.md).

## Not covered

- PopTracker's own GUI wasn't compared live; the live check compares against its
  recorded dumps at the same server state.
- Non-target packs: loaded and spot-checked only, no parity.
- The Save button's pending state is not covered by e2e (the mock answers at once).
- Windows: not run in M2.
