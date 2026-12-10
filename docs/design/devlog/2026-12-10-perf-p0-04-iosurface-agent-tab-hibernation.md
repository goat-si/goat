# PERF-P0-04 threads-screen layers and idle agent-tab hibernation (Lane C)

## Goal

Two remaining desktop GPU/memory bottlenecks confirmed by the P4-E audit (cc-01, 2026-12-10):

1. PERF-P0-04 (docs/backlog/P0.md): GPU surfaces on the threads screen with no webview open, 63 IOSurface regions
   measured, target <= 40. Remove compositor layer promotions that are not needed, with no visual change and no loss of
   smooth scrolling.
2. Agent-owned browser tabs sat outside the warm cap (`DEFAULT_BROWSER_WARM_SOFT_CAP = 3`) and stayed awake until closed,
   up to `MAX_AGENT_TABS = 24` live renderers. Let idle agent tabs hibernate (URL, scroll, zoom, redacted poster kept) and
   wake when the agent or the person comes back, while a tab an agent is still driving, or one that is visible,
   capturing, loading, playing audio or in PiP, stays awake.

## Baseline & Audit Evidence

Baseline `origin/goat2` 31e6027c777. Lane machine: Linux (lidge), no macOS `vmmap`.

Layer-promotion hotspots on the threads screen (observed in code, attributed by measurement below):

- `apps/web/src/v1/index.css:977-983` `visible-animate-sidebar-spin` (stepped transform animation) and
  `apps/web/src/v1/lib/visibleAnimation.ts:13-17` (`will-change: transform` while running), used by the working-row
  spinner at `apps/web/src/v1/components/sidebar/SidebarThreadRow.tsx:1163,1421`: one compositing layer per visible spinner.
- `apps/web/src/v1/seam/v1-entry.css:221-225`: the timeline's 40px bottom fade as `mask-image` on the composited
  `.messages-timeline-scroll`: Chromium draws the timeline through an offscreen surface (2 extra layers).
- `apps/web/src/v1/index.css:1033-1085` `live-activity-focus`: the active work row's shimmer (mask plus stepped transform
  animation with `will-change`), 3 layers while a work row is active (`TimelineRowParts.tsx:48`).
- Already handled by earlier waves: Button `will-change` (9decaf8bcf), receding rows dimmed by parts, the collapsed
  composer banner stack, glass `backdrop-filter` off in solid/reduced transparency, the details card's idle scroller.
- Inherent: the timeline and sidebar scrollports.

Agent-tab boundary (observed): `browserWarmSet.ts:65` kept every `agentOwned` tab outside the cap;
`Goat2BrowserHost.tsx:587,613,626` skipped them in deadlines and hibernation gates. On desktop `Manager.ts:106-107`
`mustStayAwake = automation.isAgentTab(tab)` (any open agent tab) gated `TabLife.ts` `reserveIdleTabClose` and
`finishIdleTabClose`. Hibernation is `closeTabUnlocked`, which drops the tab from the store, and `AutomationPorts.ts`
then finalized the agent tab as closed: an agent tab could not have slept without the agent losing it, and nothing could
wake it. `closeFinishedAgentBrowserTabs` already closes background agent tabs that are known idle when their run
finishes, so the tabs that lingered are the ones visible or busy at that moment, and those of a thread that was not
running (a screen cell run from outside a turn).

## Decisions

PERF-P0-04 (web, commit c3b74035632):

- Timeline fade: `mask-image: none` on the scroller (also keeps v1's `topbar-scroll-fade` mask off, as the seam rule did)
  and a `::after` gradient from transparent to `var(--background)` over the bottom 40px of its positioned parent
  `[data-assistant-citation-viewport]` (same box). The timeline sits on opaque `bg-background` in every theme, and the
  macOS glass material keeps `var(--background)` under the chat column, so this draws the mask's pixels. The minimap
  (`z-40`) stays above it; it takes no pointer events.
- Sidebar spinner: one 10 Hz timer turns every visible spinner through its inline `rotate`: v1's 16 angles in v1's
  shared phase (`synchronizeSidebarSpinner` set start time 0), armed only while a spinner is on screen, the window is
  visible and motion is not reduced. Adapted lift of `sidebarSpinner.ts`, recorded in `scripts/v1-lift.d/sidebar.txt`
  with `docs/parity/sidebar-spinner-steps.md`.
- Rejected: a CSS `@property` angle animation. It drops the layers too, but Chromium services it every frame: 247
  style recalculations and 140 ms of main-thread task time per idle 4 s, against 14-17 ms with the compositor animation.
- Not changed: the work-row shimmer (two counter-moving masked spans; only present while a work row is active).

Agent-tab hibernation (desktop and web, commits f1365165613, aa02ec7c26c, 59358a33ad3):

- Web: `browserWarmSet.ts` treats an agent's tab like any tab; the known-idle rule still keeps tabs of a running thread
  warm. `Goat2BrowserHost.tsx` handles a new `wake` request (a new show request if the tab is shown, else
  `closeTab` so the agent hears it is gone), `forgetShown` closes a hibernated tab on the desktop (it has no guest whose
  unmount would), and an agent tab opened without a profile is pinned to the default profile of its open.
- Desktop: `AutomationAgentTabSleep.ts` owns the rules. `keepAwake`: a step or open in flight, a live CDP lease or
  held input, a step within 90 s (the renderer's idle time), the person or a remote takeover in control, emulation or
  routes set, a secret-fill fence, a guest in an ephemeral or unknown partition (an incognito session ends with its last
  guest). TabLife's idle close asks `keepFromIdleClose` (falls back to `mustStayAwake`; throttling and freezing keep
  today's rule) and calls `onIdleClose` while the tab is still in the store.
- A sleeping agent tab keeps its record (same ref and generation) and its last state for `list_tabs`. `serveRequest`
  (`ScreenRelay.ts`) wakes it before every op except close and waits within the cell's deadline. Until the woken page
  settles every step is refused `unavailable` (retryable), so nothing acts on a blank or loading document. The reload
  bumps the surface generation (reset `opened`). A woken guest in another partition than the one the tab slept in closes
  the tab. Closing a sleeping tab, by the agent or the person, ends it without waking.
- GOAT 1 has no idle hibernation of agent tabs (reviewer: v1 `apps/web/src/browser/ElectronBrowserHost.tsx:243-261`
  mounts agent webviews as sessions, `:293-309` only parks painting when work ends @ 916b5ccc1b2).
- Line ratchets: `AutomationPorts.ts` 983 lines, `TabLife.ts` exactly 1000.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_perf-p0-04-iosurface-agent-tabs | Lane C | threads-screen layers, agent tab hibernation | see PR (2026-12-10) |

## Verification Proofs

Measured in headless Chromium on Linux (CDP `LayerTree`), the `threadsScreenSurfaces` world (140 cards, 11 running, open
thread streaming), three rounds each, same values every round:

| Variant | Layers idle | Layers streaming |
|---|---:|---:|
| baseline 31e6027c777 | 23 | 20 |
| timeline mask off / overlay instead | 18 / 19 | |
| work-row shimmer on a custom property (not shipped) | 20 | |
| sidebar spinners on a custom property | 16 | |
| this branch (overlay + stepped spinners) | 12 | 4 |

- Fade parity: the overlay against the old mask, 1159 x 120 band at the timeline bottom: 0 differing pixels in Light and
  in Dark (`threadsScreenSurfaces.browser.test.tsx`).
- Main thread, idle threads screen with 6 spinners on screen: 93-141 ms of task time per 4 s (14-17 ms before): each
  step repaints and commits the sidebar layer; the compositor no longer produces a frame per vsync for them. Whole-browser
  CPU on the demo scene with one spinner in view: about 4.5% of a core against 1-2.5% (noisy). While a thread streams the
  page paints every frame anyway.
- Red first: the spinner and fade tests failed on the baseline (no spinner marker/CSS animation still running, mask still
  set); `Goat2BrowserHost.agentTabs.test.tsx` failed 4/5 on the baseline web code (the driven/visible guard passes on
  both); the TabLife `keepFromIdleClose` test failed on the baseline; `AutomationAgentTabSleep.test.ts` fails on the
  baseline (API absent).
- Green on the branch head: `pnpm -r typecheck` exit 0; `apps/desktop: pnpm test` 1411 tests, 1401 pass, 5 fail, 5
  skipped, including the desktop boot bundle budget; the 5 failures are `src/updates/applyVerifiedUpdate.test.ts` swap
  tests, files identical to the base and outside this lane (not touched: `apps/desktop/src/updates/`). `apps/web`
  unit + unit-compiled on the touched folders (browser, sidebar, threads, preview-sessions): pass except
  `projectSettingsMenu.test.tsx`, which passes alone (3/3) and failed only under the parallel run. Browser project
  `threadsScreenSurfaces` 6/6; e2e `boards.spec.ts` "a working row shows v1 desktop's spinner alone" pass.
  `pnpm check:ratchets` pass; `pnpm check:i18n` 0 problems; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: macOS `vmmap` IOSurface region count (Linux lane machine), so the 63 -> <= 40 target is not verified; packaged
  Electron app with real agent tabs sleeping and waking (poster, profile, egress on the reload); Windows; full CI.

### Reviews

- Round 1 (Codex `gpt-6.1-terra` xhigh, read-only, on f1365165613): BLOCK. P1: an agent tab without a profile could wake
  in another default profile. P1: the sleep ended when a guest appeared, before its page settled, so a concurrent step
  could act on a blank page. P2: a timed-out wake left its entry, so later steps never asked again; destroy did not
  release waiters. Fixed in aa02ec7c26c.
- Round 2 (same reviewer, on aa02ec7c26c): PASS, no P0/P1. P2: a short step that timed out released longer waiters; fixed
  in 59358a33ad3 (the wake is marked to be asked again instead). P2 kept: a disposed port's pending wake ends on its own
  timer (bounded by the cell deadline).

## Open Gaps

1. PERF-P0-04 on macOS: run `vmmap -summary` on the GPU process (developer tools access) on this head; the Linux layer
   count is a proxy, not IOSurface regions.
2. The work-row shimmer (`live-activity-focus`) still holds 3 layers while a work row is active.
3. Packaged-app proof of an agent tab sleeping and waking (posters, partition check, loopback egress on the reload).
