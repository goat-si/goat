# GOAT Apps belong to their thread

## Goal

An app that is opened by or for a thread belongs to that thread, as a built-in browser tab does. An agent that opens
GOAT Canvas never changes what the person sees in another thread, and the app does not end when the person looks
elsewhere. Every tool call reaches the page of the thread it comes from.

## Baseline & Audit Evidence

- Reported by the owner on Nightly 0.1.6-nightly.20261231.1 (`24641117d78`). Read at `46bf15270c2`, the head of #8216, on
  which this branch is built.
- `apps/web/src/goat-apps/railApps.tsx:99` opens and closes an app in the thread on screen. The event carries no thread.
- `apps/web/src/rightPanel/V1ThreadRightPanel.tsx` draws the active tab of the thread on screen only. Leaving it takes the
  frame out of the page, and `GoatAppFrame.tsx` closes the session on the host.
- `crates/goat2-host-assets/src/artifact_render/relay.rs` sends a call to the page that was opened last, in any thread.
- `apps/web/src/goat-apps/toolRelay.ts` keeps one page for each app. A second page of the app replaces the first, and every
  call goes to it, whichever page the host asked.
- `goat2-host-mcp-dispatch/src/goat_apps.rs` hands on what kind of caller asks, but not which thread.
- Every window of the computer answers a request to open an app, so two windows open two pages.
- A page waits for its events in a request of its own. Chromium keeps at most six connections to one address, so more than
  a few living pages would block every other request of the window.
- GOAT 1 has no apps. Its browser tabs have a thread and close with its panel tab, which GOAT 2 kept
  (`apps/web/src/browser/Goat2BrowserHost.tsx`).

## Decisions

### Where a page belongs

| Case | Decision |
|---|---|
| An agent, a worker, a side chat or a bot | The page belongs to the thread of the call, in its right panel. |
| A person opens an app in a panel | It belongs to that panel's thread. Beside a new message that has no thread yet, no agent reaches it. |
| The full tab on the Apps page | It belongs to no thread. Agents do not use it, and it keeps running like the others. |
| A caller without a thread (an outside client, a button of the person in the sidebar) | The page on the Apps page, opened there in the background. The person's button takes a page that is open already. |
| A thread on another machine | Its agent asks the windows on its own computer. A window elsewhere shows nothing of it, and the answer says so. A page that a person opens beside such a thread runs on their own computer, and no agent reaches it. |
| Several windows | The host gives the request to the first window that takes it. A window that has the page asks first, then one that shows the thread, then the one with the focus. The others do nothing. A window that took the request and has no page after ten seconds loses it, and the others hear it once more. |
| No GOAT window on that computer | The call is refused with `app_not_open` and says that a GOAT window has to be open there. The browser that a host runs without a window does not fit: a page needs the window for its storage, its tools and its limits. |
| An older host | It does not know threads. Its requests open the app on the Apps page in the background, and pages wait for events one by one, at most three. |

### What an agent changes on screen

- `goat_apps.manage` `open` shows the app in the agent's own thread. The panel of that thread opens and shows it. If the
  person is working in that panel, or the window is so narrow that the panel would cover the thread, the app only gets a
  tab. Nothing else changes: no other thread, no page of GOAT, no focus.
- A tool call that needs a page adds the tab and nothing more.
- `slot` is still read and changes nothing, because a page of a thread is always in its panel.
- `close` closes the tab in every window. A page with input that is not saved stays, and the agent is told
  `app_has_unsaved_input`.
- No page gets the keys of a person who types elsewhere. Chromium 159 refuses a page the focus unless the person pressed
  it in the last five seconds. During that time a page that the person left is not drawn, its script cannot focus it, and
  the window gives back a focus that still moved (`keepTypingFocus.ts`).
- A person who presses an app beside the thread gets the keyboard there at once. In the desktop app and in Google Chrome an
  app runs in a process of its own, and the window does not see that press. The page therefore says it, on a port that its
  app cannot reach (`bootstrap.rs`): how long ago the person pressed it, and that it has the focus. The press comes first, so
  a page that says it has the focus without a press loses it at once. One that says nothing loses it after 100 ms, and the
  next time at once. Only a pointer counts as a press. Tab works too. Focus that assistive technology gives without a press
  stays once the person has typed nothing in GOAT for 5.5 seconds, because the window cannot tell it from an app's own.
- While the person is elsewhere, what would move the focus into the page (dialogs, popovers, `select()`, form checks, a
  click by script) works without it. Giving the keys back afterwards is too late for a Korean syllable. The page is inert
  for the time of the call, by a style sheet. An attribute would wake a `MutationObserver` of the app without end.
- A call to a page that is not drawn waits in the page until its document has a layout, one second at most. A page that is
  not drawn still knows the size of its window, but everything in it measures nothing for the first 11 to 26 ms.
- Not being drawn is `display: none`, which takes the area of the page away. `content-visibility: hidden` keeps the area, but
  then the page can take the focus and keys get lost. An app such as Canvas fits its view again one frame after it has an
  area, so a page that comes back within those seconds stays transparent for 120 ms.

### How long a page lives

A page that ends first stores what was done in it last, see
[the entry of 2027-01-02](./2027-01-02-goat-apps-store-before-end.md).

A page ends when its tab is closed, its app is removed, its thread is archived or deleted, or its right to an address is
taken away. The host ends it in all these cases, also when no window does. Otherwise the limits below count, per window.
They use the function that picks the browser tabs that stay (`selectWarmBrowserTabIds`), with longer times, because a
browser tab gets its place on the page back and an app does not.

| Memory of the computer | Idle pages that stay | Idle time | Pages in total |
|---|---|---|---|
| normal | 6 | 30 minutes | 12 |
| elevated | 2 | 5 minutes | 8 |
| critical | 0 | 1 minute | 4 |

- On screen, loading or answering a call: never ended.
- Asked for within the last minute: never ended, and no other page ends for it. Otherwise pages of other threads could
  refuse a call its page. For a minute there can be more pages than the limit.
- Used by an agent in the turn that still runs: not idle. It ends only when there are too many pages, after the others.
- Input that is not saved: not idle, and memory pressure does not end it. Only more than 12 pages do, the one that was
  used longest ago first.
- What counts as input: typing, pasting, dropping and dragging mean words that may not be saved. A mere press counts less,
  and such a page goes before one with typed words. Both are saved when a write of the page succeeds that began later and
  is not an agent's. A key whose last write failed is not saved.
- A call counts for 16 seconds at most. The host stops waiting after 15, and an app that never answers would otherwise
  keep its page out of all limits.
- A page survives a lost connection when the same host comes back. Until this was corrected, the window emptied its list of
  apps whenever it dropped the addresses of pictures, which it does when a connection closes, and every page seemed
  uninstalled. Only another account empties the list now. In the hosted web, where the addresses go at sign-out too, apps
  are not offered.
- When the desktop app starts a new host, that host has a new token, the window is drawn again and every page loads again.
  The panel of the thread, or the tab on the Apps page, then says when something was not saved. The Apps page loses its tabs
  with the list of apps, so the tab of an app that lost something comes back once the apps are listed again.
- In a thread no end is silent. The thread shows that GOAT closed the app, and whether something was not saved.
- What was not saved is said only to the person it belongs to. Until it was read, it waits over a new host in the store of typed
  text (`keptText.ts`) and follows the rules of `ownerHandover.ts`. It is hidden while the host has not said who is signed in. A
  sign-out or another account drops it, so after that nobody hears of the loss.

### How the host and the window talk

- `open` takes `threadId`. `list` says `threads: true`, and only then a window sends it.
- `goat_apps.page` replaces `goat_apps.window`. It names the request, the thread and whether the app is to be shown. A new
  name, because an older window would open the app in front of the person.
- `answer_page` takes a request, and only the first window gets it. It also says why a page stays as it is:
  `app_has_unsaved_input` or `app_page_outdated`.
- `events` waits for all pages of a window in one request. A call is handed out until the window says that it has it, so a
  wait that is cut off loses no call.
- A call for a tool that the page has not registered yet waits until the page is ten seconds old.
- After the wait for a page the host looks again who calls and whether the app is still open to them. A page that closes
  before it saw the call is opened once more, with the same checks. A call that the page has seen is never repeated.
- The call of a run that has ended or is being stopped opens no page, and one that is stopped while the page opens does not
  reach the app. The agent hears `no_active_run`. A page that was on its way stays. An outside client has no run here and is
  not judged by this.
- The host ends the pages of a thread that has been archived or deleted for 90 seconds, in case no window did.
- The window gives the list of apps ten seconds to arrive. Requests for a page wait for that list, so one that never came
  held them back for good, also after the connection was back. When somebody asked for the list again meanwhile, or the window
  never had one, it asks the host once more. Otherwise it keeps the apps it has and says that the host did not answer.

### Several agents in one document

No page and no call holds a document. Every page works on the same stored document, hears of each change at once, and
writes with the revision it read. In GOAT Canvas each artboard has its own revision. Changes in different artboards all
stay, and a call with an old revision gets a conflict.

## Work

| Step | Files |
|---|---|
| Host: place of a page, joint wait, requests | `goat2-host-assets/src/artifact_render/{apps,relay,events,bootstrap}.rs`, `goat2-host-ports/src/apps{,/agents,/tools,/requests}.rs`, `goat2-host-mcp-dispatch/src/goat_apps.rs`, `goat2-host-ws/src/goat_apps_http.rs`, `goat2-contracts/src/goat_app/window.rs` |
| Window: one place for all pages | `apps/web/src/goat-apps/{appPages.ts,GoatAppPages.tsx,GoatAppFrame.tsx,GoatAppDockSurface.tsx,GoatAppsMode.tsx,appBridge.ts,toolRelay.ts,railApps.tsx,appsShell.tsx,deferredApps.ts}`, `app/AppRoot.tsx`, `rightPanelStore.ts` |
| Proof | `apps/web/e2e/goat-apps.real.spec.ts`, the Rust and Chromium tests of apps |

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/goat-app-belongs-to-its-thread` | this entry | see the branch, not merged |

## Verification Proofs

- Before the fix, at `46bf15270c2` with the new cases on top: all five cases of
  `apps/web/e2e/goat-apps-threads.real.spec.ts` failed. Words typed in one thread broke off when an agent of another one
  opened its app, calls were refused with `app_not_open`, and the thread of the agent had no app.
- The keyboard after a press, at `e9d6545208` in the window of the desktop app (Electron 45.7.0, Chromium 156): after words in
  the message, a press into a field of the app and new words, every key was in the message and none in the app, at once, after
  300 ms and after a second. The picture of a Canvas layer failed there too. Google Chrome 157 and 159 showed the same.
- These cases had passed in the small headless browser of Playwright, where an app has no process of its own. It proves
  nothing about focus, visibility or frames. Those cases count in the desktop window and in a full Google Chrome.
- A run that is stopped while its page opens, at `00ecf8fbd6` with only the new steps in
  `the_owners_bot_reaches_an_app_until_the_owner_closes_it`: the page got the call, and the agent waited for
  `app_tool_timeout`. At `8856c92e8f`, a call sent after the stop was still passed on and ended the same way. With the
  fix the page hears nothing, and the agent gets `no_active_run` both times.
- Results on the final head are in the pull request.

## Open Gaps

- GOAT Canvas answers a change before it is saved. When two agents insert into one artboard at the same moment, both hear
  that it was applied, and the layers of one are only in a conflict copy. This needs a change in goat-canvas.
- An app can still take the focus in the five seconds after a press by changing its own address to the name of a field. No
  script can prevent that. The window gives it back within 1 to 8 ms, and a key can get lost in between.
- The same five seconds count for an app beside the thread on screen. The window gives back a focus that it takes while the
  person types, but an app that does nothing else than take it can make keys get lost. That was so before this change.
- A press that an agent makes in an app page is a real press for the page. Who builds that has to keep the keyboard with a
  person who types.
- A page of a host without the second port keeps the focus it takes while it is on screen, as before this work.
- A stop takes back no call that the host has passed on. It may still wait for the next poll of the page, for a tool that the
  page has not registered yet (until the page is ten seconds old), or for a server or a program that is starting. Such a
  call, and one that the app already has, goes on.
- Below 980 pixels the panel is a modal sheet and the page is outside it, as browser tabs are. Screen readers may not
  reach the app there. Not tested.
- A window that crashed counts as open for ten more seconds. A call in that time ends with a timeout.
- NOT RUN: a minimized window, and a thread seen from a second computer through a linked machine.
