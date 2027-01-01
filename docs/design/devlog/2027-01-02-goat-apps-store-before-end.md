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
| The window is closed, page out of sight | not measured | lost 3 of 3 |

The window of the package was closed through its debugging port, not with the red button. On the development build before the fix, closing by
the person lost 3 of 3, closing by the agent 3 of 3, and a quit 2 of 3.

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
- A window that is closed is hidden at once, and really ends when its apps are done, after at most the same time. A quit and an update do the
  same with every window, after the last question to the person (`finishWindows.ts`). If a quit fails after that, the windows come back.
- A window that is shown again before it ended, in the Dock or by a link, goes on with the same pages. macOS does not always report this, so the
  desktop app looks at the window itself. Until then the pages get no calls, and an agent that asks for an app gets no answer from this window. The
  host asks again after 3 seconds, and then finds the window on screen or none.
- Once it is certain that GOAT quits, no window stays on screen, whether the Dock, a link, a notification, a second start or macOS shows it. It is
  put away again at once, until GOAT ends. On macOS it can be seen for about 125 ms, and a minimized one for about 550 ms, because the system fades
  it out. Nothing can be typed in that time. Before this, a click in the Dock brought the window back for about 5.5 seconds. It looked as usual,
  and an open text field that somebody wrote in then was lost 2 of 2, because its page had already heard that it is hidden. What was asked for in
  that time is dropped. GOAT does not start again by itself, because an update may be replacing it just then. If the quit fails, every window that
  was on screen or asked for comes back.
- A popup of a website with unsaved input can still stop a quit after the host has ended, because Electron asks its question that late. When the
  person answers Cancel, GOAT's windows may be shown again. The host is not started again then, and the popup goes with the main window, so its text
  is lost all the same. This was so before by reading. Next, such popups have to be asked before anything is hidden, closed or stopped.
- An update tells the apps once no draft can stop it any more, and before it stops the host. Its windows stay on screen until GOAT quits, so this is
  the only place where GOAT says that it is saving. If the update does not come after all, the pages go on.
- A window that does not answer holds the quit for 4.5 seconds once.
- A page that goes on after all tells the host so, and until the host heard it, it gives the page no calls. One missed request was enough to refuse
  every call to that page after 20 seconds. The window now says it again after 0.3, 1, 3 and 10 seconds, and then whenever an agent asks for the
  page. Nothing is loaded again for it, so what the person typed stays, and a quit still waits for the page.
- A press in the last 2.5 seconds counts at a quit too. Nobody sees the windows any more, so waiting for it costs only the end of the process.
- An older host does not know `finish`. The page still stores its change there, but can get a call until it ends.

## An open text field

GOAT Canvas from `5af92bf2` on stores an open text field once its page is hidden. Hiding the window does not make the page hidden in every case.
With the screen locked, macOS reports no change of visibility: after `hide`, after `minimize` and after hiding the content of the window, the page
and its frames still said visible, in a plain Electron window without GOAT. An update that GOAT installs by itself can quit behind a locked
screen. Playwright keeps its pages visible as well, so no case in the desktop window could show it. There a quit lost the words 4 of 4, although
the window was hidden and GOAT waited 2.6 seconds.

- The window therefore tells its pages itself, on the port of the bridge: `{type: "goat.page.visibility", hidden}`. The script that the host puts
  ahead of every app then lets `document.visibilityState` and `document.hidden` say hidden, and sends `visibilitychange`.
- The same message serves a closed window, a quit, an update and a page that ends by itself.
- The page has one state, its own or the one that it was told. Only the first event after a change reaches the app, so a change that the system
  reports as well does not come twice, and a message that comes late still ends in the right state.
- The page confirms with `goat.page.visibility.heard`. It then has 0.3 seconds to begin a write, and a write under way keeps it as before. A page
  that never confirms, as with an older host, is given 1 second for it.
- Only a page that is about to end hears this, or one whose window goes. A page that the person left for another thread does not, because its
  agents go on, and an app may stop working when it believes that it is hidden.
- Frames that an app makes itself do not hear it. They keep the state of the window.

## A new version of an app

GOAT used the pin of its catalog only to install an app. Whoever had GOAT Canvas `9559ecbf` stayed with it, and with the loss of an open text
field, unless they typed the 40 characters of another commit.

- The card in the catalog offers an update to everybody who has a commit that GOAT had pinned before (`formerShas` in `catalog.ts`). Nobody who
  chose another commit is offered a step back, and nothing updates by itself. `AppsCatalog.test.tsx` fails when a pin changes without its
  predecessor in that list. A fork is not offered it, because it may not have the commit, and neither is an app whose files the person changed,
  because those win over the new ones.
- An open page loads again with the new version. GOAT asks before, and says so when it knows of text that is not stored. It may warn without need
  when the person typed within 5 seconds of an agent's call.
- The pages first store what was done in them last, as before a close, at most 4 seconds. If that was refused or took longer, GOAT asks once more,
  in words of its own. It also asks somebody who agreed to lose open words, because the change can be an agent's in another thread.
- Until the update is over they get no calls and no input, and say so. Words typed during the download would be lost with the page. An agent's call
  waits up to 20 seconds, and is told to call again after that. `Update SHA` goes the same way.
- The host downloads the new version before it ends a page. An update that fails leaves the pages as they are.
- The window waits 5 minutes for the answer of the host. The host needs at most 40 seconds for a public repository without a redirect. For one that
  only the account of the machine can read it is about 250, with 10 for each call of `gh` on top. After that the pages can be used again. If the host
  finishes the update later, they stay on screen with the old version until somebody loads them again.
- That a page gets no calls is repeated to the host after 0.3, 1, 3 and 10 seconds until it answers. A host from before this change does not know
  the message and still gives the page calls.
- A page in another window of the same host is not asked. It stays on screen with the old version and can store nothing more, as with an update by
  an agent.

## Open Gaps

- A reload of the whole window and a crash end the page whatever GOAT does. Two cases are marked as waiting for a GOAT Canvas that answers
  only once its change is stored.
- What an app could not store before its window ended is not said anywhere, because no thread is on screen then.
- A browser tab that an agent opens in a window that was just closed ends with it, as one that it opened right before does.
- An agent hears `app_not_open` while GOAT runs without a window. GOAT already opens a hidden window for browser tabs of agents, and the page of an
  app could open there too.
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
- Close the window with `/json/close/<id>` of the debugging port. `window.close()` in the page kept the change 6 of 6, stored 35 to 40 ms later in
  the three rounds that were timed. The main window never ends that way, so such a check hides the fault.

### A real update with an open text field

Not done yet. It needs two published versions, and the older one has to have this change, because the old app does the quitting.

- An update replaces the app bundle that runs, and nothing else (`swapTarget` in `desktopUpdateBackend.ts`). So it can run on a copy in a scratch folder.
  The copy must not be in a path with `AppTranslocation`, where GOAT does not update itself.
- Outside that path GOAT also sets the command-line links in the home folder. Start the copy with a scratch `HOME`, a scratch `GOAT2_DATA_DIR` and a
  free `GOAT2_HOST_PORT`, and check first in a start without an update that the links in the real home folder did not change.
- A packaged app reads its update feed from its own package only. The newer version therefore has to be on the real channel already.
- First the way without a restart: let the update download, type into a text field of an app, and quit. The update installs then and GOAT stays
  closed. Start the new version by hand on the same folders and look for the words.
- Then the way with a restart, which stops the host before GOAT quits: type and press the button at once. The helper passes the data folder and the
  port on to the new version. Read `relaunchIdentityArgs` in `swapHelperScript.ts` again before it, and stop the new version at once if its log
  names another data folder.
- Compare the installed apps, the links, the launch agents and the link handlers with the list made before, unregister the copy, and delete it.

## Verification Proofs

- Results on the final head are in the pull request.
