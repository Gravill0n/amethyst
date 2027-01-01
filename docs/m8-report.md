# M8 report: chat and notifications in the app

Branch `feat/m8-chat-and-notifications`, 2027-01-01. Checked on Linux in the real debug app, with scratch folders, on a
scratch copy of the multiworld on a local Archipelago 0.6.8 server (`--disable_save`, 127.0.0.1) with the real helper
(Universal Tracker 0.3.10), and in Chromium on simulated data (Playwright). System notifications were counted with
`dbus-monitor`. 6 of the 8 games had logic: no YAML was given for the other two.

## Summary: Done when is met

| Done when | Result |
|---|---|
| A line sent to everyone shows once | Yes, with 8 of your games connected, also while the chat slot is cut off and after a server restart |
| `!hint` from a game page spends that slot's points and shows its answer | Yes: 300 to 183 points for a hint at 117; the chat slot's points didn't move |
| The game's chat shows only its lines and player messages | Yes: the chat slot's private answer was not on the other game's page. The server's own messages show too |
| A release gives one notification per slot, none from the system | A game of 2,860 checks: 5 games got new checks, 5 notifications, 0 from the system |
| With the switch on, the system shows them too | The next release: 4 notifications, the same 4 from the system |
| The history and its read state survive a restart | 17 entries, 16 unread, before and after; nothing announced again; the switch stayed on |
| A damaged history file loses nothing else | Rooms and settings byte for byte the same, no error shown, the next notification is saved |

## Also seen in the real app
- **Greeting:** once at start, and once after a server restart where the chat slot came back 6 s after the others.
- **A command you send** shows before its answer.
- **Chat slot cut for 14 s:** a line to everyone sent meanwhile arrived, once; sending was off for that slot only.
- **Window minimised:** notifications are kept, and shown by the system.
- **A release whose items open no check** gives no notification, as it should.
- Hint, new checks and goal reached follow the new wording. "No longer stuck" and "goal in logic" didn't occur.

## Differences from the mockups
- The pop-ups are dark; the mockup's are nearly white.
- The unread count is on the bell's corner, not beside it. The panel has an Esc button.
- "Earlier" instead of "Earlier today", since entries can be days old.
- "Pop-ups in the app" also has its switch in Settings.
- At 900×600 the Ctrl+K box loses its icon.

## After the review
Three reviews (code, tests, security) found nothing critical. Fixed since:
- **A chat line had no size limit:** a hostile server could fill the memory with one.
- The greeting could show once per slot after a server restart.
- The system switch was read from the disk on the task that keeps the notifier's clock.
- The commands' own bodies, and the names and arguments shared by Rust and the page, had no test.

## Known limits
- A release of more than 2,000 lines pushes older lines out of every chat.
- If the connection that reads the lines to everyone dies without closing, they are lost until it is noticed: 90 s at most.
- The server's "no compression" warning has no type, so it can show more than once after a server restart.
- Entries stay in the language they were written in.
- **A password left behind by "Remove":** deleting the room later doesn't try again and doesn't say so.
- Adding a room whose save fails, and whose password then can't be removed from the keyring, doesn't say so.
- Until closed, a keyring pop-up covers "Delete room" on a small window.

## Suggestions not applied
- Each row of an open panel renders again at every live update. Not measured.
- More tests: deleting the connected room with pop-ups on screen, a room switch while entries are being marked, long names
  inside sentences, the panel's French texts, pop-ups behind another dialog.

## Not checked: for a person
- A live room, and one with a password. A real locked keyring: only simulated.
- What shows when a minimised window comes back, and pop-ups after a click on "Close" with the mouse.
- A screen reader. After a delete, the keyring pop-up arrives while the dialog is still open and may not be read out.
- Windows, which is for M9.
