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
