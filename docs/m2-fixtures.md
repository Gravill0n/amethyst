# M2 ground truth: PopTracker dumps for Platinum and Celeste

Same method as [m0-fixtures.md](m0-fixtures.md) (read it first: server, override
search order, dump line format, validation). What changes for M2:

- The dump block is pack-agnostic (`tools/poptracker-dump/dump.lua`) and
  `make-override.sh` appends it to a copy of the pack's own last-loaded script,
  so no pack code is committed.
- Platinum and Celeste are recorded **in one sitting**, from the same multiworld.
- The agent runs everything except PopTracker. You (the user) install the
  override and run the PopTracker GUI. Your steps are marked **YOU** below.

## Inputs

| What | Where |
|---|---|
| Archipelago server | `~/Applications/Archipelago_0.6.8_linux-x86_64.AppImage` |
| PopTracker | `~/Applications/PopTracker-0.35.4-x86_64.AppImage` |
| Platinum pack | `~/PopTracker/packs/pokemon_platinum_ap_2.2.1.zip` (uid `pokemon_platinum_ap`, variant `standard`) |
| Celeste pack | `~/PopTracker/packs/celeste_poptracker_2.1.3.zip` (uid `celeste_poptracker`, variant `map_tracker`) |
| Multiworld | `~/Games/AP_42344838884550635815/AP_42344838884550635815.archipelago` (read once, copied) |
| Scratch dir | `~/.cache/amethyst-m2/` |
| Slots | Platinum: `Gravi_Plat` (P7). Celeste (Open World): `<CELESTE_SLOT>`, P3 or P9 (no patch file); the agent reads it from `/players` at A0 and fills it in here |

Override targets (the last script each pack's `scripts/init.lua` loads, so
`LOCATION_MAPPING` and every handler already exist when the dump block runs):

| Pack | File |
|---|---|
| Platinum 2.2.1 | `scripts/watches.lua` (`require("scripts/watches")`) |
| Celeste 2.1.3 | `scripts/triggers/triggers.lua` (`require("scripts/triggers/triggers")`) |

PopTracker's `require` and `ScriptHost:LoadScript` both read through
`Pack::ReadFile`, which checks the user override first (`src/luasandbox/require.h:42`,
`src/core/scripthost.cpp:188`, `src/core/pack.cpp:220-243` at v0.35.4). Neither pack
has a variant-specific copy of these files, so the override sits at
`<uid>/<file>` and not `<uid>/<variant>/<file>`.

The dump fires 3 s after the last AP event **or item change** (a `"*"` watch), so
Celeste's `RunScriptAsync` result, which toggles an item after the AP messages,
also gets a fresh line.

## Plan of the sitting

Two phases, one per pack. The server is restarted between them (`--disable_save`
resets it to "start"), so Platinum's checks never leak items into Celeste's
"start". Inside a phase, one PopTracker window stays open for all three points:
every AP change prints a fresh `AMETHYST_DUMP` line, and the agent snapshots the
log at each point.

```
YOU   install both overrides                       (once, 1 command)
A     agent: server up, record start/mid/near_goal for Gravi_Plat
YOU     launch PopTracker for Platinum at A1, quit it when the agent says
B     agent: server restarted, record start/mid/near_goal for <CELESTE_SLOT>
YOU     launch PopTracker for Celeste at B1, quit it when the agent says
YOU   remove both overrides                        (once, 1 command)
```

## YOU: install the overrides (before A)

From the repo root:

```sh
tools/poptracker-dump/make-override.sh ~/PopTracker/packs/pokemon_platinum_ap_2.2.1.zip \
  pokemon_platinum_ap scripts/watches.lua ~/PopTracker/user-override
tools/poptracker-dump/make-override.sh ~/PopTracker/packs/celeste_poptracker_2.1.3.zip \
  celeste_poptracker scripts/triggers/triggers.lua ~/PopTracker/user-override
```

Each prints the file it wrote. The script writes only under the out dir you give
it. Uninstall after the sitting:

```sh
rm -r ~/PopTracker/user-override/pokemon_platinum_ap ~/PopTracker/user-override/celeste_poptracker
```

## YOU: run PopTracker (A1, then B1)

Launch from the scratch dir (it has no `user-override/` folder), output teed to
the log the agent reads:

```sh
cd ~/.cache/amethyst-m2
# A1, Platinum
~/Applications/PopTracker-0.35.4-x86_64.AppImage \
  --load-pack pokemon_platinum_ap --pack-variant standard \
  --ap-host localhost:38281 --ap-slot Gravi_Plat \
  2>&1 | tee ~/.cache/amethyst-m2/poptracker-platinum.log
# B1, Celeste
~/Applications/PopTracker-0.35.4-x86_64.AppImage \
  --load-pack celeste_poptracker --pack-variant map_tracker \
  --ap-host localhost:38281 --ap-slot '<CELESTE_SLOT>' \
  2>&1 | tee ~/.cache/amethyst-m2/poptracker-celeste.log
```

Check `overriding from …/PopTracker/user-override/<uid>` in the output. If the
`--ap-*` flags don't connect, use the **AP** menu (server `localhost:38281`, the
slot above, no password). Leave the window open, without clicking anything in
the tracker, until the agent says the phase is done, then quit it. The
troubleshooting notes of m0-fixtures.md step 4 apply (`log.txt`, variant name).

## Agent steps

Setup (once):

```sh
mkdir -p ~/.cache/amethyst-m2 && cd ~/.cache/amethyst-m2
cp ~/Games/AP_42344838884550635815/AP_42344838884550635815.archipelago .
mkdir celeste-pack && unzip -q ~/PopTracker/packs/celeste_poptracker_2.1.3.zip -d celeste-pack
mkfifo console.fifo
```

Server start (A0 and B0), same FIFO trick as m0-fixtures.md step 6:

```sh
cd ~/.cache/amethyst-m2
tail -f console.fifo | script -qfc "~/Applications/Archipelago_0.6.8_linux-x86_64.AppImage \
  --executable=ArchipelagoServer --host localhost --port 38281 --disable_save \
  $HOME/.cache/amethyst-m2/AP_42344838884550635815.archipelago" /dev/null > server.log 2>&1 &
```

Wait for `server listening on 127.0.0.1:38281`. Stop it with `echo /exit > console.fifo`
before B0. Don't keep `server.log` around after the sitting (it names where
`/send_location` items go).

In `src-tauri/`, per phase:

| | Phase A | Phase B |
|---|---|---|
| `P` (pack dir) | `~/PopTracker/packs/pokemon_platinum_ap_2.2.1/platinum-ap-tracker-2.2.1` | `~/.cache/amethyst-m2/celeste-pack/CelesteOpenWorldPoptracker-2.1.3` |
| `V` | `standard` | `map_tracker` |
| `SLOT` | `Gravi_Plat` | `<CELESTE_SLOT>` |
| `F` | `tests/fixtures/platinum` | `tests/fixtures/celeste` |
| `LOG` | `~/.cache/amethyst-m2/poptracker-platinum.log` | `~/.cache/amethyst-m2/poptracker-celeste.log` |

`D=./target/debug/amethyst-dev`.

1. **A0/B0** Start the server. A0 only: `echo /players > console.fifo` and read
   `server.log` for the Celeste (Open World) slot name; fill in `<CELESTE_SLOT>`
   in this file.
2. **A1/B1** Ask the user to launch PopTracker for this pack. Wait for the first
   `AMETHYST_DUMP` line in `$LOG`.
3. For each point `start`, `mid`, `near_goal`, in that order:
   1. Send the point's commands (none for `start`; see "Per-point commands").
   2. Wait until `$LOG` has a new `AMETHYST_DUMP` line and no further one for 10 s:
      `grep -c AMETHYST_DUMP $LOG`.
   3. `$D dump --pack $P --variant $V --server localhost:38281 --slot $SLOT --record $F/<point>.jsonl`
      (`start` only: add `--record-datapackage $F/datapackage.json`).
   4. `$D expected $LOG > $F/<point>.expected.json` (it takes the last line), then
      validate it as in m0-fixtures.md step 5 (`null 0`, section count of the pack).
4. Tell the user to quit PopTracker. A only: stop the server and go to B0.

The recording connection uses the `Tracker` tag, so it never kicks PopTracker.

## Per-point commands

Picked from the recorded `$F/datapackage.json`, never from the spoiler, and kept
here with each pack's fixtures (Tasks 9 and 13). Each command is
`/send <SLOT> <item>` or `/send_location <SLOT> <location>`, one per line into
`console.fifo` with `sleep 0.15` between them, as in m0-fixtures.md. `mid` runs on
top of `start`, `near_goal` on top of `mid`.

- Platinum `mid` / `near_goal`: recorded with Task 9.
- Celeste `mid` / `near_goal`: recorded with Task 13.

## Sources

- User overrides, `--load-pack`, `--pack-variant`, `--ap-*`: PopTracker v0.35.4
  `README.md` ("User Overrides"), `doc/commandline.txt`.
- Override lookup for `require`/`LoadScript`: `src/luasandbox/require.h:42`,
  `src/core/scripthost.cpp:188`, `src/core/pack.cpp:220-243`.
- `"*"` watch (since 0.25.5) and `AddOnFrameHandler` (since 0.25.9): `doc/PACKS.md`.
