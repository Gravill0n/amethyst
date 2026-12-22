# M0 report: PopTracker compat spike

Branch `feat/m0-poptracker-spike`, 2026-12-20. Target: Pokémon Emerald pack 2.1.1
(`ap` variant) against PopTracker 0.35.4.

## Summary and verdict: GO

- **Parity:** at all 3 recorded points (start, mid, near goal), all 909 AP-mapped
  sections match PopTracker 0.35.4 on `AccessibilityLevel` and `AvailableChestCount`.
  The pack raised no Lua errors.
- **API surface:** the pack called 24 distinct APIs: 20 from the M0 must-have list,
  4 off-list item/section properties, and nothing we left unimplemented.
- **Cost:** the extra work was mostly in pack JSON features and in undocumented
  PopTracker behaviour (listed below), not in Lua API breadth. All of it is now
  pinned by tests.

Running packs through our own compat layer works: a real pack gives the same logic
results as PopTracker. M2 sizing: Emerald needed only 4 Lua properties beyond the
list plus the JSON features below. M2 cost is driven by the Platinum/Celeste column
of the roadmap compat table (`^$func`, `require`, `CreateLuaItem`,
`AddOnFrameHandler`, `RunScriptAsync`, …), not by surprises.

## Parity evidence

```sh
cd src-tauri
AMETHYST_EMERALD_PACK=<extracted Emerald 2.1.1 dir> cargo test --test parity_emerald -- --include-ignored
```

| Test | None | Normal | SequenceBreak | Cleared | Sections matching |
|---|---|---|---|---|---|
| `parity_start` | 849 | 53 | 7 | 0 | 909/909 |
| `parity_mid` | 594 | 270 | 33 | 12 | 909/909 |
| `parity_near_goal` | 74 | 612 | 78 | 145 | 909/909 |

The comparison covers every unique `@` section code in the pack's `LOCATION_MAPPING`.
Each point is a fresh-connect transcript replayed from fixtures. A replay takes
~0.75–1.0 s per point in a debug build.

Toolchain note: apt cargo 1.95 works, but apt rustdoc is broken (missing libLLVM),
so doc-tests can't run. Use `cargo test --lib --tests`.

## API measurement

From `amethyst-dev dump --replay` stderr. The output is identical at all 3 points.

| Class | API | Where the pack uses it |
|---|---|---|
| must-have | `Archipelago.PlayerNumber`, `Archipelago.TeamNumber` | autotracking: data storage keys |
| must-have | `Archipelago:Add{Bounced,Clear,Item,Location,Retrieved,SetReply}Handler` | autotracking |
| must-have | `Archipelago:Get`, `Archipelago:SetNotify` | autotracking: event / key / legendary bitmasks |
| must-have | `ScriptHost:AddWatchForCode`, `ScriptHost:LoadScript` | init, watches |
| must-have | `Tracker.AllowDeferredLogicUpdate`, `Tracker.BulkUpdate` | init, autotracking |
| must-have | `Tracker:AddItems/AddLayouts/AddLocations/AddMaps` | init |
| must-have | `Tracker:FindObjectForCode`, `Tracker:ProviderCountForCode` | everywhere |
| **off-list** | `JsonItem.Active` | `utils.lua` (`toggle_item`, `toggle_hosted_item`), `autotracking/archipelago.lua` (item handler) |
| **off-list** | `JsonItem.CurrentStage` | `autotracking/archipelago.lua` (`onClear` slot-data settings, legendary count, `tab_switch`), `logic.lua` (`has_norman_req`, `has_e4_req`) |
| **off-list** | `LocationSection.AvailableChestCount` | `autotracking/archipelago.lua` (`resetLocations`, `onLocation`, `updateLegendaries`, encounter clears) |
| **off-list** | `LocationSection.ChestCount` | `autotracking/archipelago.lua` (`resetLocations`, `updateLegendaries`) |

**Totals: 20 must-have, 4 off-list, 0 unimplemented.** `Tracker:UiHint` appears
in the pack, but only on a Bounced `MapUpdate` path that the fixtures don't
exercise. It stays a no-op.

## Pack features beyond the must-have list

These are pack JSON and rule features, not Lua calls:

- Location `ref`: 3,330 uses. 15 of them don't resolve within the pack itself,
  and they don't resolve in PopTracker either.
- `visibility_rules`: parsed, not evaluated or compared.
- `hosted_item`, `item_count`, `clear_as_group` (`clear_as_group` is stored only).
- Progressive items: `inherit_codes`, `initial_stage_idx`, `allow_disabled`, `loop`,
  `initial_active_state`.
- Codes: split on commas with whitespace trimmed, and matched case-insensitively.
- `@` paths: partial/suffix resolution. 7 mapping codes need it.
- Names containing U+200B (zero-width space).
- Lua 5.3 integer bitwise ops on `2^bit` floats (`value & 2^bit`).

## PopTracker behaviours matched

These are undocumented in PopTracker, or differ from `doc/PACKS.md`. Each one is
covered by a test.

- A location's `.AccessibilityLevel` comes from its own rules only. The core does
  no Partial aggregation; Partial is a UI bitmask, so it belongs to M3.
- `@` reference cycles settle on None, computed as a fixpoint.
- An `@` ref that doesn't resolve, or that points to an Inspect target, counts
  as met.
- Staged items never provide item-level codes (the doc says they do).
- While `BulkUpdate = true`, item watch callbacks are deferred. They're replayed
  deduplicated, keeping the last change, when it is set back to false.
- An error in the Clear handler resets `BulkUpdate`.
- The Retrieved handler receives `(key, value)` only.
- `Archipelago:Get` and `Archipelago:SetNotify` return `false` before connect.
- Setting `Active = 0` (integer) turns the item off.

## Corrections to the roadmap

- PopTracker 0.35.4 runs **Lua 5.3**, not 5.4 (`_VERSION` in its dump). We use
  mlua with feature `lua53`.
- The fixtures need an Archipelago server **≥ 0.6.1**. The multiworld was
  generated with 0.6.8, and the 0.6.8 AppImage hosts it with
  `--executable=ArchipelagoServer`.

## Known gaps (Emerald doesn't need these) → M2

- `^$func` rules. Platinum (246) and Celeste (745) need them.
- Visibility: `visibility_rules` are not compared.
- Zip packs: packs are read from extracted directories only.
- Transport: no wss and no async; M0 uses sync ws:// plus replay.
- `"*"` watches and `RemoveWatchForCode`.
- `Tracker:ProviderCountForCode("$func")`.
- Location `parent` key, renaming of duplicate IDs, JSONC.
- Lua instruction limit: PopTracker caps `$func` rules and frame handlers at
  600,000 instructions; we match it since M2.
- `CurrentStage = nil` raises an error in our engine. PopTracker raises too
  (`jsonitem.cpp:474`, `luaL_checknumber`), checked in M2.
- `items_only` variants.
- Replay can't look up item or location names for other games.

## Reproducing

Recording new fixtures (scratch server, PopTracker dump override, `dump --record`,
`expected`) is described in [`docs/m0-fixtures.md`](m0-fixtures.md).
