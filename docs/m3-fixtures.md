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

## Override targets

| Pack | uid | Variant | File |
|---|---|---|---|
| Emerald 2.1.1 | `ap_emerald` | `standard` | `scripts/autotracking.lua` (from m0-fixtures.md step 3) |
| Platinum 2.2.1 | `pokemon_platinum_ap` | `standard` | `scripts/watches.lua` |
| Celeste 2.1.3 | `celeste_poptracker` | `map_tracker` | `scripts/triggers/triggers.lua` |

## The UI codes chunk

`amethyst-dev ui-codes` loads the pack in our engine and prints a Lua chunk with
two globals, in our load order, a duplicate ID kept only at its first place (the
one `Tracker:FindObjectForCode` finds):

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
