# M3 ground truth: PopTracker UI dumps for every section and location

Same method as [m2-fixtures.md](m2-fixtures.md) (read it first: server, override,
autosaves, `script` logging, per-point commands, fixtures policy). What changes for M3:

- The override also dumps the UI state PopTracker's Lua API can see, for **every**
  section and location (not only `LOCATION_MAPPING` codes): one `AMETHYST_UI` line
  next to each `AMETHYST_DUMP` line.
- With the patched PopTracker (`AmethystPins()` global), the same idle point also
  prints one `AMETHYST_PINS` line. The stock AppImage prints none, and nothing else
  changes.
- All three packs are recorded again, transcripts included, so the M2 dumps, the UI
  dumps and the transcripts of a point all match one server state.

## The patched PopTracker (pin oracle)

`tools/poptracker-dump/pins.patch` adds lines only (29, against tag v0.35.4) and
registers one Lua global, `AmethystPins()`, right after the `Tracker` global
(`src/poptracker.cpp`), plus a read-only `Tracker::amethystLocations()` accessor
(`src/core/tracker.h`). Nothing else changes. It returns one JSON string:

```
{"pins":{"<map>":[["<location id>",state,highlight],..],..},
 "sections":{"<section full id>":true|false,..}}
```

- `pins`: every map location of every location, in pack order, grouped by its
  `map` name (maps not defined in `maps.json` included), so each list is exactly
  `Tracker::getMapLocations(map)` and the total is `ui-codes`' map-location count.
  `state` is `TrackerView::CalculateLocationState(tracker, id, mapLoc)` (`-1`
  hidden, else the bit set 1 reachable, 2 unreachable, 4 glitched, 8 inspect) and
  `highlight` is `CalculateLocationHighlight(tracker, id, mapLoc)` (-1 avoid,
  0 none, 1 no priority, 2 unspecified, 3 priority), the values the map pins are
  drawn from (`src/ui/trackerview.cpp:1161-1288`). Both resolve the ID to its
  first location, as PopTracker's UI does. These are `PackState.pins[map]`.
- `sections`: `Tracker::isVisible(location, section)` for every section full ID
  (`ref` sections resolve to their target, `src/core/tracker.cpp:1170`), first
  occurrence kept.

### YOU: install the build dependencies

From PopTracker's BUILD.md (Ubuntu / Debian), on this Pop!_OS 24.04:

```sh
sudo apt install build-essential libsdl2-dev libsdl2-image-dev libsdl2-ttf-dev libssl-dev
```

`zenity` (dialog provider) is needed at run time. Then build (clones into
`~/.cache/amethyst-m3/PopTracker`, installs nothing, prints the binary path):

```sh
tools/poptracker-dump/build-poptracker.sh
```

Run the binary with the source tree as working directory (that is where it finds
its `assets/`), e.g. `cd ~/.cache/amethyst-m3/PopTracker && ./build/linux-x86_64/poptracker`
(the exact path is what the script printed), with the same `script` logging as in
m2-fixtures.md. Smoke check: load Emerald with its override, wait for the idle
point, then `grep -c AMETHYST_PINS $LOG` is at least 1 and
`grep AMETHYST_PINS $LOG | tail -1 | cut -d' ' -f2- | jq '[.pins[] | length] | add'`
equals the map-location count `ui-codes` printed. The binary and the source tree
are never committed.

## Override targets

| Pack | uid | Variant | File |
|---|---|---|---|
| Emerald 2.1.1 | `ap_emerald` | `standard` | `scripts/autotracking.lua` (from m0-fixtures.md step 3) |
| Platinum 2.2.1 | `pokemon_platinum_ap` | `standard` | `scripts/watches.lua` |
| Celeste 2.1.3 | `celeste_poptracker` | `map_tracker` | `scripts/triggers/triggers.lua` |

## The UI codes chunk

`amethyst-dev ui-codes` loads the pack in our engine and prints a Lua chunk with
two globals, in our load order. A location whose ID is already taken is renamed
`ID[n]` at load, as PopTracker does (`src/core/tracker.cpp:426-455`), so IDs are
unique; an ID that still repeats (a section full ID) is kept only at its first place
(the one `Tracker:FindObjectForCode` finds):

- `AMETHYST_UI_SECTIONS`: every section full ID (`Location/Child/Section`);
- `AMETHYST_UI_LOCATIONS`: every location ID.

On stderr it prints the counts (sections, locations, map locations; the last one
counts every location, duplicates too). Validation checks the recorded dumps
against these counts.

From `src-tauri/` (`D=./target/debug/amethyst-dev`, `S=~/.cache/amethyst-m3`):

```sh
mkdir -p $S
$D ui-codes --pack ~/PopTracker/packs/Archipelago-Emerald-AP-Tracker-v.2.1.1.zip \
  --variant standard > $S/ui-emerald.lua
$D ui-codes --pack ~/PopTracker/packs/pokemon_platinum_ap_2.2.1.zip \
  --variant standard > $S/ui-platinum.lua
$D ui-codes --pack ~/PopTracker/packs/celeste_poptracker_2.1.3.zip \
  --variant map_tracker > $S/ui-celeste.lua
```

## YOU: install the overrides

`make-override.sh` takes the chunk as an optional 5th argument and writes the pack
file, then the chunk, then `dump.lua` (and the `.LUA` copy, as in M2). Without
the 5th argument it writes exactly what it wrote in M2. From the repo root:

```sh
S=~/.cache/amethyst-m3
tools/poptracker-dump/make-override.sh ~/PopTracker/packs/Archipelago-Emerald-AP-Tracker-v.2.1.1.zip \
  ap_emerald scripts/autotracking.lua ~/PopTracker/user-override $S/ui-emerald.lua
tools/poptracker-dump/make-override.sh ~/PopTracker/packs/pokemon_platinum_ap_2.2.1.zip \
  pokemon_platinum_ap scripts/watches.lua ~/PopTracker/user-override $S/ui-platinum.lua
tools/poptracker-dump/make-override.sh ~/PopTracker/packs/celeste_poptracker_2.1.3.zip \
  celeste_poptracker scripts/triggers/triggers.lua ~/PopTracker/user-override $S/ui-celeste.lua
```

Uninstall after the sitting:

```sh
rm -r ~/PopTracker/user-override/{ap_emerald,pokemon_platinum_ap,celeste_poptracker}
```

Move the three autosaves aside (and back afterwards) as in m2-fixtures.md, adding
`ap_emerald/2.1.1/standard` to the list.

## Dump lines

At the same idle point (3 s after the last AP event or item change), after the
`AMETHYST_DUMP` line, `dump.lua` prints:

```
AMETHYST_UI {"sections":{"<id>":{"level":n,"available":n,"count":n,"highlight":n}|null,..},
             "locations":{"<id>":level|null,..}}
AMETHYST_PINS <AmethystPins() JSON>        (only when the AmethystPins global exists)
```

Each ID is resolved with `Tracker:FindObjectForCode("@" .. id)`, and its fields are
read through the Lua API:
- sections: `AccessibilityLevel`, `AvailableChestCount`, `ChestCount` and `Highlight`;
- locations: `AccessibilityLevel` (`src/core/locationsection.cpp:213-260`, `src/core/location.cpp:15-30` at v0.35.4).

A section is `null` when nothing is found, or when what is found is not a section
(no `ChestCount`). A location is `null` when nothing is found. A location ID of the
form `A/B`, where location `A` has a section `B`, resolves to that section, as
PopTracker's lookup does (`src/core/tracker.cpp:619-650`).

## Per point

Same steps as m2-fixtures.md "Agent steps" (`dump --record`, then `expected`), plus
one step after `expected`:

```sh
$D expected-ui $LOG > $F/<point>.ui.expected.json
```

`expected-ui` writes `{"ui": <last AMETHYST_UI line>, "pins": <last AMETHYST_PINS line> | null}`.
It fails if the log has no `AMETHYST_UI` line, which means the 5th argument was missing
from the override. Validate the result: no `null`, and section and location counts equal
to the `ui-codes` counts:

```sh
jq '[.ui.sections[], .ui.locations[]] | map(select(. == null)) | length' $F/<point>.ui.expected.json
jq '.ui.sections | length, (.ui.locations | length)' $F/<point>.ui.expected.json
```

## Session log (2026-12-23)

One sitting, the server restarted between packs (Emerald, then Platinum, then
Celeste), per-point commands exactly as in m0-fixtures.md (Emerald) and
m2-fixtures.md (Platinum, Celeste), checked against those docs before sending.
Patched PopTracker v0.35.4 (`pins.patch`), Archipelago 0.6.8 server, Emerald
2.1.1 / Platinum 2.2.1 / Celeste 2.1.3.

| Pack | Points | Sections | Locations | Pins (= map locations) | nulls |
|---|---|---|---|---|---|
| Emerald | start, mid, near_goal | 6950 | 4304 | 2959 | 0 |
| Platinum | start, mid, near_goal | 5432 | 2996 | 2520 | 0 |
| Celeste | start, mid, near_goal | 6260 | 3902 | 3899 | 0 |

- Smoke check (Emerald start): one `AMETHYST_PINS` line per idle point, 2959 pins.
- Every re-recorded `<point>.expected.json` and `datapackage.json` came out
  byte-identical to the M2 recording. The `.jsonl` transcripts differ only in the
  `RoomInfo` time and, for Platinum, the order of some single-key `Retrieved`
  replies; the three M2 parity tests stay at 0 diffs on them.
- `server.log` was deleted after the sitting.
- These dumps were made before duplicate location IDs were renamed (`ID[n]`). Celeste
  has 8 such locations (4 IDs under both "Everything Summary" and "Room Summary"), so
  `ui-codes` now prints 6268 sections and 3910 locations for it; the recorded
  `AMETHYST_UI` lines lack those 8 `[1]` locations and their sections. Their pins and
  visibility are in the `AMETHYST_PINS` dump, which `ui_parity` checks. Re-record
  Celeste to cover their section levels too.
- `ui_parity` compares pins only on the maps our `PackUi` shows (PopTracker dumps every
  map), so each parity test pins the compared count (`UI_PINS`), and a map that drops out
  of `build_ui` fails it: Emerald 2959 pins on 378 maps, Platinum 2520 on 192, Celeste
  3387 on 39 (of 3899 on 92; the rest are on maps our `map_tracker` UI does not show, e.g. B/C sides).
