# Bot Chat link clicks and the new-tab fallback

## Goal
A link click always does something a person can see, on Desktop and on the web. Where the window can show the right
panel of the conversation the link is in, the link opens there. Everywhere else it opens in a new tab.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `0c1534da02` (2026-12-24). Line numbers below are at that commit.

- Reported (owner, 2026-12-24, with a screenshot): in Bot Chat, hovering `goat-si/goat #7239` shows its card, and clicking
  it does nothing. The same link in a thread opens the right panel.

### Root causes (from reading the code)
1. **Bot Chat drops every tab that is not a file or an artifact.** The click does its first half: `ChatMarkdown.tsx:1258`
   calls `openPullRequestLink.ts:69`, which prevents the anchor's own navigation (`:67`) and writes a `pull-request` tab to
   the bot thread's panel. A thread view mounts that panel from the store (`ThreadMode.tsx:639`). The bot layout shows its
   inspector there and swaps the panel in only when `subscribeBotPanelFileOpens` says so, and
   `bot-home/botPanelFileOpens.ts:18` accepts only `file`, `files` and `artifact`. Pull requests, web pages in the built-in
   browser, generated media and agents are written to a panel nobody shows.
2. **No opener knows whether a panel can be shown.** `rightPanel/panelThreadContext.ts` names the panel's thread and falls
   back to the content's own thread. In a popped-out thread, the thread beside a Bot Chat, a worker's panel, a file or
   diff window and the Inbox, no panel is mounted for that thread. `browser/browserLinkTarget.ts:32-34` and
   `ChatMarkdown.tsx:1210-1211` ask only whether the desktop browser exists, so a web link is lost there too.
3. **Pull request comments and timeline text inside a panel write to a key no view mounts.** `PullRequestMarkdown.tsx:124` falls back to
   `PULL_REQUESTS_PANEL_REF`, whose panel GOAT 2 does not have.
4. **File chips without a thread are clickable and return early.** `ChatMarkdown.tsx:763` (`if (!rightPanelRef) return`)
   while `onOpenInPanel` is always passed (`:862`).
5. **Thread links in a popout go to a router with no navigator.** `npm-shims/tanstack-react-router.tsx:35` is a no-op until
   the main workspace installs one, and `ThreadPopoutRoute.tsx` calls only the desktop bridge (`bridge?.dock`).

### Link type x surface, at the baseline
"panel" is the right panel. "dead" is a click with no visible result. D is Desktop, W is the web.

| Link type | Thread (D / W) | Bot Chat (D / W) | Side Chat (D / W) | Subagent view in a thread (D / W) | Worker panel in Bot Chat (D / W) |
|---|---|---|---|---|---|
| GitHub PR chip | panel / panel | **dead / dead** | panel / panel | panel / panel | **dead / dead** |
| GitHub issue chip | browser page in panel / new tab | **dead** / new tab | browser page in panel / new tab | browser page in panel / new tab | **dead** / new tab |
| Web URL, "open links in GOAT" | browser page in panel / new tab | **dead** / new tab | browser page in panel / new tab | browser page in panel / new tab | **dead** / new tab |
| Web URL, "system browser" | system browser / new tab | system browser / new tab | system browser / new tab | system browser / new tab | system browser / new tab |
| File link | panel / panel | panel / panel | panel / panel | panel / panel | **dead / dead** |
| Artifact chip | panel / panel | panel / panel | panel / panel | panel / panel | not shown there |
| `goat-thread://` link | that thread | that thread or bot | that thread | that thread | that thread |
| Image in a message | lightbox | lightbox | lightbox | lightbox | lightbox |
| Generated media card | panel / panel | **dead / dead** | panel / panel | panel / panel | not shown there |
| Attachment | panel / panel | panel / panel | panel / panel | panel / panel | not shown there |
| Subagent row | Agents tab | **dead / dead** | Agents tab | Agents tab | not shown there |
| Background task (child thread) | that thread | worker panel | that thread | that thread | not shown there |

| Link type | Thread popout (D / W) | Thread beside a Bot Chat (D / W) | File or diff window (D / W) | Inbox card (D / W) |
|---|---|---|---|---|
| GitHub PR chip | **dead / dead** | **dead / dead** | **dead / dead** | **dead / dead** |
| Web URL or issue, "open links in GOAT" | **dead** / new tab | **dead** / new tab | **dead** / new tab | **dead** / new tab |
| File link | **dead / dead** | **dead / dead** | **dead / dead** | **dead / dead** |
| Artifact, media, attachment, subagent row | **dead / dead** | **dead / dead** | not shown there | not shown there |
| `goat-thread://` link | **dead / dead** | that thread | **dead / dead** | that thread |

Read with the table: a dead Bot Chat cell is dead while the overview, a worker or a thread beside the chat is showing. With
the bot's own panel already open the tab appeared, and the Agents tab was blank. The web app has no button for a thread
popout; its page is reachable by address. A turn's diff was dead in a popout and in the thread beside a Bot Chat.

### Link type x surface, with this change
"panel" is the panel on screen. "window" is a GOAT window of its own. "main" is the main window showing that thread with
the tab open. "tab" is a new browser tab.

| Link type | Thread, Side Chat, Subagent view (D / W) | Bot Chat (D / W) | Worker panel, thread beside a Bot Chat (D / W) | Thread popout (D / W) |
|---|---|---|---|---|
| GitHub PR chip | panel / panel | panel / panel | system browser / tab | system browser / tab |
| GitHub issue, web URL, "open links in GOAT" | browser page in panel / tab | browser page in panel / tab | system browser / tab | system browser / tab |
| Web URL, "system browser" | system browser / tab | system browser / tab | system browser / tab | system browser / tab |
| File in the workspace, turn diff | panel / panel | panel / panel | window / tab | window / tab |
| File outside the workspace, artifact, media, attachment, subagent row | panel / panel | panel / panel | main / tab | main / tab |
| `goat-thread://` link, background task | that thread | that thread or bot, a worker in the panel | that thread | its popout or main / tab |
| Image in a message | lightbox | lightbox | lightbox | lightbox |

File and diff windows and Inbox cards follow the worker panel column for the links they show.

## Decisions
- (lane) The window says which thread's panel it can show, and openers ask at click time. New
  `rightPanel/panelHost.ts` holds one host per window: `Workspace` answers with the open thread, the bot's thread or the
  Artifacts page, and a popout answers "none". With no host (a component rendered alone) the panel is assumed, as before.
- (lane) After a click opens a tab, the host is told to show it. This covers every kind of tab in Bot Chat without a list
  of kinds. Widening the list in `botPanelFileOpens.ts` was rejected for browser tabs: a page an agent drives can open
  one (`Goat2BrowserHost.tsx:162`), and that must not replace the bot's overview.
- (lane) The store stays unaware of hosts. The sidebar and the palette write a tab for a thread and then open that thread.
- Fallbacks where no panel can be shown:

  | Tab | Web | Desktop |
  |---|---|---|
  | Pull request, issue, web page | new browser tab | the system browser |
  | File inside the workspace, diff | new browser tab with the standalone file or diff view | its own GOAT window |
  | File outside the workspace, artifact, media, attachment, agents | new browser tab with the thread and that tab open | the main window opens the thread with that tab; the popout stays open |
  | Thread link in a popout | new browser tab with the thread | the main window |

- (lane) A file outside the workspace does not get a standalone window, because those windows refuse absolute paths on
  purpose (`threadPopoutLocation.ts:67`, `threadPopoutWindow.ts`). That guard stays as it is.
- (lane) A worker's panel and the thread beside a Bot Chat use the fallback. Showing the link in the bot's panel would
  replace the conversation the person is reading.
- (lane) A file chip that has neither a panel nor an editor to open in is drawn as plain text, with no click.

- (plan audit) A tab handed from a popout travels as text inside the desktop's queued deep link, so a main window that is
  loading still gets it. It is read by the rules saved panel state is read with. A desktop popout never saves its own copy
  of every thread's panels over the main window's.
- (plan audit) A search that ends after the person went to another thread keeps its tab for the first thread and opens
  nothing on screen. On the web the browser tab is opened during the click and pointed at the file afterwards.
- (plan audit) A file at another line and another turn's diff get their own desktop window. Reloading the open one could
  lose an unsaved edit.
- (plan audit) A thread link in a popout brings that thread's popout forward if it has one, and closes none.
- (plan audit) A secret request's "take over" opens the system browser where no panel can show the page.
- (code review) One picked edit's diff opens as that turn's diff in another window, which does not know the picked edit.
- (code review) A late file search does not replace a worker, a thread beside the chat or the overview the person went to.
- (code review) A `?panel=1` address of a thread this app does not hold shows not-found, as the plain address does.
- (lane) In the main window on Desktop, a file outside the workspace, an artifact or an agent clicked in a worker's panel or
  beside a Bot Chat leaves Bot Chat for that thread, because no other window can show it. In the bot's own chat, a link
  replaces the thread beside it, as its file links already did.
- (lane) GOAT 1 opens a PR link with no panel in its Pull Requests page. A new tab is the owner's choice here.

## Plan
1. Failing tests first, for every link type on each surface, asserting the panel or the fallback.
2. `rightPanel/panelHost.ts` (which panel this window shows) and `rightPanel/openPanelTab.ts` (open there, else fall back).
3. Openers use it: `ChatMarkdown`, `openPullRequestLink`, `useOpenLink` and `browserLinkTarget`, `openFileInPreview`,
   `openFileAfterLookup`, artifact, media, attachment, agents and diff openers, skill instructions, preview cards.
4. `Workspace` installs the host, and gives the bot's panel an Agents tab. The popout route installs its own host and a
   navigator for thread links.
5. Popout support: `/threads/<id>?panel=1` opens a thread with its panel, file windows take a line, and the desktop dock
   call can keep the popout open.
6. Playwright on the web build, then a click check in a real Electron window.

No change to `crates/`. No CSS change in `bot-home/`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/bot-chat-link-parity-and-fallback` | Irene Lane 1 | web, desktop | see the pull request |

## Verification Proofs
- `apps/web/e2e/link-parity.spec.ts` (scene `link-parity`): 6 failed and 2 passed on the baseline's production code. The
  two were the controls, a thread with its side chat, and Bot Chat's web pages on the web. 8 passed with the change.
- Neighbouring specs (bot panel, bot files, side chat, split view, thread popout, bot activity): passed.
- Real Electron 45.7.0, unpackaged, with a scratch data folder, a stand-in host and the demo scene's data: the pull request
  click in Bot Chat did nothing with the baseline's sources and opened the panel with the change. With the change 10 of
  10 checks passed, covering the built-in browser tab, the system browser, a file window at its line, the hand-over of a
  file and an artifact to the main window, a thread link, and the popout staying open.
- `apps/web/src/rightPanel/openPanelTab.test.ts`: panel or fallback for each opener, the late search, the hand-over text.
- `apps/desktop/src/window/threadPopoutWindow.test.ts`: lines, and a window per line, turn and base.
- Independent plan audit (Opus 5.6, high): changes needed, four P1, all addressed above. Independent code review (Opus 5.6,
  high) at `d2e9b9bdea`: pass, no P0 or P1. Its two P2 and five P3 are fixed in the commits after it.
- Web unit suite at `d2e9b9bdea`: 10,941 passed, 3 skipped. The suites touched by the review fixes passed again after them.
- Web browser tests for the touched areas: 379 of 380 passed. `BranchSwitcher.browser.test.tsx` lost its test frame once in
  that run and passed twice alone.
- Desktop suite: 4 failed. Three fail the same with the baseline's sources (`ScreenTabChromium`, `updaterSecurity`,
  `chromiumSandbox`). The fourth, the boot chunk budget, passes now: 199,997 of 200,000 bytes, 200,030 at the baseline.

NOT RUN: a packaged and signed app, a real host, Windows and Linux windows, a bot on another machine in Electron. Generated
media cards and subagent rows in Bot Chat are covered by the shared opener's tests, with no click test of their own.

## Open Gaps
- "Go to line" inside a file window writes to the thread's panel and does not move the window. It did so before.
- A settings link inside a popout does nothing. It did so before.
- A file window that has moved to another file keeps the key of its first one, so the first link focuses it as it is.
- A conversation link in Bot Chat to an agent GOAT does not know shows a notice only.
