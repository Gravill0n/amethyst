# M3 report: pack UI (items + maps)

Branch `feat/m3-pack-ui`, 2026-12-23. Verified against PopTracker 0.35.4 and a scratch
copy of the multiworld on a local Archipelago 0.6.8 server (`--disable_save`, 127.0.0.1).
Host, password and spoiler content are left out on purpose.

## Summary: Done when is met

"Side-by-side with PopTracker, the same pack looks and colours the same for a live slot."

- **Automated:** `ui_parity` diffs every section's level, available and total count and
  highlight, every location's level, every pin's state and highlight, and every
  section's visibility against PopTracker's own dumps. It finds 0 diffs at start, mid
  and near goal for all three packs.
- **Live:** the real app and stock PopTracker 0.35.4 were run side by side on the same
  server state. The user confirmed every point of the checklist below for Emerald,
  Platinum, Celeste `map_tracker` and Celeste `map_tracker_with_logic`: no differences.

## Automated parity

Ground truth comes from the patched PopTracker (`tools/poptracker-dump/pins.patch`, the
`AmethystPins()` oracle) and the Lua UI dump. Both are recorded at the same idle point as
the M2 dumps (docs/m3-fixtures.md). The test replays the recorded AP transcript into our
engine, builds `PackState` and diffs it.

| Pack | Variant | Sections | Locations | Pins compared | start | mid | near_goal |
|---|---|---|---|---|---|---|---|
| Pokémon Emerald 2.1.1 | `standard` | 6950 | 4304 | 2959 on 378 maps | 0 | 0 | 0 |
| Pokémon Platinum 2.2.1 | `standard` | 5432 | 2996 | 2520 on 192 maps | 0 | 0 | 0 |
| Celeste 2.1.3 | `map_tracker` | 6260 | 3902 | 3387 on 39 maps | 0 | 0 | 0 |

- **Visibility** (`Tracker::isVisible`) is checked against the oracle, not inferred.
- **Pin counts are asserted** per pack (`UI_PINS`), so a map that drops out of our UI
  fails the test instead of shrinking the comparison.
- **Celeste:** PopTracker dumps 3899 pins on 92 maps. Our `map_tracker` UI shows 39 of
  them; the rest (B/C sides etc.) are not in that variant's layouts.
- **The M2 checks were re-recorded too.** The M2 parity (`parity_*`) stays at 0 diffs on
  the transcripts recorded for M3.

Run with `cargo test --test parity_<pack> -- --include-ignored` and `AMETHYST_<PACK>_PACK`
set.

## Live side-by-side

**Method.** Each pack had its own fresh server with only its mid-point commands, as
recorded (docs/m2-fixtures.md), plus Platinum's one data storage value. Then:

- the real app (`pnpm tauri dev`, debug build, `AMETHYST_PACKS_DIR` with copies of the
  three packs);
- stock PopTracker 0.35.4 (AppImage) with `--load-pack … --ap-slot …`, its autosaves
  moved aside.

The user compared these points in both windows:

1. Layout: tabs, docks, grids.
2. About 10 item images: greying, stages, counts.
3. Pin colours on 3 maps.
4. Wheel zoom and drag pan.
5. One location popover: sections, colours, chest counts.
6. One item click and one chest click, done in both apps.
7. Restart of the app: the clicks are kept.
8. "Reset to AP data": the changes count goes to 0, and the tab and zoom stay.
9. Images load, with no CSP errors.

| Pack | Variant | Result |
|---|---|---|
| Emerald | `standard` | All match |
| Platinum | `standard` | All match |
| Celeste | `map_tracker` | All match, including a pack-driven Zoom/Pan hint |
| Celeste | `map_tracker_with_logic` | All match, including the hint and logic-driven pin colours |

**Difference found and fixed:** the first launch under a dark system colour scheme gave
dark text on a dark background. The UI is now forced to light (`src/index.css`).

## Sizes and timings

Release build: `cargo test --release --test pack_ui -- --include-ignored --nocapture`
replays the `mid` point.

| Pack, variant | `PackUi` | build | `PackState` | build |
|---|---|---|---|---|
| Emerald `standard` | 1.9 MB | 33 ms | 0.26 MB | 21 ms |
| Platinum `standard` | 1.5 MB | 22 ms | 0.38 MB | 8 ms |
| Platinum `var_vertical` | 1.5 MB | 17 ms | 0.38 MB | 8 ms |
| Celeste `map_tracker` | 2.1 MB | 23 ms | 0.64 MB | 32 ms |
| Celeste `map_tracker_with_logic` | 4.5 MB | 57 ms | 0.67 MB | 32 ms |

- `PackUi` is rebuilt only when the pack changes layouts or maps, and `PackState` once
  per evaluation.
- The tab pulls state at most 4 times a second, and only when its revision changed.
- Every target pack and variant resolves its root layout, every layout key, every map
  and every image (`pack_ui` asserts it).

## What M3 added

- **Tracker tab** on the slot page. It renders the pack's `tracker_default` (or
  `_horizontal`/`_vertical`) raw: `array`, `itemgrid`, `group`, `dock`, `tabbed` (lazy),
  `map`, `layout`, `container`, `item`, `canvas`. Rendering is capped at 20000 nodes.
- **Items** with PopTracker's overlays, greying and stages.
- **Maps** as SVGs. Zoom and pan follow `mapwidget.cpp`: wheel, drag and middle-click
  reset, plus keyboard equivalents. They are kept per map instance across tab switches.
- **Pins** with PopTracker's state colours, split triangles and highlight glow.
- **Visibility rules** (`visibility_rules`, `restrict_visibility_rules`,
  `force_invisibility_rules`).
- **Location popover** with visible sections, coloured names and chest counts; `ref`
  sections show their target.
- **Clicks** are ported from `jsonitem.cpp` and `maptooltip.cpp`: left, right, middle,
  back and forward on items, and left/right on chests, with `clear_as_group`.
- **Overrides:** each click pins the final state, saved per seed, slot and pack uid in
  `slots/<seed>/<slot>.json`.
  - One pin per item: two codes of the same item, or a composite and its parts, keep
    only the latest pin.
  - "Reset to AP data" replays the slot's engine with no reconnect, and keeps the tab
    and zoom.
- **Pack settings dialog:** the pack's `settings_popup`.
- **UI hints:** `ActivateTab`, `Zoom`, `Pan` and `reset`, applied in order. Other hint
  names are logged once.
- **`pack:` URI scheme:** serves the current pack's images (png/jpg/gif) through
  `Pack::read_bytes`, the same `resolve`/`zip_key` boundary.
- **Duplicate location IDs** are renamed `ID[n]`, as in PopTracker
  (`tracker.cpp:426-455`).
- **Tooling:**
  - `amethyst-dev ui-codes` and `expected-ui`;
  - `make-override.sh` with a 5th argument for the UI dump;
  - `build-poptracker.sh` with `pins.patch`, pinned to the v0.35.4 commit.

## Known gaps

- **Celeste `[1]` locations:** the Celeste UI dumps were recorded before the `ID[n]`
  rename. They lack the section levels of the 8 `[1]` locations; their pins and
  visibility are compared. A re-record closes it.
- **Item looks** (image, greying, overlay) are checked by eye and by unit tests, not
  against a PopTracker dump.
- **Engine replay log:** the log that "Reset to AP data" replays keeps every `Bounced`
  and `SetReply` since the session started. It grows for the length of a session.
- **Not implemented:** `tracker_broadcast`, `recentpins`, `text` nodes, layout `class`
  and other hint names. No target pack uses them.
- **Pin glow** is a CSS approximation of PopTracker's `glow64.png`. The user saw no
  difference side by side.
- **Windows:** not run in M3. The `pack:` scheme uses `http://pack.localhost` there
  (CSP allows it).
