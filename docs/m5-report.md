# M5 report: notifications

Branch `feat/m5-notifications`, 2026-12-30. Checked with the real app on Linux (COSMIC)
against a scratch copy of the multiworld on a local Archipelago 0.6.8 server
(`--disable_save`, 127.0.0.1), with a scratch config folder. Item and location names, the
other player's name and every other spoiler are left out on purpose.

## Summary: Done when is met on the local server

All five triggers, the batching, the mutes and the launch summary gave the expected number
of toasts. The check found one bug, fixed on this branch (see below).

Toasts were counted on the session bus: calls to `org.freedesktop.Notifications.Notify`
made by the app. Four slots were yours: Gravi_Emerald, Gravi_Plat, Gravi_Celeste and
Gravi_FireRed. Server events came from the server console, and goals from a small client.

## Counts

| Event | Expected | Seen |
|---|---|---|
| First run of a room | 0 | 0 |
| 5 items at once for one slot | 1, items and new checks counted | 1 |
| 1 item that opens checks | 1, with the item's name | 1 |
| Items 4 s apart, on the final build | 2 toasts at least 10 s apart | 2 |
| 1 item that opens nothing (2 tries) | 0 | 0 |
| New hint | 1 | 1 |
| Hint for an item already found | 0 | 0 |
| Another player reaches their goal, with a release | "Goal reached", and at most 1 per slot of yours | 1, and 1 for each of 3 slots |
| A release that opens nothing for you | "Goal reached" only | 1 |
| Goal comes into logic, with new checks | 1 toast with both lines | 1 (Platinum) |
| Goal comes into logic from in-game progress, no item | 1 toast | 1 (Emerald) |
| A slot becomes stuck | 0 | 0 |
| The stuck slot gets its items | 1, "No longer stuck" and the new checks | 1 |
| Restart, nothing changed | 0 | 0 |
| Items, a hint and a goal while the app was closed | 1 "since last time" per changed slot, 1 for the goal | 3 and 1; the unchanged slot had none |
| Connection cut, nothing changed | 0 | 0 |
| Connection cut, items that open nothing | 0 | 0 |
| Connection cut, items that open checks | 1, normal title | 1 |
| "New hints" off, then a hint | 0 | 0 |
| A slot silenced, then items that open 65 checks | 0 | 0 |
| Another slot meanwhile | 1 | 1 |
| Both turned on again, restart | 0 | 0 |
| French: a goal while closed, a goal live | 1 each | 1 each |

- For the start after changes, the new checks announced for each slot (13, 7, 1 and none)
  equal the difference between the saved states before and after.
- The mutes were set in the scratch config files, because the Tauri window can't be driven
  from the agent. The two UI sections that write them were checked with the mock.
- The connection was cut by stopping a relay between the app and the server.
- The stuck slot was emptied with `/send_location` on each of its locations in logic.
- Emerald's in-game progress was the recorded story flags, written to the server's data
  storage.
- The saved state (`last_seen/<room id>.json`) holds no password, token or address.

## Bug found: a goal that is already checked

When another player collects, the server checks the locations in your world that hold
their items, and your goal's location can be one of them. The pack then shows it as
cleared, so "Goal in logic" never fired. The goal now uses the level its access rules give,
checked or not. Seen live before the fix (no toast) and after it (one toast) for Celeste
and Emerald.

A state saved before the fix can announce such a goal once more at the next start.

## Not checked

- **By a person, in the real app:** the header's Notifications panel and the slot page's
  Notifications section, and how a toast looks. Names with `<`, `>` or `&` are escaped and
  tested, but nobody has looked at such a toast.
- **By tests only:** no toast after a manual click, a reset or a pack change.
- **Windows:** toasts need an installed app there, so this waits for M6's installer.

## Behaviour worth knowing

- **Timing.** A toast waits for 2 s without changes, 10 s at most. After a reconnect the
  logic waits for its 2 s of quiet, however long the replay takes. Two toasts of one slot,
  or two for goals, are at least 10 s apart, except after a manual click.
- **Launch summary.** It also runs after a room switch, a room edit and a port refresh. A
  slot waits up to 60 s for its hints and its pack, and what comes later has its own toast.
- **When it stays silent on purpose.** A pack with another variant or version, or other
  manual pins, silences the slot's logic lines for that start. So does a saved state from
  another seed, or one that can't be read.
- **Closing the app.** Silent changes are saved every 30 s at most, so the next toast's item
  count can include an item received just before closing.
- **Unmuting a disconnected slot.** Checks that come in before it reconnects may not be
  announced, and hints made meanwhile may be.
- **Goals the app knows.** Emerald (champion and Norman goals), Platinum, and Celeste (The
  Summit A with a locked goal area). For any other goal or game, pick the location on the
  slot page.
