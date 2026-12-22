# M0 ground truth: PopTracker dump against a local server

For other packs (M2: Platinum, Celeste), the generic override and the one-sitting
procedure are in [m2-fixtures.md](m2-fixtures.md).

How to get PopTracker 0.35.4's own view of every Emerald location section, so our
Rust evaluator can be compared against it. Nothing here touches your real game:
the server hosts a scratch copy of the multiworld with saving disabled, and the
pack itself is never modified (only a user override is added).

Inputs (all outside this repo, never committed):

| What | Where |
|---|---|
| Archipelago server | `~/Applications/Archipelago_0.6.8_linux-x86_64.AppImage` |
| PopTracker | `~/Applications/PopTracker-0.35.4-x86_64.AppImage` |
| Emerald pack | `~/PopTracker/packs/Archipelago-Emerald-AP-Tracker-v.2.1.1.zip` (uid `ap_emerald`) |
| Multiworld | `~/Games/AP_<seed>/AP_<seed>.archipelago` (read once, copied) |
| Scratch dir | `~/.cache/amethyst-m0/` |

Output: one line per dump in the PopTracker log,

```
AMETHYST_DUMP {"_VERSION":"Lua 5.3","PlayerNumber":4,"sections":{"@Cities/...":{"level":6,"available":1},...}}
```

`sections` has one entry per unique `@` code in the pack's `LOCATION_MAPPING`
(909 for pack 2.1.1). `level` is the section's `AccessibilityLevel`
(None 0, Partial 1, Inspect 3, SequenceBreak 5, Normal 6, Cleared 7),
`available` its `AvailableChestCount`. `null` means PopTracker found no object
for that code.

## 1. Scratch copy of the multiworld (once)

```sh
mkdir -p ~/.cache/amethyst-m0
cp ~/Games/AP_*/AP_*.archipelago ~/.cache/amethyst-m0/
```

Never point the server at `~/Games` directly.

## 2. Start the server (terminal 1)

The AppImage's `AppRun` accepts `--executable=<name>` to start a component other
than the launcher. Run it in the foreground so its console takes commands:

```sh
cd ~/.cache/amethyst-m0
~/Applications/Archipelago_0.6.8_linux-x86_64.AppImage --executable=ArchipelagoServer \
  --host localhost --port 38281 --disable_save \
  ~/.cache/amethyst-m0/AP_*.archipelago
```

Loading takes ~15 s (it also loads your installed apworlds; the "Did not load …"
lines are harmless). Ready when it prints `server listening on 127.0.0.1:38281`.
Then type in the same terminal:

```
/players
```

Expected: `0 players of 9 connected :: Team #1: … (Gravi_Emerald) …`.
`--disable_save` means no `.apsave` is written, so every server start begins at
the untouched "start" state. Stop the server with `/exit` (or Ctrl+C).

## 3. Install the dump override (once)

PopTracker reads pack files from `<dir>/user-override/<pack uid>/` before the
pack itself, where `<dir>` is (first existing wins) `./user-override` in the
current directory, `~/PopTracker`, `~/Documents/PopTracker`, or the app folder.

```sh
tools/poptracker-dump/make-override.sh \
  ~/PopTracker/packs/Archipelago-Emerald-AP-Tracker-v.2.1.1.zip ap_emerald \
  scripts/autotracking.lua ~/PopTracker/user-override
```

(Run it from the repo root.) It writes the pack's own `scripts/autotracking.lua`
plus the dump block (`tools/poptracker-dump/dump.lua`), so the pack behaves as
before. M0 used a hand-made copy of that file; since M2 the script builds it from
the pack, so no pack code lives in this repo (docs/m2-fixtures.md).
To uninstall: `rm -r ~/PopTracker/user-override/ap_emerald`.

## 4. Run PopTracker and connect (terminal 2)

Launch from a directory that has no `user-override/` folder (the scratch dir is
fine), with output teed to a log:

```sh
cd ~/.cache/amethyst-m0
~/Applications/PopTracker-0.35.4-x86_64.AppImage \
  --load-pack ap_emerald --pack-variant standard \
  --ap-host localhost:38281 --ap-slot Gravi_Emerald \
  2>&1 | tee ~/.cache/amethyst-m0/poptracker-start.log
```

Check, in the terminal:

- `overriding from …/PopTracker/user-override/ap_emerald` appears while the pack
  loads. If not, the override is not active; check the path in step 3.
- If PopTracker prints `Logging to …/log.txt`, its "log" setting is on and stdout
  goes to that file instead of the terminal; read `AMETHYST_DUMP` from there.

If the `--ap-*` flags do not connect by themselves, use the **AP** menu in
PopTracker: server `localhost:38281`, slot `Gravi_Emerald`, no password. Make
sure the loaded variant is "Map Tracker (Horizontal)" (`standard`).

About 3 s after the last AP message the tracker prints one `AMETHYST_DUMP` line.
Any later AP activity (items, checks, data-storage updates) prints a fresh line
3 s after it settles; the last line in the log is the current state.

## 5. Validate the dump

```sh
grep AMETHYST_DUMP ~/.cache/amethyst-m0/poptracker-start.log | tail -1 | cut -d' ' -f2- | python3 -m json.tool > /dev/null && echo valid
grep AMETHYST_DUMP ~/.cache/amethyst-m0/poptracker-start.log | tail -1 | cut -d' ' -f2- | python3 -c '
import json, sys
d = json.load(sys.stdin); s = d["sections"]
print(d["_VERSION"], "player", d["PlayerNumber"], "sections", len(s), "null", sum(v is None for v in s.values()))'
```

Expected: `valid`, then `Lua 5.3 player 4 sections 909 null 0`.

## 6. Recording the three points (as done on 2026-12-20)

All three points come from **one** server session (start → mid → near goal);
`--disable_save` means a restart goes back to "start". To type into the
server console from scripts, start it with a FIFO as stdin:

```sh
cd ~/.cache/amethyst-m0 && mkfifo console.fifo
tail -f console.fifo | script -qfc "~/Applications/Archipelago_0.6.8_linux-x86_64.AppImage \
  --executable=ArchipelagoServer --host localhost --port 38281 --disable_save \
  $HOME/.cache/amethyst-m0/AP_*.archipelago" /dev/null > server.log 2>&1 &
# send a console command:  echo '/players' > console.fifo
```

At each point, in `src-tauri/` (`D=./target/debug/amethyst-dev`, `P=<extracted pack>`,
`F=tests/fixtures/emerald`):

1. `$D dump --pack $P --server localhost:38281 --slot Gravi_Emerald --record $F/<point>.jsonl`
   (start only: add `--record-datapackage $F/datapackage.json`).
2. Run PopTracker (step 4) teed to `poptracker-<point>.log`, wait for the dump, quit.
3. `$D expected ~/.cache/amethyst-m0/poptracker-<point>.log > $F/<point>.expected.json`.

### start
No actions.

### mid
Console commands (one per line into `console.fifo`):

```
/send Gravi_Emerald Stone Badge
/send Gravi_Emerald Knuckle Badge
/send Gravi_Emerald Dynamo Badge
/send Gravi_Emerald Heat Badge
/send Gravi_Emerald HM01 Cut
/send Gravi_Emerald HM05 Flash
/send Gravi_Emerald HM06 Rock Smash
/send Gravi_Emerald HM04 Strength
/send Gravi_Emerald Acro Bike
/send Gravi_Emerald Old Rod
/send_location Gravi_Emerald Littleroot Town - Amulet Coin from Mom
/send_location Gravi_Emerald Littleroot Town - Pokeballs from Rival
/send_location Gravi_Emerald Oldale Town - Gift from Shop Tutorial
/send_location Gravi_Emerald Dewford Town - Old Rod from Fisherman
/send_location Gravi_Emerald Dewford Gym - Knuckle Badge
/send_location Gravi_Emerald Dewford Gym - Leader Brawly
/send_location Gravi_Emerald Petalburg Woods - Gift from Devon Employee
/send_location Gravi_Emerald Petalburg Woods - Item Northwest
/send_location Gravi_Emerald Mauville City - Acro Bike
/send_location Gravi_Emerald Mauville Gym - Dynamo Badge
```

Then data storage event flags (bits from the pack's `flag_mapping.lua`):

```sh
$D ds-set --server localhost:38281 --slot Gravi_Emerald \
  pokemon_emerald_events_0_4=458767 pokemon_emerald_keys_0_4=817
```

`458767` = gym bits 0–3 + bits 16–18 (Mr. Stone, letter, Stern);
`817` = key bits 0, 4, 5, 8, 9 (Cut, Flash, Rock Smash, Acro Bike, Mach Bike).

### near goal
Console commands, generated from the recorded data package
(`$F/datapackage.json`), run after the mid commands:

```sh
python3 - <<'EOF' > near.cmds
import json
d = json.load(open("tests/fixtures/emerald/datapackage.json"))["Pokemon Emerald"]
for i in ["Balance Badge", "Feather Badge", "Mind Badge", "Rain Badge", "HM02 Fly",
          "HM03 Surf", "HM07 Waterfall", "HM08 Dive", "Mach Bike", "Good Rod",
          "Super Rod", "S.S. Ticket"]:
    print("/send Gravi_Emerald " + i)
prefixes = ("Route 1", "Rustboro", "Slateport", "Petalburg Gym", "Fortree", "Lilycove",
            "Mossdeep", "Sootopolis", "Verdanturf", "Fallarbor", "Lavaridge")
locs = sorted(l for l in d["location_name_to_id"] if l.startswith(prefixes))
for l in locs[::3][:150]:
    print("/send_location Gravi_Emerald " + l)
EOF
while read -r l; do echo "$l" > ~/.cache/amethyst-m0/console.fifo; sleep 0.15; done < near.cmds
$D ds-set --server localhost:38281 --slot Gravi_Emerald \
  pokemon_emerald_events_0_4=134217727 pokemon_emerald_keys_0_4=268435455 \
  pokemon_emerald_legendaries_0_4=63
```

`134217727` = event bits 0–26 (everything but the Champion);
`268435455` = key bits 0–27; `63` = legendary bits 0–5.

Item and location names were picked from the data package, not the spoiler.
Note that the server console prints where each `/send_location` item goes:
don't keep `server.log` around if you want to stay unspoiled.

Result on 2026-12-20: at all three points PopTracker 0.35.4 and `amethyst-dev dump`
agree on all 909 sections (level and available count).

## Sources

- User overrides and command line: PopTracker v0.35.4 `README.md` ("User Overrides"),
  `doc/commandline.txt`; search order in `src/poptracker.cpp`, `src/core/pack.cpp`.
- `ScriptHost:AddOnFrameHandler` (since 0.25.9), `LocationSection`, `AccessibilityLevel`:
  `doc/PACKS.md`; enum values from `api/lua/definition/poptracker.lua`.
- Archipelago handlers and `Archipelago.PlayerNumber`: `doc/AUTOTRACKING.md`.
- `print` flushes stdout per line (`lua_writeline` in `lauxlib.h`). PopTracker 0.35.4 runs Lua 5.3 (`_VERSION` in the dump).
