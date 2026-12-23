# M4 report: cross-slot views

Branch `feat/m4-cross-slot-views`, 2026-12-23. Checked against a scratch copy of the
multiworld on a local Archipelago 0.6.8 server (`--disable_save`, 127.0.0.1,
`--hint_cost 10 --location_check_points 200`). Item and location names, the other
player's name and every other spoiler are left out on purpose.

## Summary: Done when is partly met

- **Met on the local server, at the data level.** Both opt-in tests below read the same
  `Overview` and `SlotStatus` data the UI renders:
  - the hint list of each of your 8 slots equals the server's own `!hint` listing,
    in both directions and with the same found state;
  - an item hint and a location hint, requested from a slot that is not the chat slot,
    each spent exactly the cost shown and then appeared in that slot's hints.
- **Not checked by a person yet: the real app.** The Tauri window can't be driven from
  the agent (its webview needs Tauri IPC), so nobody has clicked through it against this
  server yet. The UI side (stuck badge, in-logic filter and sort, hints page, filters,
  both request forms) is covered by the mock e2e suite and the T5–T10 browser checks only.
- **Stuck was not seen live.** All 8 slots had checks in logic, so none was stuck (see
  below for how the rule is covered).
- **Pending: the live room.** The read-only comparison with the WebHost tracker has not
  been done yet. Steps are listed at the end.

## Hints vs the server's `!hint` listing

How it was set up, from the server console only:

- `/send_location` three times on Gravi_Plat, which gave it 600 points;
- `/hint` and `/hint_location` admin hints (free) across several slots. One was a hint
  for the other player whose item copies sit in 5 of your worlds;
- one more `/send_location` on each of two hinted locations, so that one hint for you
  and one against you are found.

How it was compared: `room::tests::local_hints_match_the_servers_listing` (opt-in,
`#[ignore]`) runs your 8 slots with their auto-picked packs. Then, for each slot in
turn, it starts a second runner with that slot as the chat slot (`["Tracker"]`, no
`NoText`). That runner sends a bare `!hint`, which is free and lists the slot's hints as
`Hint` lines. The listing's (receiver, item, finder, location, found) set must equal the
slot's rows in `Overview.hints`. It did for every slot.

| Slot | Hints | For you | Against you | Found | Server `!hint` | Points | Cost | In logic | Stuck |
|---|---|---|---|---|---|---|---|---|---|
| Gravi_Black | 2 | 0 | 2 | 0 | same | 0 | 61 | 24 | no |
| Gravi_Black2 | 0 | 0 | 0 | 0 | same | 0 | 92 | 35 | no |
| Gravi_Celeste | 2 | 0 | 2 | 0 | same | 0 | 69 | 29 | no |
| Gravi_Emerald | 2 | 2 | 1 | 0 | same | 0 | 95 | 59 | no |
| Gravi_FireRed | 1 | 0 | 1 | 0 | same | 0 | 117 | 11 | no |
| Gravi_HG | 4 | 2 | 2 | 0 | same | 0 | 111 | no pack | no |
| Gravi_Plat | 5 | 2 | 4 | 1 | same | 358 | 121 | 33 | no |
| Gravi_Sky | 5 | 0 | 5 | 1 | same | 200 | 286 | 47 | no |

- A hint where your slot both finds and receives the item counts in both directions, so
  For + Against can be more than Hints.
- The overview holds **17** rows in total: hints between two of your slots appear once
  (21 per-slot rows, 4 of them shared).
- The cost shown matched the server for both slots it could be checked on. Gravi_Plat's
  two requests each spent 121. For Gravi_Emerald, the chat slot's `!hint` answered "A hint
  costs 95 points".

## Hint requests from a non-chat slot

`room::tests::local_say_and_hint_round_trip` (opt-in, from T3) used Gravi_Emerald as the
chat slot and Gravi_Plat (`["Tracker","NoText"]`) as the requester:

| Request | Points before | Cost shown | Points after | In Gravi_Plat's hints |
|---|---|---|---|---|
| `!hint <item>` (an item for Gravi_Plat, unfound) | 600 | 121 | 479 | yes, for you |
| `!hint_location <location>` (a location in Gravi_Plat's world) | 479 | 121 | 358 | yes, against you |

The server log shows each command once, on Gravi_Plat's connection. No "can't afford" or
"previously used" reply came back.

## Stuck and the overview filter

- No slot had 0 checks in logic on this server state, so `stuck` was false for all 8,
  as it should be. The rule itself is covered by:
  - `room::tests::stuck_is_a_ready_pack_with_nothing_in_logic_and_work_left` (the table
    of cases: Ready 0, goal done, nothing left, NoPack, Loading, Failed, others' slots);
  - `room::tests::snapshot_carries_your_hints_once_points_cost_and_stuck`;
  - `e2e/overview.spec.ts`, which covers the badge, the summary count, and the
    All / With checks in logic / Stuck filter with the sort and a reload.
- Gravi_HG ran without a pack, so it showed "no pack" and was never stuck, as the rule
  says.

## Pending

- **Human pass in the real app** (`pnpm tauri dev`) against the same local setup:
  1. the hints page lists the counts above and the slot, direction and state filters
     work;
  2. an item and a location request from the hints page, on a non-chat slot, lower the
     points shown by the cost shown;
  3. the overview filter and sort work.
- **Live room, read-only.** This was not done from the agent. Reading hints needs `Get`
  and `SetNotify` on a full connection (more than a bare `Connect`), and the room
  password sits in the keyring. Steps for the user:
  1. Open the WebHost tracker page of the room and note the hint table: the number of
     rows per finder and per receiver for your slots, and how many are found.
  2. Start the app as usual. Do not send anything from the hints page or the chat.
  3. Open Hints, set State to All, and compare: All slots first, then each of your
     slots with For and Against.
  4. Record the counts here. Rows only differ if a hint changed in between: the web
     tracker lags by about a minute.

## Behaviour worth knowing

- **Hints come from data storage** (`_read_hints_{team}_{slot}`, read by your full
  connections). The list is complete from the moment the app connects, unlike the chat,
  which starts empty.
- **A request's text reply is lost** on `NoText` connections ("you can't afford it",
  "unknown name"). Rust checks the slot, the exact name and points ≥ cost before
  sending. A successful hint shows up as a new hint row and lower points.
- **Admin hints from the server console** (`/hint`) list every copy of an item. A player's
  `!hint` with hint costs on reveals one new copy per call.
