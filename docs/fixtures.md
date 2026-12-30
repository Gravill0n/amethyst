# Recorded sessions

`src-tauri/tests/fixtures/<game>/` holds what a real Archipelago 0.6.8 server sent to a tracker, for Celeste (Open
World), Pokémon Emerald and Pokémon Platinum:

| File | Content |
|---|---|
| `start.jsonl`, `mid.jsonl`, `near_goal.jsonl` | The server's messages at three points of a game, one websocket frame per line, without the data packages |
| `datapackage.json` | The item and location names of that game only |

`tests/recorded_sessions.rs` replays them in every run. `tests/real_helper.rs` gives them to the real Archipelago and
compares the in-logic counts with those in [v2-design.md](v2-design.md#measured-before-deciding).

## What must never be in them
- A password. Only what the server sends is recorded, never what Amethyst sends; still, record without one.
- What another player has or where an item is: hints, chat, scouted locations, anything from the spoiler log.
- YAML files, and slot names other than the nine already there.

`tests/recorded_sessions.rs` checks the commands, the hints and the names.

## Record a point
Never use a live room or the original multiworld file: work on a copy, with saving off.

```sh
mkdir -p ~/.cache/amethyst-fixtures && cp <multiworld>.archipelago ~/.cache/amethyst-fixtures/
~/Applications/Archipelago_0.6.8_linux-x86_64.AppImage --executable=ArchipelagoServer \
  --host localhost --port 38281 --disable_save ~/.cache/amethyst-fixtures/<multiworld>.archipelago
```

Wait for `server listening on 127.0.0.1:38281`. Then, in `src-tauri/`:

```sh
cargo run --bin amethyst-dev -- connect --server localhost:38281 --slot <slot> \
  --record tests/fixtures/<game>/<point>.jsonl
```

This also writes `datapackage.json` in the same folder. It connects as a tracker, so a running game client stays
connected.

- Go from `start` to `mid` to `near_goal` in one server session: with `--disable_save`, a restart goes back to
  `start`. Restart it between two games, so that one's checks send nothing to the other.
- Move forward with `/send <slot> <item>` and `/send_location <slot> <location>` in the server's console. Take the
  names from `datapackage.json`, not from the spoiler log. The console prints where each item goes: don't keep its
  output.
- Then update the counts in `tests/recorded_sessions.rs` and `tests/real_helper.rs`.

The recorded files also have `Retrieved` messages: the tracker of that time asked for them, and nothing reads them now.
The commands sent for each point are in the git history, in `docs/m0-fixtures.md` and `docs/m2-fixtures.md`.

## Run the real helper tests
They need Linux, Archipelago with Universal Tracker and the three games' apworlds installed, and the YAML of the
recorded Emerald slot in Archipelago's `Players` folder. In `src-tauri/`:

```sh
AMETHYST_ARCHIPELAGO=~/Applications/Archipelago_0.6.8_linux-x86_64.AppImage \
  cargo test --test real_helper -- --ignored --nocapture --test-threads=1
```

- An AppImage needs FUSE to start. Without it (in a sandbox, for example), give the `ArchipelagoLauncher` of an
  unpacked copy instead.
- The tests only read the installed Archipelago: they copy what they need into scratch folders under `target/tmp`,
  which hold everything Archipelago writes and are removed at the end.
