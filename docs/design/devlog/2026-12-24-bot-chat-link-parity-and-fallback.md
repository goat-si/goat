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
   `bot-home/botPanelFileOpens.ts:21` accepts only `file`, `files` and `artifact`. Pull requests, web pages in the built-in
   browser, generated media and agents are written to a panel nobody shows.
2. **No opener knows whether a panel can be shown.** `rightPanel/panelThreadContext.ts` names the panel's thread and falls
   back to the content's own thread. In a popped-out thread, the thread beside a Bot Chat, a worker's panel, a file or
   diff window and the Inbox, no panel is mounted for that thread. `browser/browserLinkTarget.ts:36` asks only whether the
   desktop browser exists, so a web link is lost there too.
3. **Pull request text inside a panel writes to a key no view mounts.** `PullRequestMarkdown.tsx:124` falls back to
   `PULL_REQUESTS_PANEL_REF`, whose panel GOAT 2 does not have.
4. **File chips without a thread are clickable and return early.** `ChatMarkdown.tsx:755` (`if (!rightPanelRef) return`)
   while `onOpenInPanel` is always passed.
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
Pending.

## Open Gaps
Pending.
