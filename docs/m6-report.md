# M6 report: apworld logic

Branch `feat/m6-apworld-logic`, 2026-12-30. Checked on Linux with the Archipelago 0.6.8 AppImage and Universal Tracker
0.3.9, on a scratch copy of the multiworld on a local server (`--disable_save`, 127.0.0.1), with scratch folders. Slot
names, passwords and spoiler content are left out on purpose.

## Summary: Done when is met

| Done when | Result |
|---|---|
| In-logic counts at the 9 recorded points | Equal to the spec: Emerald 79 / 423 / 568, Platinum 33 / 34 / 34, Celeste 29 / 29 / 51 |
| All 8 slots show logic | Yes, about 18 s after the start for all of them together |
| An item that opens checks updates the count and gives one notification | 6 items sent one by one: the 3 that opened checks gave one each, the other 3 none |
| Each missing piece has its reason, the others keep their logic | Yes for Archipelago, the tracker, an apworld and a YAML. One game says it differently: see below |
| A killed helper comes back | Within 4 s, without an extra notification |
| None is left after closing the app | Gone within 2 s after closing the window, SIGTERM and SIGKILL, also while it was loading |
| Nothing written before "Set up" | The 239 entries of the Archipelago folder are the same after a run |
| No false notification at the first launch after the update | None in 40 s, on saved files in M5's format changed to provoke one |
| No PopTracker code, Lua dependency or pack fixture | Gone. The word is left in the docs and in an option of Platinum's own slot data |

## The 8 slots
At the start of the game, by number:

| Slot | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 |
|---|---|---|---|---|---|---|---|---|
| In logic | 26 | 35 | 29 | 79 | 11 | 41 | 33 | 105 |
| Missing | 617 | 920 | 695 | 952 | 1178 | 1118 | 1218 | 2860 |

Slots 4 and 8 take their options from their YAML. For Emerald, 32 options are both in its YAML and in what the server
sends, and they agree (one is a preset's name on one side and its content on the other). 48 others are only in the YAML
and can't be compared.

**Goal in logic:** never true in these runs. The real-helper tests show it with enough of every item, for Emerald,
Platinum and Celeste.

## What differs from the plan
- **No fallback without FUSE.** `--appimage-extract-and-run` ignores the installed apworlds and leaves 349 MB behind at
  each start. The slots say that Archipelago couldn't start, and why.
- **The pages stay in place on an update.** They used to go back to the top at each event of the room.

## After the review
Three reviews (code, tests, security) found nothing critical. Fixed since the checks above: slots that crash or hang the
helper no longer stop the others; a replaced apworld without a version gives no false notification; one server frame
can't fill the memory (5.7 GB before, 75 MB now); a hostile YAML in `Players` is refused; Amethyst kills the helper when
it exits; a slot page can't stay on "Loading the logic…" in a quiet room.

The real app was checked again on the fixed code: the same counts for the 8 slots, one notification for each item that
opened checks and none for the others, none after a restart, and a killed helper comes back. Closing the window ends the
helper within 0.1 s, even one that is frozen.

## Known limits
- **An apworld that Archipelago also bundles:** without your newer copy, the older bundled one is used. The slot then
  says that its world couldn't be rebuilt and that the apworld's version can be the cause, not that it is missing.
- **A YAML with the right name and game whose world can't be built** still replaces the copy Amethyst had.
- **Deleting a room** leaves its YAML copies in the config folder, like the mute files.
- Archipelago leaves a small `tmp*cacert.pem` in the temp folder at each start.
- An older Amethyst can't read the mute of a slot file saved by this one.

## Not checked
- The buttons and dialogs in the real window: "Set up", "Choose Archipelago…", "Retry", "Choose the YAML", and each
  dialog cancelled. They are tested up to the native dialog.
- A live room.
- Windows: that code has never been compiled. It is for M9, with the installer.

## Run it again
[fixtures.md](fixtures.md) has the real-helper tests. `room::tests::local_slots_show_logic` says in its comment what it
needs.
