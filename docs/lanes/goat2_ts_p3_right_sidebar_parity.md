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
| 5e | Browser toggle, Cmd+Shift+J (`preview.toggle`) | `shortcuts/chatRouteCommands.ts:118-136` → `useRightPanelActions.ts:186-199` | bound in the keymap, no handler (`previewActionBus` "toggle-panel" only reaches an already open Browser tab) | **slice S2** |
| 5f | `rightPanel.toggleMaximized` | `useRightPanelActions.ts:322` | no handler; v1 gives it no default key (desktop menu / user binding only) | open (no default key, nothing a person sees by default) |
| 5g | Panel chords while a web page has focus (Cmd+W, Cmd+T, Cmd+Alt+B, Cmd+Shift+T, …) | `ReopenClosedViewShortcut.tsx:50-63,233-261` forwards them out of the guest page as menu actions | `Goat2BrowserHost.tsx` forwards only find / URL / zoom (`DEFAULT_PREVIEW_FORWARDED_SHORTCUTS`) | **slice S3**; v1 also forwards `rightPanel.toggleMaximized` and `workspace.focusNext/Previous`, which GOAT 2 has no handler for (open, with 5f) |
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
- **Reopen (S2)** follows v1 `planNextReopen` / `reopenClosedView`: newest first, a tab of a thread not known here is
  kept and skipped, one already open is dropped, a Files / file tab of a thread without a folder waits at the back
  (`defer`), and the reopened tab's thread is shown (v1 navigates to it). A Browser tab comes back as a new tab at its
  page and viewport (v1 opens a new session from the snapshot). Only a person's close is remembered: an agent closing its
  tab and the idle-tab sweep are not (v1 remembers in `closePreviewSession`, the UI close). Threads mode only (bot home
  is out of scope).
- **Browser toggle (S2)** follows v1 `togglePreviewPanel`: a panel showing a Browser tab closes; otherwise the panel
  opens on the Browser tab it last showed, else the first one, else a new one. v1 floats the closed tab into its mini
  player; GOAT 2 has no floating browser, so the tab stays in the strip. Without a built-in browser (a plain web page)
  the chord is left alone; v1 shows "Preview is desktop-only" there, which would be new text for a build nobody uses.

## Slices

| Slice | What a person sees | Red-first evidence | Verdict |
|---|---|---|---|
| S1 | Browser tab address row: "mac-studio" pill (full "in GOAT browser · mac-studio" in a wide panel / tooltip); agent browser cards: "in GOAT browser · mac-studio" line | `V1BrowserTab.browser.test.tsx` "says in the address row…" and "names only the engine…", `PreviewSessionStack.test.tsx` "says on a browser card…": failed before (no pill), pass after | LANDED `a887543b48e` (light check gpt-6.1-terra xhigh APPROVE @ `996e6a48e`) |
| S2 | Cmd+Shift+T reopens the last closed right-panel tab (a Browser tab at its page) and shows its thread; Cmd+Shift+J opens / closes the Browser tab | `rightPanel/panelKeyboard.browser.test.tsx`: 3 of 4 failed before (nothing came back / no Browser tab), 4/4 after; the 4th (agent close not offered back) guards S2's own recording | LANDED `f738f65120e` (light check gpt-6.1-terra xhigh APPROVE @ `eb4e392c8`) |
| S3 | Cmd+W, Cmd+T, Cmd+Alt+B, Cmd+B, Cmd+Alt+U and (when a closed tab can come back) Cmd+Shift+T work while a web page has focus; after Close all, Cmd+Shift+T brings back the tab that was showing first (S2 P2) | `panelKeyboard.browser.test.tsx` "Cmd+W and Cmd+Shift+T work while the web page itself has focus" and "after closing every tab…": both failed before, pass after | LANDED `9b277a26eaf` from lidge (light check gpt-6.1-terra xhigh APPROVE @ `0d581ade8`) |
| S4 | A chord forwarded from a focused page no longer acts behind an open dialog, menu or the command palette (S3 P2): it goes through the same resolver and guards as a key pressed in the app | `panelKeyboard.browser.test.tsx` "a chord forwarded from the page does not act behind an open dialog": failed on S3, passes after | fix-forward slice, no review (AGENTS.md review rules); red-first test proves it |

NOT RUN in this lane: the packaged desktop app, full CI.

## Open fix-forward

- P2 (S3 light check), fixed in S4: forwarded chords skipped the dialog / palette guard.
- P2 (S3 light check), open: the forwarded list is computed with `terminalOpen: false`, where v1 passes the live value
  (`ReopenClosedViewShortcut.tsx:233-242`). No default binding depends on it, and GOAT 2's in-app key resolution
  (`keybindingsStore.resolveKeybindingCommand`) does not pass it either; a custom binding with a `terminalOpen` clause is
  read the same way in both places.
- P2 (S3 light check), open: GOAT 2's fixed preview chords (find, URL, zoom) are listed before the layout chords, so a
  layout action rebound to one of those chords stays the preview action while a page has focus.
- Open (5f, 5g): `rightPanel.toggleMaximized` and `workspace.focusNext/Previous` have no GOAT 2 handler, so they are
  neither bound in the app nor forwarded from a page.

## Landing note

On this lane's host (cursor, 15 GB) Node's default heap limit is 2,144 MB and `tsc -p apps/web/tsconfig.v1.json`
needs 2,133 MB (`--extendedDiagnostics`), so `lane-merge.sh`'s `pnpm -r typecheck` died with "JavaScript heap out of
memory" twice on S3. S3 and later slices land from lidge.

- P2 (S2 light check), fixed in S3: Close all remembered Browser tabs after the other tabs and in strip order, so
  Cmd+Shift+T brought a Browser tab back before the tab that was showing.
- P2 (S2 light check), open: a reopened Browser tab gets its page, profile and viewport back but not its zoom or colour
  scheme (v1 `reopenClosedView.ts:81-90` restores both). GOAT 2 keeps those only in the desktop's live tab state, with
  no per-tab setting to seed before the page exists; GOAT 2's own Duplicate carries the same three.
- P2 (S2 light check), rebutted: Cmd+Shift+J with no thread selected opens the Browser on the new-thread page's own
  panel (`rightPanelThreadRef(null)`, which the new-thread page shows, as v1 keeps a panel for its draft thread).

- P2 (S1 light check): below a 34rem Browser tab the address-row pill shows the machine name only; the engine is in the
  tooltip and accessible name, not on screen. Room for both there would squeeze the address field (screenshot check).
