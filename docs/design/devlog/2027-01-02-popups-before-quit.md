# Website popups are asked about before GOAT quits

Branch `fix/popup-asked-before-quit`, PR #8405, on goat2 `0a4002ac257`. Desktop app only.

## The fault

A website can open a popup from GOAT's built-in browser, which is a window of its own. When somebody had typed something in it that the page did
not want to lose, GOAT asked about it at the very end of a quit: its windows were hidden and its host had stopped by then. After Cancel the host
was gone, GOAT's window did not come back, and the popup went with its text. Reproduced in the real window on goat2 `74db4a145aa`, 2 of 2.

## What happens now

- A quit asks in this order: popups with unsaved input, running work, and then it hides the windows, lets the apps store and stops the host. Work
  is asked about last, because it can start while somebody thinks about a popup.
- Cancel leaves the host, GOAT's windows and every popup with its text. A popup that was minimized or hidden stays on screen then.
- An update that the person started asks the same, after the check for unsent drafts. Cancel ends it with the message about an unsaved draft.
- An automatic update asks nobody. It ends with the same message and is not tried again at once. Quit and update each keep their own answers: an
  update must not use what somebody agreed to for a quit that they did not finish.
- GOAT finds out by sending the page the event that the browser sends before it closes one (`beforeunload`), in every frame, for at most a second.
  Nothing is closed by that. Only a page that somebody used can hold them back, as in Chromium.
- A popup that an agent drives is not asked about, as before. One that crashed, or closes while its question is open, does not stop the quit.
  macOS answers the question of a window that closes with Cancel, so GOAT looks for 200 ms whether the page is just going.
- After an error late in a quit GOAT stays, and its windows take input again also when the quit was for an update.

## Limits

- The restart that macOS makes after a permission change, a signal and the end of a Windows session ask nobody before the host stops. There the
  old order is left.
- Popups stay on screen during the last seconds of a quit. What is typed there then, and a page that needs more than a second to answer, is still
  asked about at the end. Cancel saves nothing there, because the host has stopped.
- The page's own code for leaving runs once more in a quit, and two or three times more in an update.
- A page that says it has unsaved input holds back automatic updates while its popup is open.
- While the question of an update waits for more than 15 seconds, GOAT's window says that the update takes longer than expected. It does not
  mention the popup.
- Somebody who clicks Cancel less than 200 ms before the popup closes by itself quits GOAT all the same.
- Ordinary tabs of the built-in browser are not part of this change.

## Proof

- `apps/web/e2e/goat-apps-popups.real.spec.ts`, in the window of the desktop app. It replaces the system dialog with an answer, and notes on which
  window the question was. It runs by hand, as the other cases of that suite do: no CI job starts it.
- By hand in the built app, with the real macOS dialog: the popup closes while its question is open, the system answers Cancel, and GOAT quits, 3
  of 3. Also a page that asks by `returnValue`, by a returned text and from a frame.
- NOT RUN: a click on the real dialog by a person, a popup that really crashed (a unit test only), an update between two published versions,
  Windows and Linux.
