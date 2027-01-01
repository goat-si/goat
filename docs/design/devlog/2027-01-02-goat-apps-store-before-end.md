# An app page stores its last change before it ends

## Goal

An agent that hears ok for a change in an app finds that change stored, whatever ends the page of the app right after it.

## The fault

An app answers a tool call at once and stores the change a moment later. GOAT Canvas at `9559ecbf` takes 0.9 s on screen and up to
2.1 s out of sight, where timers are slower. A page that ended within that time took the change with it. Measured in the published
macOS packages, with the storage file of the host read directly:

| Right after the ok | 0.1.6-nightly.20261231.1 | 0.1.6-nightly.20270101.1 |
|---|---|---|
| The person leaves the thread | lost 6 of 6 | kept 6 of 6 |
| The agent closes the app | lost 5 of 5 | lost 5 of 5 |
| GOAT quits, page on screen | kept 6 of 6 | kept 6 of 6 |
| GOAT quits, page out of sight | not possible, the page is gone | lost 2 of 4 |

On the development build before the fix, closing by the person lost 3 of 3, closing by the agent 3 of 3, and a quit 2 of 3.

## Decisions

- A page that has to end goes on out of sight until what was done in it last is stored, at most 4 seconds. That counts for a closed tab,
  for the limits, and for a thread that is archived or deleted.
- "Stored" means quiet: 2.5 seconds after the last call, typed change or press, and half a second after the last write that was answered.
  A call or a write under way keeps the page until the 4 seconds are over.
- An app that is removed, or whose version or rights changed, ends its page at once. So does another account.
- Meanwhile the page does not count as open. The window tells the host with `finish`, and the host gives it no more calls and does not
  list it. Whoever wants the app again in that time gets the same page back.
- An agent's close waits for the page. It answers `app_change_not_stored` when a write was refused or the time was not enough. The host waits 7
  seconds, because the timers of a hidden window can be late.
- In both cases the thread says so as well. The tab of the app comes back with the message. A panel that showed the app and closed with it opens
  again, or nobody would see the message. Other threads, the view and the focus stay as they are.
- A refused write of an agent is not taken for words of the person. Until now GOAT refused an agent's close then, and gave the wrong reason.
- A write that lost against a newer one is not a refusal. The app gets what is stored and writes again when its own change is missing. Before
  this, such a key counted as unsaved for good, and GOAT refused an agent's close with words that nobody had typed.
- Before GOAT quits or updates, its windows wait for the same time (`finishWindows.ts`). Without anything under way they answer at once. After
  0.3 seconds the window says that GOAT is saving. A window that does not answer holds the quit for 4.5 seconds once.
- A press counts when a page is closed, and not at a quit. GOAT cannot see whether it changed anything, and a quit would be slower for nothing.
- An older host does not know `finish`. The page still stores its change there, but can get a call until it ends.

## Open Gaps

- A reload of the whole window and a crash end the page whatever GOAT does. Two cases are marked as waiting for a GOAT Canvas that answers
  only once its change is stored.
- Closing a window does not wait. On Windows and Linux closing the last window quits GOAT, so a change of the last two seconds can be lost there.
- The restart that macOS makes after a permission change does not wait either.
- Two pages that open Canvas on an empty storage at the same moment both store its example, and one change is then only in a conflict copy.
- Words that an app never stores are still dropped at a quit without a question. That is the next step.

## Checking a published package

- Run a copy from a scratch folder whose path contains `AppTranslocation`, with a scratch data folder. Then it neither updates itself nor
  changes the command-line links.
- macOS opens `goat2-nightly://` links with the copy as soon as it exists. Check which app opens them before and after, and unregister the copy
  (`lsregister -u`) before deleting it.
- Compare the installed apps, the command-line links, the launch agents and the data folders with a list made before.
- A quit right after an agent's answer asks about the running thread. Wait until the host reports no busy thread.

## Verification Proofs

- Results on the final head are in the pull request.
