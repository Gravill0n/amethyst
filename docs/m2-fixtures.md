# M2 ground truth: PopTracker dumps for Platinum and Celeste

The transcripts and dumps here were re-recorded in M3 together with the UI dumps; see
[m3-fixtures.md](m3-fixtures.md).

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
| Slots | Platinum: `Gravi_Plat` (P7). Celeste (Open World): `Gravi_Celeste` (read from the room roster at A0) |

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

The override also needs a `.LUA` copy: `require` tries `<name>.LUA` before
`<name>.lua` (`src/luasandbox/require.h`), and zip lookups are case-insensitive
(`mz_zip_reader_locate_file_v2` with flags 0, `src/core/zip.cpp`), so
`scripts/watches.LUA` finds the pack's own zipped `watches.lua` before the
override's `.lua` is tried. `make-override.sh` writes both.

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
B     agent: server restarted, record start/mid/near_goal for Gravi_Celeste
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

Each prints the files it wrote (`<file>` and its `.LUA` copy). The script writes
only under the out dir you give it. Uninstall after the sitting (removes the
`.LUA` copies too):

```sh
rm -r ~/PopTracker/user-override/pokemon_platinum_ap ~/PopTracker/user-override/celeste_poptracker
```

## YOU: run PopTracker (A1, then B1)

**First, move each pack's autosave aside** (PopTracker restores it on launch and its
state can leak into the dump; it also overwrites it on exit). Put them back after
the sitting:

```sh
for d in pokemon_platinum_ap/2.2.1/standard celeste_poptracker/2.1.3/map_tracker; do
  f=~/.config/PopTracker/saves/$d/autosave.json; [ -f "$f" ] && mv -n "$f" "$f.amethyst-bak"
done
# after the sitting:
for d in pokemon_platinum_ap/2.2.1/standard celeste_poptracker/2.1.3/map_tracker; do
  f=~/.config/PopTracker/saves/$d/autosave.json; [ -f "$f.amethyst-bak" ] && mv "$f.amethyst-bak" "$f"
done
```

Launch from the scratch dir (it has no `user-override/` folder) under `script`,
which logs to the file the agent reads. Not `| tee`: through a pipe PopTracker's
output is block-buffered, so the dump lines never reach the log.

```sh
cd ~/.cache/amethyst-m2
# A1, Platinum
script -qfc "$HOME/Applications/PopTracker-0.35.4-x86_64.AppImage \
  --load-pack pokemon_platinum_ap --pack-variant standard \
  --ap-host localhost:38281 --ap-slot Gravi_Plat" \
  ~/.cache/amethyst-m2/poptracker-platinum.log
# B1, Celeste
script -qfc "$HOME/Applications/PopTracker-0.35.4-x86_64.AppImage \
  --load-pack celeste_poptracker --pack-variant map_tracker \
  --ap-host localhost:38281 --ap-slot Gravi_Celeste" \
  ~/.cache/amethyst-m2/poptracker-celeste.log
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
| `SLOT` | `Gravi_Plat` | `Gravi_Celeste` |
| `F` | `tests/fixtures/platinum` | `tests/fixtures/celeste` |
| `LOG` | `~/.cache/amethyst-m2/poptracker-platinum.log` | `~/.cache/amethyst-m2/poptracker-celeste.log` |

`D=./target/debug/amethyst-dev`.

1. **A0/B0** Start the server.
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

Feed a list with
`while read -r l; do echo "$l" > ~/.cache/amethyst-m2/console.fifo; sleep 0.15; done < <point>.cmds`.

### Platinum

After the console commands, data storage event flags (bit *n* = entry *n*+1 of
`FLAG_EVENT_CODES` in the pack's `scripts/autotracking/flag_mapping.lua`):

```sh
# mid: bits 4, 10, 12, 17 (Gardenia, Eterna hideout, Roark, Valley Windworks)
$D ds-set --server localhost:38281 --slot Gravi_Plat pokemon_platinum_tracked_events_0_7=136208
# near_goal: bits 0-22 except 15 (everything but Cynthia)
$D ds-set --server localhost:38281 --slot Gravi_Plat pokemon_platinum_tracked_events_0_7=8355839
```

<details><summary>Platinum mid (35 commands)</summary>

```
/send Gravi_Plat Coal Badge
/send Gravi_Plat Forest Badge
/send Gravi_Plat HM01 Cut
/send Gravi_Plat HM06 Rock Smash
/send Gravi_Plat Bicycle
/send Gravi_Plat Old Rod
/send Gravi_Plat Works Key
/send Gravi_Plat Jubilife City Fly Region
/send Gravi_Plat Oreburgh City Fly Region
/send Gravi_Plat Eterna City Fly Region
/send_location Gravi_Plat Floaroma Meadow - Bottom Left Item Ball
/send_location Gravi_Plat Floaroma Meadow - Gift from Man after Grunts
/send_location Gravi_Plat Floaroma Meadow - Hidden Item Middle of Bottom Left 3 Path Split
/send_location Gravi_Plat Floaroma Meadow - Hidden Item in Middle Left Red Flowers
/send_location Gravi_Plat Floaroma Meadow - Item after Galactic Grunts
/send_location Gravi_Plat Floaroma Meadow - Right Most Item Ball
/send_location Gravi_Plat Floaroma Meadow - Top Most Hidden Item
/send_location Gravi_Plat Floaroma Town Flower Shop - Item from Left Lady
/send_location Gravi_Plat Jubilife City - Dawn
/send_location Gravi_Plat Jubilife City - Galactic Grunt 1
/send_location Gravi_Plat Jubilife City - Item Between Buildings
/send_location Gravi_Plat Jubilife City - Item from East Clown
/send_location Gravi_Plat Jubilife City - Item from Overalls Man After Grunts Battle After Oreburgh Gym
/send_location Gravi_Plat Jubilife City - Lucas
/send_location Gravi_Plat Jubilife City Condominiums - Gift from Girl in Condominiums
/send_location Gravi_Plat Oreburgh City - Gift from Lass in Northwest Building
/send_location Gravi_Plat Oreburgh City - Left hidden item by Slag Heap
/send_location Gravi_Plat Oreburgh City - Right item by Slag Heap
/send_location Gravi_Plat Oreburgh City Gym - Badge from Roark
/send_location Gravi_Plat Oreburgh City Gym - Youngster Darius
/send_location Gravi_Plat Oreburgh Gate 1F - Camper Curtis
/send_location Gravi_Plat Oreburgh Gate B1F - Item Next to Cyclist
/send_location Gravi_Plat Oreburgh Gate B1F - Item on East Ledges
/send_location Gravi_Plat Oreburgh Mine B2F - Left item
/send_location Gravi_Plat Oreburgh Mine B2F - Worker Mason
```

</details>

<details><summary>Platinum near_goal (188 commands)</summary>

```
/send Gravi_Plat Beacon Badge
/send Gravi_Plat Canalave City Fly Region
/send Gravi_Plat Celestic Town Fly Region
/send Gravi_Plat Cobble Badge
/send Gravi_Plat Fen Badge
/send Gravi_Plat Fight Area Fly Region
/send Gravi_Plat Floaroma Town Fly Region
/send Gravi_Plat Galactic Key
/send Gravi_Plat Good Rod
/send Gravi_Plat HM02 Fly
/send Gravi_Plat HM03 Surf
/send Gravi_Plat HM04 Strength
/send Gravi_Plat HM05 Defog
/send Gravi_Plat HM07 Waterfall
/send Gravi_Plat HM08 Rock Climb
/send Gravi_Plat Hearthome City Fly Region
/send Gravi_Plat Icicle Badge
/send Gravi_Plat Marsh Pass
/send Gravi_Plat Mine Badge
/send Gravi_Plat Odd Keystone
/send Gravi_Plat Pastoria City Fly Region
/send Gravi_Plat Pokemon League Fly Region
/send Gravi_Plat Pokemon League South Fly Region
/send Gravi_Plat Relic Badge
/send Gravi_Plat Resort Area Fly Region
/send Gravi_Plat Route 221 Fly Region
/send Gravi_Plat S.S. Ticket
/send Gravi_Plat Sandgem Town Fly Region
/send Gravi_Plat Secret Key
/send Gravi_Plat Snowpoint City Fly Region
/send Gravi_Plat Solaceon Town Fly Region
/send Gravi_Plat Storage Key
/send Gravi_Plat Suite Key
/send Gravi_Plat Sunyshore City Fly Region
/send Gravi_Plat Super Rod
/send Gravi_Plat Survival Area Fly Region
/send Gravi_Plat Twinleaf Town Fly Region
/send Gravi_Plat Veilstone City Fly Region
/send_location Gravi_Plat Canalave City - Gift in First House
/send_location Gravi_Plat Canalave City - Rival
/send_location Gravi_Plat Canalave City Gym - Ace Trainer Cesar
/send_location Gravi_Plat Canalave City Gym - Black Belt Ricky
/send_location Gravi_Plat Canalave City Gym - Worker Gary
/send_location Gravi_Plat Celestic Town - Galactic Grunt
/send_location Gravi_Plat Celestic Town - Item Below Shrine Right Stairs
/send_location Gravi_Plat Celestic Town - Item from Man in Shop (Morning)
/send_location Gravi_Plat Celestic Town Fly Region
/send_location Gravi_Plat Eterna City - Gift from Old Woman in Condominiums
/send_location Gravi_Plat Eterna City - Item Behind Fence
/send_location Gravi_Plat Eterna City - Item from Underground Man
/send_location Gravi_Plat Eterna City Gym - Aroma Lady Angela
/send_location Gravi_Plat Eterna City Gym - Gift from Gardenia
/send_location Gravi_Plat Eterna City Pokemon Center - Item from Woman in Pokemon Center
/send_location Gravi_Plat Eterna Forest - Bug Catcher Phillip
/send_location Gravi_Plat Eterna Forest - Hidden Item Next to Old Chateau
/send_location Gravi_Plat Eterna Forest - Item Past First Pair of Trainers
/send_location Gravi_Plat Eterna Forest - Item in Grass Patch by Old Chateau
/send_location Gravi_Plat Eterna Forest - Psychic Elijah
/send_location Gravi_Plat Eterna Forest - Psychic Rachael
/send_location Gravi_Plat Eterna Forest Side Route - Rocky Area Right
/send_location Gravi_Plat Fuego Ironworks - Hidden Item in Short Dead End
/send_location Gravi_Plat Fuego Ironworks - Item at Furnace
/send_location Gravi_Plat Fuego Ironworks - Item in Nook Near Furnace
/send_location Gravi_Plat Fuego Ironworks - Top Right Item
/send_location Gravi_Plat Fuego Ironworks - Worker Holden
/send_location Gravi_Plat Hearthome City - Accessory from Keira in Contest Hall
/send_location Gravi_Plat Hearthome City - Item from Fan Club Chairman
/send_location Gravi_Plat Hearthome City Gym - Ace Trainer Catherine
/send_location Gravi_Plat Hearthome City Gym - Lass Molly
/send_location Gravi_Plat Hearthome City Gym - School Kid Mackenzie
/send_location Gravi_Plat Lake Valor - Galactic Grunt 1
/send_location Gravi_Plat Lake Valor - Hidden Item By Pile of Magikarp During Saturn Takeover
/send_location Gravi_Plat Lake Verity - Galactic Grunt 1
/send_location Gravi_Plat Lake Verity - Galactic Grunt 4
/send_location Gravi_Plat Pastoria City - Hidden Item in Southwest Puddle
/send_location Gravi_Plat Pastoria City - Rival
/send_location Gravi_Plat Pastoria City Gym - Fisherman Erick
/send_location Gravi_Plat Pastoria City Gym - Leader Wake
/send_location Gravi_Plat Pastoria City Gym - Tuber Caitlyn
/send_location Gravi_Plat Route 201 - Rival
/send_location Gravi_Plat Route 202 - Lass Natalie
/send_location Gravi_Plat Route 203 - Item Above Pond
/send_location Gravi_Plat Route 203 - Lass Kaitlin
/send_location Gravi_Plat Route 203 - Youngster Dallas
/send_location Gravi_Plat Route 204 North - Aroma Lady Taylor
/send_location Gravi_Plat Route 204 North - Item on Left
/send_location Gravi_Plat Route 204 South - Item Behind Eastern Pond
/send_location Gravi_Plat Route 204 South - Lass Samantha
/send_location Gravi_Plat Route 205 North - Fisherman Andrew
/send_location Gravi_Plat Route 205 North - Hidden Item in Top Right
/send_location Gravi_Plat Route 205 South - Aroma Lady Elizabeth Rematch 1
/send_location Gravi_Plat Route 205 South - Battle Girl Kelsey
/send_location Gravi_Plat Route 205 South - Camper Zackary Rematch 1
/send_location Gravi_Plat Route 205 South - Hidden Item Above Aroma Lady
/send_location Gravi_Plat Route 205 South - Item Before First Hiker
/send_location Gravi_Plat Route 205 South - Item Under Bridge
/send_location Gravi_Plat Route 206 - Accessory from NPC in Cycling Road South Gate
/send_location Gravi_Plat Route 206 - Cyclist John
/send_location Gravi_Plat Route 206 - Cyclist Nicole
/send_location Gravi_Plat Route 206 - Hidden Item Below Berry Patch
/send_location Gravi_Plat Route 206 - Item Above Berry Patch
/send_location Gravi_Plat Route 206 - Item Under Split Cycling Road Section
/send_location Gravi_Plat Route 207 - Battle Girl Helen Rematch 1
/send_location Gravi_Plat Route 207 - Camper Anthony
/send_location Gravi_Plat Route 207 - Hidden Item in Front of Cave Entrance
/send_location Gravi_Plat Route 207 - Hiker Justin
/send_location Gravi_Plat Route 207 - Item Across Wooden Bridge
/send_location Gravi_Plat Route 207 - Item in Grass NW Corner
/send_location Gravi_Plat Route 207 - Youngster Austin
/send_location Gravi_Plat Route 208 - Artist William
/send_location Gravi_Plat Route 208 - Artist William Rematch 3
/send_location Gravi_Plat Route 208 - Gift from Berry Master in House
/send_location Gravi_Plat Route 208 - Hidden Item in Corner of Grass Patch
/send_location Gravi_Plat Route 208 - Hiker Robert
/send_location Gravi_Plat Route 208 - Item Next to Rock Climb Slope
/send_location Gravi_Plat Route 209 - Breeder Albert Rematch 1
/send_location Gravi_Plat Route 209 - Breeder Jennifer
/send_location Gravi_Plat Route 209 - Breeder Jennifer Rematch 3
/send_location Gravi_Plat Route 209 - Hidden Item in Center of Big Grass Patch
/send_location Gravi_Plat Route 209 - Item Across from Pikachu Cosplayer
/send_location Gravi_Plat Route 209 - Item from Fisherman
/send_location Gravi_Plat Route 209 - Item in Pit Next to Honey Tree
/send_location Gravi_Plat Route 209 - Poke Kid Danielle
/send_location Gravi_Plat Route 209 - Young Couple Ty And Sue
/send_location Gravi_Plat Route 210 Cafe Cabin - Waitress Kati
/send_location Gravi_Plat Route 210 Center - Hidden Item in Long Grass Lower Left
/send_location Gravi_Plat Route 210 Center - Hidden Item in Long Grass Upper Right
/send_location Gravi_Plat Route 210 Center - Item in Center
/send_location Gravi_Plat Route 210 Center - Item to Left of Grass
/send_location Gravi_Plat Route 210 Center - Ninja Boy Fabian
/send_location Gravi_Plat Route 210 North - Bird Keeper Brianna
/send_location Gravi_Plat Route 210 North - Black Belt Adam
/send_location Gravi_Plat Route 210 North - Item Behind Breakable Rocks
/send_location Gravi_Plat Route 210 North - Ninja Boy Davido
/send_location Gravi_Plat Route 210 South - Belle And Pa Ava And Matt
/send_location Gravi_Plat Route 210 South - Gift from Girl on Hill
/send_location Gravi_Plat Route 210 South - Jogger Wyatt
/send_location Gravi_Plat Route 210 South - Twins Teri And Tia
/send_location Gravi_Plat Route 211 East - Gift from Ace Trainer
/send_location Gravi_Plat Route 211 East - Item in Grass
/send_location Gravi_Plat Route 211 West - Bird Keeper Alexandra
/send_location Gravi_Plat Route 211 West - Item Under Bridge
/send_location Gravi_Plat Route 212 North - Hidden Item in Bush By Mansion Entrance
/send_location Gravi_Plat Route 212 North - Item Next to Mansion
/send_location Gravi_Plat Route 212 North - Item on West Ledge
/send_location Gravi_Plat Route 212 North - Policeman Bobby
/send_location Gravi_Plat Route 212 North - Rich Boy Jason
/send_location Gravi_Plat Route 212 South - Fisherman Josh
/send_location Gravi_Plat Route 212 South - Hidden Item Below Two Trees on Corner
/send_location Gravi_Plat Route 212 South - Hidden Item in Deep Mud South of Honey Tree
/send_location Gravi_Plat Route 212 South - Hidden Item in Top Right of Mud Near Pastoria
/send_location Gravi_Plat Route 212 South - Item By Grass Patch in Water
/send_location Gravi_Plat Route 212 South - Item in Bottom Left of West Grass Area
/send_location Gravi_Plat Route 212 South - Item on Ledge Above Move Tutor
/send_location Gravi_Plat Route 212 South - Parasol Lady Sabrina
/send_location Gravi_Plat Route 212 South - Ranger Jeffrey
/send_location Gravi_Plat Route 212 South - Scientist Stefano
/send_location Gravi_Plat Route 213 - Gift from Clown in NW House
/send_location Gravi_Plat Route 213 - Hidden Item Next to Honey Tree
/send_location Gravi_Plat Route 213 - Hidden Item in Grass After Rock Climb Slope
/send_location Gravi_Plat Route 213 - Hidden Item on Beach Near Tubers
/send_location Gravi_Plat Route 213 - Hidden Item on Sandy Island
/send_location Gravi_Plat Route 213 - Item By Grass After Rock Climb Slope
/send_location Gravi_Plat Route 213 - Item from Rich Boy in Rock Climb House
/send_location Gravi_Plat Route 213 - Item to Left of Hotel Entrance
/send_location Gravi_Plat Route 213 - Swimmer Haley
/send_location Gravi_Plat Route 213 - Tuber Chelsea
/send_location Gravi_Plat Route 214 - Collector Brady
/send_location Gravi_Plat Route 214 - Hidden Item in Corner Above Beauty
/send_location Gravi_Plat Route 214 - Item Across Pond
/send_location Gravi_Plat Route 214 - Item in Fence Dead End Above Honey Tree
/send_location Gravi_Plat Route 214 - Psychic Abigail
/send_location Gravi_Plat Route 214 - Ruin Maniac Ronald
/send_location Gravi_Plat Route 215 - Black Belt Derek
/send_location Gravi_Plat Route 215 - Gift from Black Belt
/send_location Gravi_Plat Route 215 - Hidden Item on Hill With Two Bridges
/send_location Gravi_Plat Route 215 - Item Circled By Runner
/send_location Gravi_Plat Route 215 - Item West of Ace Trainers
/send_location Gravi_Plat Route 215 - Ruin Maniac Calvin
/send_location Gravi_Plat Route 216 - Ace Trainer Laura
/send_location Gravi_Plat Route 216 - Bottom Item on Rock Climb Ledge
/send_location Gravi_Plat Route 216 - Item South of West Bridge
/send_location Gravi_Plat Route 216 - Skier Andrea
/send_location Gravi_Plat Route 216 - Skier Kaitlyn
/send_location Gravi_Plat Route 217 - Ace Trainer Olivia
/send_location Gravi_Plat Route 217 - Gift from Hiker
/send_location Gravi_Plat Route 217 - Hidden Item Near Skier Above Hiker's House
/send_location Gravi_Plat Route 217 - Hidden Item North of Lower Right Pair of Trees
```

</details>

### Celeste

No data storage writes.

<details><summary>Celeste mid (37 commands)</summary>

```
/send Gravi_Celeste Springs
/send Gravi_Celeste Dash Refills
/send Gravi_Celeste Traffic Blocks
/send Gravi_Celeste Dream Blocks
/send Gravi_Celeste Moving Platforms
/send Gravi_Celeste Coins
/send Gravi_Celeste Sinking Platforms
/send Gravi_Celeste A-Side Springs
/send Gravi_Celeste A-Side Dash Refills
/send Gravi_Celeste A-Side Traffic Blocks
/send Gravi_Celeste A-Side Dream Blocks
/send Gravi_Celeste A-Side Coins
/send_location Gravi_Celeste Forsaken City A - Cassette
/send_location Gravi_Celeste Forsaken City A - Crystal Heart
/send_location Gravi_Celeste Forsaken City A - Room 1
/send_location Gravi_Celeste Forsaken City A - Room 10z
/send_location Gravi_Celeste Forsaken City A - Room 11
/send_location Gravi_Celeste Forsaken City A - Room 12
/send_location Gravi_Celeste Forsaken City A - Room 12z Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 3
/send_location Gravi_Celeste Forsaken City A - Room 3b Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 5 Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 5z
/send_location Gravi_Celeste Forsaken City A - Room 6 Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 6c
/send_location Gravi_Celeste Forsaken City A - Room 7
/send_location Gravi_Celeste Forsaken City A - Room 7z
/send_location Gravi_Celeste Forsaken City A - Room 7zb Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 8b Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 8zb Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 9b
/send_location Gravi_Celeste Forsaken City A - Room 9c Strawberry
/send_location Gravi_Celeste Forsaken City A - Room end
/send_location Gravi_Celeste Forsaken City A - Room s1 Strawberry
/send_location Gravi_Celeste Old Site A - Cassette
/send_location Gravi_Celeste Old Site A - Intervention
/send_location Gravi_Celeste Old Site A - Room 1
```

</details>

<details><summary>Celeste near_goal (230 commands)</summary>

```
/send Gravi_Celeste A-Side Badeline Boosters
/send Gravi_Celeste A-Side Bird
/send Gravi_Celeste A-Side Blue Boosters
/send Gravi_Celeste A-Side Blue Cassette Blocks
/send Gravi_Celeste A-Side Blue Clouds
/send Gravi_Celeste A-Side Blue Torches
/send Gravi_Celeste A-Side Breaker Boxes
/send Gravi_Celeste A-Side Bumpers
/send Gravi_Celeste A-Side Core Blocks
/send Gravi_Celeste A-Side Core Toggles
/send Gravi_Celeste A-Side Dash Switches
/send Gravi_Celeste A-Side Double Dash Refills
/send Gravi_Celeste A-Side Feathers
/send Gravi_Celeste A-Side Fire and Ice Balls
/send Gravi_Celeste A-Side Green Cassette Blocks
/send Gravi_Celeste A-Side Jellyfish
/send Gravi_Celeste A-Side Kevins
/send Gravi_Celeste A-Side Move Blocks
/send Gravi_Celeste A-Side Moving Platforms
/send Gravi_Celeste A-Side Pink Cassette Blocks
/send Gravi_Celeste A-Side Pink Clouds
/send Gravi_Celeste A-Side Pufferfish
/send Gravi_Celeste A-Side Red Boosters
/send Gravi_Celeste A-Side Seekers
/send Gravi_Celeste A-Side Sinking Platforms
/send Gravi_Celeste A-Side Strawberry Seeds
/send Gravi_Celeste A-Side Swap Blocks
/send Gravi_Celeste A-Side Theo Crystal
/send Gravi_Celeste A-Side White Block
/send Gravi_Celeste A-Side Yellow Cassette Blocks
/send Gravi_Celeste A-Side Yellow Torches
/send Gravi_Celeste Badeline Boosters
/send Gravi_Celeste Bird
/send Gravi_Celeste Blue Boosters
/send Gravi_Celeste Blue Cassette Blocks
/send Gravi_Celeste Blue Clouds
/send Gravi_Celeste Blue Torches
/send Gravi_Celeste Breaker Boxes
/send Gravi_Celeste Bumpers
/send Gravi_Celeste Celestial Resort - Blue Cassette Blocks
/send Gravi_Celeste Celestial Resort - Coins
/send Gravi_Celeste Celestial Resort - Dash Refills
/send Gravi_Celeste Celestial Resort - Moving Platforms
/send Gravi_Celeste Celestial Resort - Pink Cassette Blocks
/send Gravi_Celeste Celestial Resort - Sinking Platforms
/send Gravi_Celeste Celestial Resort - Springs
/send Gravi_Celeste Celestial Resort A - Blue Cassette Blocks
/send Gravi_Celeste Celestial Resort A - Coins
/send Gravi_Celeste Celestial Resort A - Dash Refills
/send Gravi_Celeste Celestial Resort A - Elevator Shaft
/send Gravi_Celeste Celestial Resort A - Front Door Key
/send Gravi_Celeste Celestial Resort A - Hallway Key 1
/send Gravi_Celeste Celestial Resort A - Hallway Key 2
/send Gravi_Celeste Celestial Resort A - Huge Mess
/send Gravi_Celeste Celestial Resort A - Huge Mess Key
/send Gravi_Celeste Celestial Resort A - Moving Platforms
/send Gravi_Celeste Celestial Resort A - Pink Cassette Blocks
/send Gravi_Celeste Celestial Resort A - Presidential Suite
/send Gravi_Celeste Celestial Resort A - Presidential Suite Key
/send Gravi_Celeste Celestial Resort A - Sinking Platforms
/send Gravi_Celeste Celestial Resort A - Springs
/send Gravi_Celeste Celestial Resort B - Blue Cassette Blocks
/send Gravi_Celeste Celestial Resort B - Coins
/send Gravi_Celeste Celestial Resort B - Dash Refills
/send Gravi_Celeste Celestial Resort B - Library
/send Gravi_Celeste Celestial Resort B - Moving Platforms
/send Gravi_Celeste Celestial Resort B - Pink Cassette Blocks
/send Gravi_Celeste Celestial Resort B - Rooftop
/send Gravi_Celeste Celestial Resort B - Sinking Platforms
/send Gravi_Celeste Celestial Resort B - Springs
/send Gravi_Celeste Celestial Resort B - Staff Quarters
/send Gravi_Celeste Celestial Resort C - Coins
/send Gravi_Celeste Celestial Resort C - Dash Refills
/send Gravi_Celeste Celestial Resort C - Sinking Platforms
/send Gravi_Celeste Celestial Resort Cassette - A Side
/send Gravi_Celeste Celestial Resort Cassette - B Side
/send Gravi_Celeste Celestial Resort Cassette - C Side
/send Gravi_Celeste Climb
/send Gravi_Celeste Core - Badeline Boosters
/send Gravi_Celeste Core - Blue Cassette Blocks
/send_location Gravi_Celeste Celestial Resort A - Cassette
/send_location Gravi_Celeste Celestial Resort A - Front Door Key
/send_location Gravi_Celeste Celestial Resort A - Hallway Key 2
/send_location Gravi_Celeste Celestial Resort A - Level Clear
/send_location Gravi_Celeste Celestial Resort A - Room 00-a
/send_location Gravi_Celeste Celestial Resort A - Room 00-b Strawberry
/send_location Gravi_Celeste Celestial Resort A - Room 01-b
/send_location Gravi_Celeste Celestial Resort A - Room 02-b
/send_location Gravi_Celeste Celestial Resort A - Room 03-a
/send_location Gravi_Celeste Celestial Resort A - Room 03-b Strawberry 2
/send_location Gravi_Celeste Celestial Resort A - Room 04-c
/send_location Gravi_Celeste Celestial Resort A - Room 05-a
/send_location Gravi_Celeste Celestial Resort A - Room 06-a
/send_location Gravi_Celeste Celestial Resort A - Room 06-b Strawberry
/send_location Gravi_Celeste Celestial Resort A - Room 06-d
/send_location Gravi_Celeste Celestial Resort A - Room 07-b
/send_location Gravi_Celeste Celestial Resort A - Room 08-b
/send_location Gravi_Celeste Celestial Resort A - Room 08-x
/send_location Gravi_Celeste Celestial Resort A - Room 09-d
/send_location Gravi_Celeste Celestial Resort A - Room 10-c
/send_location Gravi_Celeste Celestial Resort A - Room 10-y
/send_location Gravi_Celeste Celestial Resort A - Room 11-a
/send_location Gravi_Celeste Celestial Resort A - Room 11-d
/send_location Gravi_Celeste Celestial Resort A - Room 11-y
/send_location Gravi_Celeste Celestial Resort A - Room 12-c
/send_location Gravi_Celeste Celestial Resort A - Room 12-x
/send_location Gravi_Celeste Celestial Resort A - Room 13-a
/send_location Gravi_Celeste Celestial Resort A - Room 13-x
/send_location Gravi_Celeste Celestial Resort A - Room roof01
/send_location Gravi_Celeste Celestial Resort A - Room roof03 Strawberry
/send_location Gravi_Celeste Celestial Resort A - Room roof06
/send_location Gravi_Celeste Celestial Resort A - Room roof06b
/send_location Gravi_Celeste Celestial Resort A - Room s1
/send_location Gravi_Celeste Celestial Resort A - Room s2 Strawberry 2
/send_location Gravi_Celeste Forsaken City A - Chasm
/send_location Gravi_Celeste Forsaken City A - Level Clear
/send_location Gravi_Celeste Forsaken City A - Room 10zb
/send_location Gravi_Celeste Forsaken City A - Room 11z
/send_location Gravi_Celeste Forsaken City A - Room 2
/send_location Gravi_Celeste Forsaken City A - Room 3b
/send_location Gravi_Celeste Forsaken City A - Room 5a
/send_location Gravi_Celeste Forsaken City A - Room 6
/send_location Gravi_Celeste Forsaken City A - Room 6z
/send_location Gravi_Celeste Forsaken City A - Room 7a Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 8
/send_location Gravi_Celeste Forsaken City A - Room 8zb
/send_location Gravi_Celeste Forsaken City A - Room 9b Strawberry
/send_location Gravi_Celeste Forsaken City A - Room 9z Strawberry
/send_location Gravi_Celeste Forsaken City A - Winged Golden Strawberry
/send_location Gravi_Celeste Forsaken City B - Level Clear
/send_location Gravi_Celeste Forsaken City B - Room 02
/send_location Gravi_Celeste Forsaken City B - Room 03 Binoculars
/send_location Gravi_Celeste Forsaken City B - Room 05b
/send_location Gravi_Celeste Forsaken City B - Room 08
/send_location Gravi_Celeste Forsaken City B - Room 09 Binoculars
/send_location Gravi_Celeste Forsaken City B - Room end
/send_location Gravi_Celeste Forsaken City C - Level Clear
/send_location Gravi_Celeste Forsaken City C - Room 01 Binoculars
/send_location Gravi_Celeste Golden Ridge A - Cassette
/send_location Gravi_Celeste Golden Ridge A - Golden Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room a-00
/send_location Gravi_Celeste Golden Ridge A - Room a-01x Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room a-03
/send_location Gravi_Celeste Golden Ridge A - Room a-04 Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room a-06 Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room a-08
/send_location Gravi_Celeste Golden Ridge A - Room a-10
/send_location Gravi_Celeste Golden Ridge A - Room a-11 Binoculars
/send_location Gravi_Celeste Golden Ridge A - Room b-01 Strawberry 1
/send_location Gravi_Celeste Golden Ridge A - Room b-02 Binoculars
/send_location Gravi_Celeste Golden Ridge A - Room b-03
/send_location Gravi_Celeste Golden Ridge A - Room b-04 Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room b-07
/send_location Gravi_Celeste Golden Ridge A - Room b-08 Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room b-secb
/send_location Gravi_Celeste Golden Ridge A - Room c-00 Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room c-02
/send_location Gravi_Celeste Golden Ridge A - Room c-05 Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room c-06b
/send_location Gravi_Celeste Golden Ridge A - Room c-08
/send_location Gravi_Celeste Golden Ridge A - Room c-10
/send_location Gravi_Celeste Golden Ridge A - Room d-00b
/send_location Gravi_Celeste Golden Ridge A - Room d-01
/send_location Gravi_Celeste Golden Ridge A - Room d-03
/send_location Gravi_Celeste Golden Ridge A - Room d-05
/send_location Gravi_Celeste Golden Ridge A - Room d-07 Strawberry
/send_location Gravi_Celeste Golden Ridge A - Room d-09 Strawberry
/send_location Gravi_Celeste Mirror Temple A - Cassette
/send_location Gravi_Celeste Mirror Temple A - Depths Key
/send_location Gravi_Celeste Mirror Temple A - Level Clear
/send_location Gravi_Celeste Mirror Temple A - Room a-00b
/send_location Gravi_Celeste Mirror Temple A - Room a-00x
/send_location Gravi_Celeste Mirror Temple A - Room a-01 Strawberry 1
/send_location Gravi_Celeste Mirror Temple A - Room a-02 Strawberry
/send_location Gravi_Celeste Mirror Temple A - Room a-04
/send_location Gravi_Celeste Mirror Temple A - Room a-05 Strawberry
/send_location Gravi_Celeste Mirror Temple A - Room a-07
/send_location Gravi_Celeste Mirror Temple A - Room a-09
/send_location Gravi_Celeste Mirror Temple A - Room a-11 Strawberry
/send_location Gravi_Celeste Mirror Temple A - Room a-14
/send_location Gravi_Celeste Mirror Temple A - Room a-15 Strawberry
/send_location Gravi_Celeste Mirror Temple A - Room b-01b
/send_location Gravi_Celeste Mirror Temple A - Room b-02
/send_location Gravi_Celeste Mirror Temple A - Room b-04
/send_location Gravi_Celeste Mirror Temple A - Room b-06
/send_location Gravi_Celeste Mirror Temple A - Room b-09
/send_location Gravi_Celeste Mirror Temple A - Room b-11
/send_location Gravi_Celeste Mirror Temple A - Room b-13
/send_location Gravi_Celeste Mirror Temple A - Room b-16
/send_location Gravi_Celeste Mirror Temple A - Room b-17 Strawberry 2
/send_location Gravi_Celeste Mirror Temple A - Room b-19
/send_location Gravi_Celeste Mirror Temple A - Room b-20 Strawberry 2
/send_location Gravi_Celeste Mirror Temple A - Room b-22
/send_location Gravi_Celeste Mirror Temple A - Room c-01
/send_location Gravi_Celeste Mirror Temple A - Room c-07
/send_location Gravi_Celeste Mirror Temple A - Room c-08b
/send_location Gravi_Celeste Mirror Temple A - Room c-11
/send_location Gravi_Celeste Mirror Temple A - Room d-00
/send_location Gravi_Celeste Mirror Temple A - Room d-03
/send_location Gravi_Celeste Mirror Temple A - Room d-04 Strawberry 2
/send_location Gravi_Celeste Mirror Temple A - Room d-07
/send_location Gravi_Celeste Mirror Temple A - Room d-13
/send_location Gravi_Celeste Mirror Temple A - Room d-15 Strawberry 1
/send_location Gravi_Celeste Mirror Temple A - Room d-19 Strawberry
/send_location Gravi_Celeste Mirror Temple A - Room e-00
/send_location Gravi_Celeste Mirror Temple A - Room e-03
/send_location Gravi_Celeste Mirror Temple A - Room e-06
/send_location Gravi_Celeste Mirror Temple A - Room e-08
/send_location Gravi_Celeste Mirror Temple A - Room e-11
/send_location Gravi_Celeste Mirror Temple A - Search Key 1
/send_location Gravi_Celeste Mirror Temple A - Unravelling
/send_location Gravi_Celeste Old Site A - Golden Strawberry
/send_location Gravi_Celeste Old Site A - Room 1 Strawberry
/send_location Gravi_Celeste Old Site A - Room 11
/send_location Gravi_Celeste Old Site A - Room 12c
/send_location Gravi_Celeste Old Site A - Room 12d Strawberry
/send_location Gravi_Celeste Old Site A - Room 3
/send_location Gravi_Celeste Old Site A - Room 4 Strawberry
/send_location Gravi_Celeste Old Site A - Room 6
/send_location Gravi_Celeste Old Site A - Room 8 Strawberry
/send_location Gravi_Celeste Old Site A - Room 9b
/send_location Gravi_Celeste Old Site A - Room d0 Strawberry
/send_location Gravi_Celeste Old Site A - Room d2
/send_location Gravi_Celeste Old Site A - Room d3
/send_location Gravi_Celeste Old Site A - Room d4
/send_location Gravi_Celeste Old Site A - Room d5 Strawberry
/send_location Gravi_Celeste Old Site A - Room d7
/send_location Gravi_Celeste Old Site A - Room end_0
/send_location Gravi_Celeste Old Site A - Room end_3
/send_location Gravi_Celeste Old Site A - Room end_3c Strawberry
```

</details>

## Results

Codes whose level or available count differs between Amethyst and PopTracker
(`amethyst-dev dump` vs the recorded `expected.json`), at recording time:

| Pack | Codes | start | mid | near_goal |
|---|---|---|---|---|
| Platinum (`standard`) | 1219 | 0 | 0 | 0 |
| Celeste (`map_tracker`) | 1215 | 0 | 0 | 0 |

The first Platinum run (2026-12-22, 11:00) gave 2 near_goal diffs
(`@Sandgem Town/Lab - First Item from Prof Oak` and
`@Sandgem Town/Lab - Item from Prof Rowan (After Regional Dex)`: PopTracker 6, Amethyst 3).
Not an engine bug: PopTracker restored its autosave on launch
(`src/poptracker.cpp:1386-1450`), which held `Regional Pokemon Seen = 132` from real
play. The pack only resets ITEM_MAPPING items on Clear, and the slot's seen-Pokémon
data storage key is null, so that count survived and `^$see_regional_mons`
(`scripts/logic/logic.lua:537`) returned Normal. Platinum was re-recorded at 11:20 with
the autosave moved aside: 0/0/0. Celeste also restored an autosave but showed no diff.

## Sources

- User overrides, `--load-pack`, `--pack-variant`, `--ap-*`: PopTracker v0.35.4
  `README.md` ("User Overrides"), `doc/commandline.txt`.
- Override lookup for `require`/`LoadScript`: `src/luasandbox/require.h:42`,
  `src/core/scripthost.cpp:188`, `src/core/pack.cpp:220-243`.
- `.LUA` before `.lua` in `require`: `src/luasandbox/require.h`; case-insensitive zip
  lookup: `src/core/zip.cpp` (`mz_zip_reader_locate_file_v2`, flags 0).
- `"*"` watch (since 0.25.5) and `AddOnFrameHandler` (since 0.25.9): `doc/PACKS.md`.
