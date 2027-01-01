# v2 design: apworld logic, new screens, notifications in the app

Decided 2026-12-30, after the proof of concept (M0–M5). This is the spec for M6, M7 and M8 of the
[roadmap](../ROADMAP.md). All three are built.

## Why
- PopTracker packs caused large bugs and slowness, and many games have no pack.
- The white theme is hard on the eyes next to a game.
- Notifications belong in the app, chat should always be in view, and the keyboard should be enough.

## Decided
| Topic | Decision |
|---|---|
| Logic | The game's own apworld, run by the **user's installed Archipelago** through the Universal Tracker apworld. Neither is bundled |
| PopTracker | Removed: no packs, maps, item images or manual clicks |
| Game page | Checks grouped by apworld region. The same page for every game |
| No logic available | Checks, items, hints and chat still work, and the page says why there is no logic and what to do |
| Goal | "In logic" comes from the apworld's completion rule, for every game. The goal picker goes. The apworld has no name for the goal, so none is shown |
| Theme | Dark only. No white background, at start-up included |
| Window | Designed for a full window on a second screen; still usable at 900×600 |
| Chat | Visible on every page of a connected room. On a game page it shows that slot's lines plus player messages, with a switch to the whole room, and sends as that slot |
| Notifications | Pop-ups and a history inside the app. System notifications only when switched on (off by default) |
| Navigation | Alt+Left / Alt+Right go back and forward like a browser, with two buttons in the top bar |

## Apworld logic (M6)

```
AP server ──► slot connection (Rust, as today)
                  │ slot data, items, location ids
                  ▼
              helper.rs ──JSON lines──► Archipelago launcher, "Amethyst Helper"
                  ▲                        └─ Universal Tracker core + installed apworlds
                  └── in-logic ids, goal in logic, region of each check
```

### The helper
- **One process for all your slots**, started through the installed Archipelago launcher with no window. It runs
  while a room is connected.
- **It is one small file**, `amethyst_helper.apworld`, embedded in Amethyst. Archipelago only loads it from its own
  worlds folder, so Settings has a "Set up" button that says so and copies it there. Nothing is written before that
  click. An older copy is replaced the same way.
- **Worlds folder:** `custom_worlds` next to a writable install (always the case on Windows), else `worlds` in the
  user data folder (`$XDG_DATA_HOME/Archipelago`, the AppImage case).
- **Universal Tracker** (`tracker.apworld`) must be installed by the user. We found no licence file in it, so it is
  never shipped. Settings says when it is missing.
- **It cannot outlive Amethyst:** when Amethyst exits, it kills the helper's processes at once. If Amethyst itself is
  killed, only the end of stdin is left: a thread in the helper reads it and ends the process, even when a game's
  Python code is looping, but not during one long native call, nor before the launcher has started the helper.
- **All calls to Universal Tracker are in the helper file.** Its internals can change; a failure gives "no logic"
  with a reason, never a crash.

### Protocol
One JSON object per line. Lines that aren't JSON are ignored: Archipelago logs on stdout before the helper starts.

| Direction | Message |
|---|---|
| to the helper | `load {slot, game, number, name, team, slot_data, yaml_dir, yaml?}` |
| | `update {slot, rev, items, locations}` |
| from the helper | `hello {versions}` |
| | `loaded {slot, world_version, regions, yaml_digest, restores_options}` |
| | `logic {slot, rev, in_logic, goal}` |
| | `failed {slot, why, detail?}` |

- `why` is one of `no_apworld`, `needs_yaml`, `bad_yaml`, `disabled` (the world's author opted out), `generator`, `crash`.
  Amethyst adds its own: `no_archipelago`, `not_set_up`, `no_tracker`, `no_start`, `timeout`, `stopped`.
- `rev` maps an answer to the connection and item count it saw. It replaces `Seen` in the "caught up" rule of the
  notifications.
- `world_version` is the apworld's version, then `+` and a short digest of its file if it has one: many apworlds say no
  version.
- Only the latest state is sent: while an update runs, newer states of the same slot replace each other. A slot gives
  one state per server frame, however many packets are in it.
- No answer within 30 s restarts the helper and marks the slot being computed as failed, so it can't stop the others
  again. So does a second crash on the same slot. When the helper has to be restarted a fourth time in 5 minutes, every
  slot shows that logic has stopped, with a Retry button. The restarts for a slot marked as failed don't count: there
  is a limited number of them, since that slot isn't tried again until the user acts.

### YAML files
- Some worlds can't be rebuilt from slot data alone (no `ut_can_gen_without_yaml`): Emerald and Mystery Dungeon
  Explorers of Sky among the tested ones.
- Amethyst looks in the Archipelago `Players` folder for a document whose `name` and `game` match the slot, else
  asks for the file. A wrong name or game is refused with the reason.
- A YAML may be someone else's, so one that is nested over 100 levels deep, or whose aliases stand for too much data, is
  `unreadable`. A name with a format (`{number:>9}`) or over 100 characters matches no slot.
- The file is copied alone into Amethyst's own folder and passed as `player_folder_override`, because the tracker
  generates every YAML it finds. (`run_generator(None, path)` does not work for this.)
- The copy is made at the first find and kept for that slot and room: editing the original later changes nothing.
  "Choose another YAML" replaces it; a refused file (`wrong_name`, `wrong_game`, `unreadable`, `too_large`, `several`,
  `not_saved`) leaves it as it was.

### In the code
- `helper.rs` owns the process and gives each slot's report: loading, ready (in-logic ids, goal, regions) or failed
  with a reason. `logic.rs` is the only seam between a slot's connection and it. `notify.rs` and `last_seen.rs` keep
  their structure; a pack's identity becomes `LogicId`: the Archipelago and tracker versions, the
  `world_version` above and the YAML's digest.
- A changed version adopts the new logic silently, like a changed pack today. So does the first launch after the
  update.
- The recorded sessions (`*.jsonl`, `datapackage.json`) stay as helper fixtures. PopTracker's expected files, dumps
  and tools are gone, and [fixtures.md](fixtures.md) replaces their three pages.
- **Tests:** a fake helper (a small script) covers protocol, restarts and hangs in every run. The real one runs only
  with `AMETHYST_ARCHIPELAGO` set, always with scratch `HOME` and `XDG_*` folders.
- The child process gets a clean environment (`LD_LIBRARY_PATH`, `APPDIR` and similar removed). An AppImage
  that can't mount itself (no FUSE) gives `no_start` with its message. `--appimage-extract-and-run` is no way out: the
  launcher then ignores the installed apworlds, and each start leaves 349 MB in the temp folder.
- On Windows the normal launcher is built without a console; use the console launcher shipped beside it
  (`…LauncherDebug.exe`).

### Measured before deciding
Archipelago 0.6.8 on Linux, unpacked copy, scratch folders, no server.

| Test | Result |
|---|---|
| Platinum and Celeste against PopTracker, 3 recorded points | Same in-logic sets |
| Emerald against PopTracker | Differs: the apworld looks at items only, the pack also waits for story events, so some checks show earlier |
| One process, three games, interleaved | Same as separate runs at all 9 points: Emerald 79 / 423 / 568, Platinum 33 / 34 / 34, Celeste 29 / 29 / 51 (start / mid / near goal) |
| Start and memory | About 5 s once, about 266 MB with three games |
| One update | 1 to 13 ms |
| End of input | Process gone in 0.7 s |
| Goal in logic | False at the 9 points, true with enough of every item, for all three games |
| 8 games, one after the other | All load, and every check has a region |
| Regions | 95 to 705 per game, but 6 for Explorers of Sky's 2,860 checks |

Starting through the AppImage file and a local room were checked later, see [m6-report.md](m6-report.md). **Not tested:** a
live room, Windows.

## Screens (M7)
Mockups were drawn for 12 screens and are kept outside this public repo, in `tasks/v2-rework/mockups/`.

**On every page of a connected room**
- **Sidebar:** the room (opens Rooms), Room overview, Hints with its count, then your games with their in-logic
  count or "Stuck" / "No logic" and a small progress bar, and Settings at the bottom. Each entry shows its shortcut.
- **Top bar:** back, forward, the "Go to a game, check, item or player" box, and the bell with its unread count.
- **Chat** on the right, with the name it sends as. The room's, or the game's on its page.
- With no room connected there are no games and no chat.
- **Below 1360 px wide** (the default window included) the sidebar is a narrow strip: short game names with their
  count, the full name on hover or focus. The chat is always visible.
- **Going back never connects a room:** its page says that it isn't connected and has a Connect button.

| Screen | Content |
|---|---|
| Room overview | Your games: checks done, in logic, hints, last item received; connection and goal only when there is something to say. Then the other players: checks done, status, last item sent. Sort and filters as before |
| Game page | Progress bar (done, in logic, out of logic), goal in or out of logic, Request a hint, mute bell. Checks by region with In logic / All left / Done and a filter; items received; hints. "In logic" lists only the regions with something in logic. Item times are not kept after a restart |
| Game page without logic | The reason and its action ("Choose the YAML"), then a flat list of checks |
| Hints | What you need, then what others need from you. Request form with points and cost. Filters by game and To find / Found / All |
| Notification center | Panel from the bell, see M8 |
| Go to anything | Ctrl+K: games, checks, items, pages, actions |
| Keyboard shortcuts | List opened with `?` |
| Settings | Logic (Archipelago, the helper, Universal Tracker, and the apworld and YAML folders with their file counts; Archipelago decides where these two are), notifications, language, shortcuts |
| Rooms, Edit a room | Same features as before. Save checks a changed server or password first. A saved password never goes to another host |
| Add a room | Two steps with no sidebar. After "Add room" the page stays and shows each game's logic as it loads: the server gives what it needs only to a real connection. A room link that can't be read stops both forms |

**Look**
- Background `#221C33`, sidebar `#1B1629`, panels `#2B2440`, raised `#3A3056`, lines `#463B66`; text `#F1EDFA`,
  secondary text `#B8AED1`; accent `#C3A4FF`, done `#8C66DB`, in logic `#74E3B4`, warning `#FFC46B`.
- Headings in Geologica, text in Atkinson Hyperlegible Next, both served locally (the content policy is unchanged).
- The slanted progress bar looks the same everywhere. Text contrast is at least 4.5:1.

**Shortcuts**

| Keys | Action |
|---|---|
| Alt+Left, Alt+Right | Back, forward |
| Ctrl+K | Go to anything |
| Alt+0, Alt+1 to Alt+8 | Room overview, your games in sidebar order |
| Alt+H, Ctrl+, | Hints, Settings |
| Alt+N, Alt+C | Notifications, write in the chat |
| Alt+R, `/` | On a game: request a hint, filter checks |
| Esc, `?` | Close or leave a field, list of shortcuts |

- One table in the code drives both the keys and the list.
- Alt+digit reads the physical key, so it works on AZERTY. `/` and `?` do nothing while typing.
- Alt+Left cancels the web view's own handling, so it never goes back two pages.

## Chat and notifications (M8)
- **Answers to commands.** The server answers a command only on the connection that sent it, and skips connections
  tagged `NoText`, so all your slots receive text. Private answers, hints and items are taken from each slot; lines
  sent to everyone from the chat slot, or your next connected one while it is down. Equal lines within 2 s are one.
  The server's greeting comes from the chat slot only.
- **Size:** the last 2,000 lines are kept. A line has at most 200 parts and 10,000 characters.
- **Chat on a game page:** lines that involve the slot (items sent or received, hints, answers) plus player
  messages and the server's. Joins and departures show in the room chat only. "Whole room" shows everything; you still
  send as the game you are on. A half-typed message survives a page change and goes out as the game you are on then.
- **History:** the last 200 notifications per room, saved in the config folder with their slot and read state.
  Entries are plain text and stay in the language they were written in. A damaged file loses only the history.
- **Read** means acted on: opened from the panel or its pop-up, its pop-up closed, or "Mark all as read". One that
  times out stays unread. A goal opens the overview, the others their game.
- **Pop-ups:** at most 3, for 8 s, in the corner of the page and never over the chat. They wait while the pointer or the
  focus is on one, never take the focus, and are announced to screen readers. None shows while the panel is open or
  the window is hidden. A switch in Settings turns them off.
- **A password left in the keyring** after a delete or "Remove" gives an entry without a room, which stays once the room is
  gone. Its pop-up stays until closed and doesn't count in the 3.
- **Wording:** the title is the game's name, or says that it is no longer stuck or who reached their goal. A hint says
  where the item is only when it is in your world.
- **System notifications** are a switch, off by default, also for existing settings files. The M5 rules (what counts
  as new, batching, mutes, launch summary) don't change.

## Risks
| Risk | Impact | Mitigation |
|---|---|---|
| The AppImage doesn't start from Amethyst (no FUSE, inherited environment) | No logic | First task of M6; clean environment, and the cause is shown |
| Universal Tracker changes its internals | Logic breaks after an update | One file to fix; each slot's logic records the tracker's version |
| A YAML with random options gives other options than the seed's | Wrong checks for that game | Compare with the local server; warn when a world doesn't restore its options from slot data |
| Hundreds of regions | Slow page | Render rows only for open regions |
| Helper on Windows | No logic there | Console launcher; verified with M9's installer |

## Left out
Maps, compact window, updating apworlds from Amethyst, sequence-break and glitched logic.
