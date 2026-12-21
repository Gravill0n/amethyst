# M1 report: multi-slot core + overview window

Branch `feat/m1-multi-slot-core`, 2026-12-20. Verified against a live archipelago.gg
room (9 player slots, 9 games, 10,748 locations). Host, password and slot names are
left out on purpose.

## Summary: Done when is met

- **Stays connected:** the real app (debug build) stayed connected for 60 min
  (20:46 → 21:47). That includes one relaunch, which auto-connected the active room,
  and one forced network drop of about 30 s. After the drop every slot reconnected
  on its own ("Reconnecting in …", then Connected), with no user action.
- **Counts match the web tracker:** checked at connect time, after the reconnect and
  at the end of the session. Every slot's checks done/total and goal status equalled
  the room's web tracker each time.
  - One slot made progress during the session (260 → 291 checks). The app showed the
    new count live, the same value as the web tracker.

## Live session log

| Time | Event | App | Web tracker |
|---|---|---|---|
| 20:45 | Baseline, app not connected | — | 9 slots Disconnected, 3,793/10,748, 0/9 goal |
| 20:46 | Room added (keyring), your slots ticked | table opens, counts match | all 9 slots "Connected" |
| 20:48 | Quit + relaunch | active room auto-connects | unchanged |
| ~20:58 | Network off ~30 s, then on | rows Reconnecting → Connected | briefly "Disconnected" (see below) |
| 21:01 | After the drop | 9 TCP connections established | all Connected, counts identical |
| 21:47 | 60 min mark | 9 connections, one slot 291/2,860 | same, 3,824/10,748, 0/9 goal |

## Connection measurement

From `amethyst-dev overview` against the same live room (status-only connections,
wss, run while the app was also connected):

| Run | Slots | Connected | Refused | Handshake p50 | Handshake max | Reconnects |
|---|---|---|---|---|---|---|
| 20:49, 60 s | 9 | 9 | 0 | 310 ms | 459 ms | 0 |
| 21:47, 12 s | 9 | 9 | 0 | 346 ms | 506 ms | 0 |

Earlier local check (archipelago 0.6.8 server, same multiworld): 9/9 connected,
p50 61 ms, max 71 ms. No throttling or server-side drops were seen on
archipelago.gg with 18 simultaneous connections (app + dev tool). Rooms of 50+ slots
are still unmeasured; the 4-handshake cap keeps start-up to roughly
`slots / 4 × ~0.35 s`.

## Behaviour worth knowing

- **The web tracker shows your room as "Connected" while Amethyst runs.** Every slot
  has a Tracker-tagged connection, and the server records a connected client per
  slot. This is a direct consequence of "one connection per slot" and does not
  kick the game client.
- **The web tracker lags.** Right after the network drop it showed every slot as
  Disconnected for about a minute while the app's new connections were already up.
  The page refreshes on its own schedule; this is not an app state.
- **Goal status** comes from `_read_client_status_{team}_{slot}`, read and watched by
  your full connections only. Status-only connections send nothing after `Connect`.
- **Room passwords** live in the OS keyring (Secret Service on Linux), never in
  `rooms.json`. With no keyring available, a room can still be saved without a
  password.

## Gaps closed from M0

- Transport: async (tokio) and wss (rustls) are in place (`ap/net.rs`); the sync
  `ap/ws.rs` stays for `amethyst-dev`'s M0 commands.

## Not covered

- Windows: not built or run yet (keyring backend `windows-native` is configured).
- Rooms with 50+ slots: not measured on archipelago.gg.
- In-game check → row update within 2 s against a local server: not timed
  separately; the live session showed in-session progress arriving in the table.

## Phase 7: chat, web tracker rows, room editing

2026-12-21, same live archipelago.gg room (9 slots, 8 of them yours), edited in the
real app (debug build) to follow its room page.

### Live check

| Time | Event | App | Web tracker |
|---|---|---|---|
| 12:16 | Room edited: room page URL pasted, port filled, saved | 8 TCP connections (one per ticked slot), the other player's row marked "Web tracker" | 3,824/10,748, every row equal |
| 12:16 | Chat panel | lines arrive live; "Last item sent" updates | — |
| 17:02 | ~4 h 45 min later, no restart | still 8 connections; one slot 291 → 331 | 3,864/10,748, every row equal |

- **Connections:** a hosted room opens connections for your slots only. The other
  players' checks come from `/api/tracker/<id>` every 30 s (60 s after an error); totals
  from `/api/static_tracker/<id>` once per start.
- **Goal status** still comes from data storage through your connections; the API's
  `player_status` is not used.
- **No network drop** was forced this time; M1 already covers reconnection.

### Chat send, against a local server

Run on a local archipelago 0.6.8 server (a scratch copy of the same multiworld,
`--disable_save`, 127.0.0.1), never on the live room. The opt-in test
`room::tests::local_say_and_hint_round_trip` does it by hand:

- the chat slot connects with `["Tracker"]`; every other connection keeps
  `["Tracker","NoText"]`, so each broadcast arrives once;
- a sent message comes back as a `Chat` line, and `!hint` gets a `CommandResult` reply;
- a self-hosted room still opens one connection per slot.

### Behaviour worth knowing

- **The chat starts empty.** The server keeps no text backlog, so lines (and "Last item
  sent") only cover the time since the app connected.
- **Web tracker rows lag** by about a minute (the WebHost refresh plus the 30 s poll).
  After 3 failed polls a banner says so and rows keep their last values.
- **Port refresh:** a room page URL lets the app re-read the room's port. It does so on
  activation and when every connection has failed 3 reconnects in a row, at most once
  per 60 s, then saves the new port, reconnects and shows "Port changed" until dismissed.
  The edit screen also has a manual "Refresh port" button.
- **Editing a room:** the saved password is never shown. Leaving the field empty keeps
  it, typing replaces it (keyring first, then `rooms.json`, old secret restored if the
  write fails), and "Remove saved password" deletes it. A new server or password needs
  a re-check, and a server running a different seed is refused.
- **Websocket compression:** MultiServer 0.6.8 warns that clients without
  permessage-deflate "may stop working in the future". Amethyst does not negotiate it
  yet; noted as a follow-up in the roadmap.

### Not covered

- A real port change on archipelago.gg (the room did not restart during the session):
  the automatic refresh is covered by tests with mock HTTP and AP servers only.
- Keyring with a real password: the live room has none.

## Review

A code, test and security review of the whole branch ran after Phase 7. Fixed:

- **Security:** connect attempts time out after 15 s; password rooms never fall back
  to cleartext `ws`; websocket messages and web tracker bodies are size-capped; the web
  tracker base must be an https origin; a probe only reuses the saved password on the
  saved host; only requested data packages with the advertised checksum are cached;
  password-holding structs redact their `Debug` output.
- **Correctness:** commands that touch the keyring or `rooms.json` run on the blocking
  pool, not the UI thread; a server with another seed is refused before `Connect` (a
  reused archipelago.gg port can no longer show another room's data); the port refresh
  compares the room page with the running server; the chat stays in order across room
  restarts; a failed save no longer leads to a duplicate room.
- **Tests:** waits are bounded, temp dirs are unique per test, the e2e suite ticks the
  mock on demand and runs on its own port.

Left as follow-ups: a shared JSON golden file for Rust ↔ zod shapes, a Tauri command
test harness, and websocket compression.
