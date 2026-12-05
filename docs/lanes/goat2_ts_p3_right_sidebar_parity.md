# Lane goat2_ts_p3_right_sidebar_parity: right sidebar tab strip and browser engine pill (GOAT 1 parity)

Part 3 audit items (2026-12-05 at origin/goat2 `41ecd20ce71`): **#5** the right sidebar holds work, browser, changes,
files, terminal and side chat as one tab strip with GOAT 1's behaviour (open / close / reorder / keyboard, remembered per
thread); **#1** every browser surface says which engine and which machine it runs on, as a small pill.
TS-only lane (`apps/`, `docs/`), self-landed with `scripts/lane-merge.sh`. GOAT 1 reference: `916b5ccc1b2`
(`~/Developer/goat`). PRD: `prd-src/part3/engines.md` (design repo `9588950`).

## Audit: what GOAT 2 already has

The audit's premise that "the surfaces exist separately" is out of date for the strip itself. GOAT 2 runs GOAT 1's
right panel: `apps/web/src/v1/rightPanelStore.ts` (v1 store, persisted per thread as `goat:right-panel-state:v2`),
`seam/components/RightPanelTabs.tsx` / `RightPanelTab.tsx` (v1 files with only side chat, Agents count and IME
additions; a whitespace-insensitive diff against v1 `components/RightPanelTabs.tsx` shows nothing else) and
`seam/goat2/rightPanel/V1ThreadRightPanel.tsx`, which draws Browser (`kind: "preview"`, `V1BrowserTab` over the
app-root `Goat2BrowserHost` webviews), Terminal, Files / file, Changes (`kind: "diff"`, `V1ChangesSurface`), Pull
requests, Side chat and Agents tabs in that one strip. Drag reorder (dnd-kit), middle-click / context-menu close, close
others / to the right / all, the "+" launcher with v1's disabled reasons, scroll arrows, the panel keyboard rule
(`RightPanelTab.tsx:273-276`) and Cmd+W / Cmd+T / Cmd+Alt+B / Cmd+D / Cmd+J / Cmd+/ are all live.

## Gap table

| # | Capability | GOAT 1 (@916b5ccc1b2) | GOAT 2 before this lane | Verdict |
|---|---|---|---|---|
| 5a | One strip: browser, changes, files, terminal, side chat, PRs | `RightPanelTabs.tsx`, `chat/RightPanelSurfaceContent.tsx` | same strip (above) | done before this lane |
| 5b | "Work" in the strip | no work tab (v1 has no Agents surface) | Agents tab (`kind: "agents"`, every subagent and work thread of the thread, PRD part3/agents.md); contracts `RightPanelKind::WorkThread` is a bot's work thread as a tab | Agents tab = this thread's work, done; `work-thread` tabs are bot home (out of scope: bot) |
| 5c | Open / close / reorder, remembered per thread | `rightPanelStore.ts` persist, `RightPanelTabs.tsx` dnd | same files (lifted) | done before this lane |
| 5d | Reopen closed tab, Cmd+Shift+T (`view.reopenClosed`), panel tabs and browser tabs with their page | `ReopenClosedViewShortcut.tsx`, `reopenClosedView.ts`, `preview/closePreviewSession.ts:44` | closed panel tabs are recorded (`rightPanelStore.ts:1229-1255`) but nothing reopens them; closing a browser tab records nothing | **slice S2** |
| 5e | Browser toggle, Cmd+Shift+J (`preview.toggle`) | `shortcuts/chatRouteCommands.ts:118-136` → `useRightPanelActions` toggle-panel | bound in the keymap, no handler (`previewActionBus` "toggle-panel" only reaches an already open Browser tab) | **slice S3** |
| 5f | `rightPanel.toggleMaximized` | `useRightPanelActions.ts:322` | no handler; v1 gives it no default key (desktop menu / user binding only) | slice S3 if cheap, else open |
| 1a | Engine + machine pill on the Browser tab | none (one engine); v1's outline Badge in the address row's leading slot names a non-default profile (`preview/PreviewView.tsx:959-967`) | nothing | **slice S1** |
| 1b | Engine + machine pill on agent browser cards | none | nothing | **slice S1** |
| 1c | Timeline screen_run rows | none | `ComputerUseHistorySection.tsx:94` shows `item.engine` when the host sets it | host never sets an engine (only one engine exists); recording engine + device per cell belongs with the engine-choice work (P3-S, PRD engines.md section 2), no READY now: nothing a person sees would change |
| 1d | Phone browser | `apps/mobile/src/features/browser/ThreadBrowserFloat.tsx` | the phone gets no preview frames (`goat2_browser_preview_card.md` slice 3, owner decision pending) | blocked on that owner decision; the pill follows the phone browser |
| 1e | Profile badge | `PreviewView.tsx:959-967` | GOAT 2 has no browser profiles (`seam/browser/browserDefaults.ts` plan D2) | not applicable |

## Choices recorded (no owner decisions taken)

- **Pill text** is the PRD's: "in GOAT browser", "in Aside", "in Ego", "in <engine>", plus " · <machine>"
  (engines.md:92,181). GOAT 1 has no engine pill, so its **look** is GOAT 1's address-row Badge (`variant="outline"`,
  full text in a tooltip, `PreviewView.tsx:959-967`).
- **Machine** = the machine this window's host runs on (fleet snapshot, `findLocalFleetMachine`): a Browser tab is this
  desktop's own `<webview>`, also for a thread on another machine, and agent cards are this machine's own threads. No
  name is shown before the host's snapshot on the open connection (the pill then names the engine only).
- **Width:** v1's badge cap (`max-w-28`) cannot hold engine + machine, and a wider pill left a normal-width panel with a
  "Search or" address field. The address-row pill therefore shows the machine name alone below a 34rem Browser tab
  (container query on `V1BrowserTab`) and the full text from 34rem up; tooltip and accessible name always hold the full
  text. Agent cards show the full text on their own line.

## Slices

| Slice | What a person sees | Red-first evidence | Verdict |
|---|---|---|---|
| S1 | Browser tab address row: "mac-studio" pill (full "in GOAT browser · mac-studio" in a wide panel / tooltip); agent browser cards: "in GOAT browser · mac-studio" line | `V1BrowserTab.browser.test.tsx` "says in the address row…" and "names only the engine…", `PreviewSessionStack.test.tsx` "says on a browser card…": failed before (no pill), pass after | light check gpt-6.1-terra xhigh APPROVE @ `996e6a48e` |
| S2 | Cmd+Shift+T reopens the last closed tab of the thread (browser tab at its page) | | |
| S3 | Cmd+Shift+J opens / closes the Browser tab | | |

NOT RUN in this lane: the packaged desktop app, full CI.

## Open fix-forward

- P2 (S1 light check): below a 34rem Browser tab the address-row pill shows the machine name only; the engine is in the
  tooltip and accessible name, not on screen. Room for both there would squeeze the address field (screenshot check).
