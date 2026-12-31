# M7 report: new screens

Branch `feat/m7-new-screens`, 2026-12-31. Checked on Linux: in Chromium on simulated data (Playwright), and in the real
debug app with an invented room, scratch folders and a server that doesn't answer.

## Summary: Done when

| Done when | Result |
|---|---|
| Every screen exists and matches its mockup at 1440×900 | Yes, compared side by side. The differences are listed below |
| Usable at 900×600, in English and French | Yes: 18 pages and dialogs in both languages, at 1440×900, 1280×800 and 900×600. Nothing cut off or dropped, no sideways scroll |
| No white at any time, start-up included | Yes in the real app with captures every 0.1 s: black for 0.9 s, then dark, the page at 1.5 s |
| Every shortcut but Alt+N works, on AZERTY too, and does nothing wrong while typing | Yes, with AZERTY key events. Not tried on a real AZERTY keyboard |
| Alt+Left goes back exactly one page in the real app | Yes: Overview, Hints, Settings, then back to Hints and to Overview |
| Every page can be reached and used with the keyboard alone | Yes: each stop has a visible focus, and closing a page or dialog never loses it |
| Nothing the old screens could do is lost, except packs and the goal pick | Yes, checked line by line. Manual clicks went with the packs in M6 |

## Differences from the mockups
- **Everywhere:** 16 px side margins (about 24 in the mockups). No bell and no chat per game: M8.
- **Room overview:** a sort arrow, "Last sent" as a second sort, and the sender under the last item.
- **Game page:** the game is under the title; the mute button has text; the goal has no name. Without logic: Retry, and
  the reason in words rather than a file name.
- **Hints:** the form starts on "Choose a game"; the entrance is under the place.
- **Add a room:** logic shows after "Add room", with "Choose the YAML" as on the game page.
- **Settings:** a status line, "Check again", and rows for the helper and Universal Tracker. No "Change" on the two folders.
- **Ctrl+K:** an item you don't have opens the hint form; there is no separate action for it.
- Native dropdown lists are dark grey (GTK), not purple.

## After the review
Three reviews (code, tests, security) found nothing critical. Fixed since:
- **A saved password could go to another host.** A room link on another site could move the room there when its port was
  looked up. A room with a password now only changes port by itself.
- **A double click on a room's bin could delete it unasked:** the second click landed on "Delete".
- A connect, save or delete that ended after you left pulled you back; text typed in the chat meanwhile went to the page.
- A live update that removed the focused row lost the focus.
- A game that never connected said "Every check is done".
- A late hint answer was applied to the game chosen since.
- Long names without a space made pages scroll sideways.

## Known limits
- The first page change after a launch reached the screen 2.3 s late in the real app under X11, once per launch. The page
  itself is ready in under 0.1 s; the cause is not known.
- Changing the language reloads the page: a half-typed chat message is lost. It is lost too when another room connects.
- If the keyring fails while a room is saved or deleted and you have left the page, nothing says so until M8.
- From "Room added", going to the overview by shortcut puts the room twice in the history.
- Removing a saved password is checked with the server, so it needs the server to be up.

## Suggestions not applied
- A new password typed together with a link to another host is sent to that host on Save, before you see its address.
- Item and player names from the server have no length limit.
- `room.tsx` holds parts that other pages share; some styles and the player filter are written more than once.

## Not checked: for a person
- A live room and a server with a password: a port change with the real keyring, typing in the chat while the connection
  drops, the list staying in place in "All left" while updates arrive.
- The start on your own desktop (Wayland), and how fast the first page change shows there.
- The mouse: its back button, the strip's names on hover, a double click on a hint bulb.
- The file dialogs, the file counts against real folders, and an input method (accents typed in two steps) in Ctrl+K.
- A screen reader. Windows, which is for M9.
