# Website popups are asked about before GOAT quits

Branch `fix/popup-asked-before-quit`, on goat2 `74db4a145aa`. Desktop app only.

## The fault

A website can open a popup from GOAT's built-in browser, which is a window of its own. When somebody had typed something in it that the page did
not want to lose, GOAT asked about it at the very end of a quit: its windows were hidden and its host had stopped by then. After Cancel the host
was gone, GOAT's window did not come back, and the popup went with its text. Reproduced in the real window on goat2, 2 of 2.

## What happens now

- A quit asks in this order: popups with unsaved input, running work, and then it hides the windows, lets the apps store and stops the host. Work
  is asked about last, because it can start while somebody thinks about a popup.
- Cancel leaves the host, GOAT's windows and every popup as they were.
- An update that the person started asks the same, after the check for unsent drafts. An automatic update asks nobody and waits, as it does for a
  draft. Each of the two keeps its own answers: an update must not use what somebody agreed to for a quit that they did not finish.
- GOAT finds out by sending the page the event that the browser sends before it closes one (`beforeunload`), in every frame, for at most a second.
  Nothing is closed by that. Only a page that somebody used can hold them back, as in Chromium.
- A popup that an agent drives is not asked about, as before. One that crashed, or closes while its question is open, does not stop the quit.
  macOS answers the question of a window that closes with Cancel, so GOAT looks for 200 ms whether the page is just going.

## Limits

- Popups stay on screen during the last seconds of a quit. What is typed there then, and a page that needs more than a second to answer, is still
  asked about at the end.
- The page's own code for leaving runs once more than before, also for an automatic update.
- A page that says it has unsaved input holds back automatic updates while its popup is open.
- Somebody who clicks Cancel less than 200 ms before the popup closes by itself quits GOAT all the same.
- Ordinary tabs of the built-in browser are not asked about in a quit. That was so before, and is a matter of its own.
- After an unexpected error late in the quit of an update, GOAT's windows come back but take no input. Older than this change.

## Proof

- `apps/web/e2e/goat-apps-popups.real.spec.ts`, in the window of the desktop app: fails on goat2 2 of 2, passes 3 of 3. It answers the system
  dialog by itself.
- By hand in the built app, with the real macOS dialog: the popup closes while its question is open, and GOAT quits, 3 of 3. Also a page that asks
  by `returnValue`, by a returned text and from a frame.
- NOT RUN: a click on the real dialog by a person, an update between two published versions, Windows and Linux.
