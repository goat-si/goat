# Part 4 P4-E: webview warm-set cap and hibernation poster

## Goal
Fewer live background `<webview>` guests (renderer processes and GPU IOSurfaces) without losing browsing state,
agent automation or visual continuity: at most 3 warm idle guests, idle guests sleep after 90 s, and a woken tab
shows its last redacted frame until its page is back. Hidden UI layers stop holding GPU surfaces.

## Baseline & Audit Evidence
Baseline `origin/goat2` 9c58a4f523 (2026-12-09).
- Inferred from code: the warm set lives in the web app, not desktop:
  `apps/web/src/v1/seam/goat2/browser/browserWarmSet.ts` (cap 6, TTL 240 s), consumed by `Goat2BrowserHost.tsx`,
  which folds visible surface, capture activity, recordings, loading, audio, downloads, PiP, unresponsive, capture
  and controller into `protected`, and agent tabs into `agentOwned`.
- Inferred: hibernation already existed (renderer reserve -> begin -> stop recording -> finish; desktop
  `TabLife.ts` reservation, guest destroyed on finish). No poster existed: a woken tab showed a blank guest.
- Inferred: a hidden guest only paints while it holds browser-surface activity (`usePreviewBridge.ts`
  createCaptureActivity), and that activity also protects the tab, so a published capture during hibernation
  would cancel its own hibernation and loop.
- Inferred: GPU layers kept while hidden: `ComposerBannerStack.tsx` collapsed stack (`transform-gpu
  will-change-transform` while `invisible`), `ZoomIndicator.tsx` (mounted opacity-0 `backdrop-blur` per browser
  tab), `V1PullRequestsRow.tsx` row actions (opacity-0 `backdrop-blur-xs` on every row). Global glass utilities in
  `index.css` are already switched off for opaque/reduced transparency; dialogs and sheets mount only when open.

## Decisions
- Cap 3 / TTL 90 s (owner brief). Protection rules unchanged; tests pin them.
- The poster is taken inside the begun idle-close reservation (new IPC `desktop:preview-capture-idle-poster`,
  `Manager.captureIdleTabPoster`), so no agent step or other capture reaches the tab meanwhile. Main gates it on
  `TabLife.activeIdleCloseGuest`, http(s) only, not a sign-in/payment host.
- Privacy is fail closed and reuses the one secret ruleset: the screenshot redaction pipeline runs, and
  `CaptureRedaction.sensitive()` (any field or text the ruleset hid, text past the budget, any frame not verified and
  shown, a sign-in/payment subframe, a navigated frame) makes the poster null instead of a masked poster.
- The poster capture is quiet (`startFrameCapture` quiet + allowClosing, poster path only): publishing
  `capturing` would protect the tab and cancel the hibernation. The renderer makes the guest paint for it with a
  local flag in `HostedBrowserWebview` that is not surface activity.
- Poster = JPEG <= 640 px wide, <= 256 KiB, validated in the renderer (`browserTabPosters.ts`), kept only when
  the hibernation committed, drawn over the woken guest until it stops loading, fails its main frame or the person
  presses in it; forgotten when the tab closes.
- `TabLife.ts` stays under the 1000-line ratchet by reusing `activeIdleCloseGuest` in `finishIdleTabClose`
  (same checks).
- PR row actions keep keyboard focus (no `invisible`): only the blur turns off while transparent.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part4_p4e_webview_warmcap_poster | P4-E lane | warm set, poster, hidden GPU layers | 7ae1304620 (2026-12-09) |

- Review round 1 (read-only, Grok 4.7, on c39cc1f061): no P0. P1: the poster ignored the automation secret
  fence, so an agent-filled secret the static ruleset misses could be kept in a poster. P2: the paint wait and the
  capture had no bound inside the begun reservation. P3: the PR row blur faded. Fixed in 7ae1304620: a tab with any
  fence or taint record gets no poster, every secret filled this session is matched (a match means no poster), paint
  wait 500 ms, capture deadline 8 s, blur turns off after the fade.
- Review round 2 (same reviewer, on 7ae1304620): no P0/P1; all three round-1 findings confirmed fixed.

## Verification Proofs
On 7ae1304620 (observed now; earlier runs on 80e915f51e/c39cc1f061 agreed):
- Failing first: warm-set tests failed 5/8 on the old constants (cap 6, 4 min); desktop poster tests failed on the
  stashed old implementation (`sensitive` missing, `IDLE_POSTER_MAX_WIDTH` export missing). All pass after.
- `pnpm --filter @goat2/desktop typecheck` exit 0; `pnpm --filter @goat2/web typecheck` exit 0.
- `apps/desktop: pnpm test` -> 1189 tests, 0 fail, 5 skipped (pre-existing skips). The filled-secret echo test fails
  with the secret pass-through removed.
- `apps/web: vitest --project unit src/v1/seam/goat2/browser src/v1/browser src/v1/seam/goat2/forge` -> 48 files,
  307 tests passed.
- `pnpm check:ratchets` pass (file-lines-over-1000 14/14); `node scripts/check-discipline.ts origin/goat2 HEAD`
  -> 0 findings.
- NOT RUN: Electron app run on macOS (real poster pixels, GPU/IOSurface memory before/after) - this lane machine is
  Linux without the packaged app; Playwright/browser-project vitest suites; Rust (no Rust touched).

## Open Gaps
1. Measure renderer/GPU memory with 6+ idle tabs on macOS before/after (packaged Dev app) and attach numbers.
2. Confirm on macOS that the quiet poster capture of a hidden guest paints (renderer paint flag) and is not
   frozen mid-capture; a failure only means no poster (null), never a stuck hibernation.

## Wave 2 (2026-12-09): GPU surfaces, close cleanup, PERF-P1-05 launch paging

Baseline `origin/goat2` fa78adffd9. Branch `goat2_p4e-gpu-webview-paging`.

### Audit (observed now unless marked)

- Warm cap 3, idle TTL 90 s and the redacted poster are on the baseline (#4701, memory tiers #4810); their tests are
  in `browserWarmSet.test.ts`. Not changed again.
- Close cleanup: `forgetShown` (`Goat2BrowserHost.tsx`) is the only path that drops a tab from `shown`; it forgets
  the poster, show request, hibernated flag, scroll and hibernation defaults. No leak found; no test covered it.
- PERF-P1-05: host card frames carry `children: ChildCounts` (counts only) and are per-card deltas with cursor
  resume; the wire launch fold was retired in #4637 because no client used it. The unbounded step was the web
  sidebar's "+N more", which switched a launch group from 5 rows to every launched thread in one click (a 500-thread
  launch mounted 500 rows). Children are already sorted needs-you, running, then finished
  (`sortLaunchGroupChildren`), and children that need attention are shown on top of any cap. The phone list
  (`apps/mobile`) flattens each launched thread into its own row of a virtualized list, so "+N more" there mounts only
  visible rows (inferred from `threadListV2LaunchFold.ts`); not changed.
- GPU surfaces: `vmmap` cannot read any process from a GOAT shell on the lane Mac (Developer mode off, no sudo; it
  hangs even on a `sleep` child). Measured instead in Chrome 157 headless with `--enable-gpu --use-angle=metal`
  (the same browser as the PERF-P0-04 measurement), on the `threadsScreenSurfaces` world (140 cards, open running
  thread streaming one append per frame, 1440 x 900), after 120 frames: CDP `LayerTree` layers and compositing
  reasons, and a browser-level `Tracing.requestMemoryDump` (memory-infra): the GPU process's
  `gpu/shared_images` mailboxes (IOSurface-backed on macOS Metal) and the page renderer's `cc/tile_memory` tiles.
  A local probe (temporary vitest config and test, not committed), each sample a fresh browser:

  | Page (one CSS change each) | GPU shared images | Raster tiles | Layers (drawing) |
  |---|---:|---:|---:|
  | blank page (app hidden) | 48 | 28 | 4 (2) |
  | threads screen, baseline (3 runs) | 81 / 81 / 82 | 54 | 23 (16) |
  | sidebar running spinners removed | 69 | 44 | 16 (9) |
  | thread details card hidden | 68 | 47 | 17 (12) |
  | sidebar list hidden | 70 | 45 | 16 (9) |
  | timeline hidden | 61 | 39 | 16 (11) |
  | popup root 0 x 0 (composer layer 1440x900 -> 911x111) | 81 | 54 | 23 (16) |
  | scroll-area masks off | 80 | 53 | 21 (15) |
  | **this branch** (3 runs) | **73 / 74 / 74** | **50** | **19 (14)** |

  The composer's z-30 layer covers the viewport because Chrome merges the viewport-sized popup root
  (`popupRoot.ts`, fixed, z-index 1000) into it; its empty tiles are not allocated, so shrinking it saves nothing
  and was not changed. The six 14 px running spinners each hold a composited layer (12 shared images); removing them
  changes the sidebar, so they stay.

### Decisions

- The inline thread details card's scroll viewport does not scroll until Base UI marks it as overflowing
  (`data-has-overflow-x/-y`): Chrome composited it as a scroller over the timeline although nothing overflowed
  (scroll size = client size, 278 x 212). Seam CSS in `apps/web/src/v1/seam/v1-entry.css`, `!important` because Base
  UI sets `overflow: scroll` inline. Scoped to the inline card: menus and popovers keep their scroll container, so a
  wheel over a short menu never scrolls the page behind it. No visual change (nothing overflows while it applies).
- "+N more" on a launch group adds 50 launched threads per press (`LAUNCH_GROUP_PAGE_COUNT`, the sidebar sections'
  page size) instead of all of them; pages last while the group stays open, a collapse resets it (owner rule
  2026-12-05 unchanged). GOAT 1 shows every child at once (`useLaunchGroups.ts:118-119` @ 916b5ccc1b2).
- No host, contract or client change for PERF-P1-05; `host-core-src-lines` net 0.

### Verification Proofs (Wave 2)

- Red first: `sidebarShowMoreReset.test.tsx` "pages its launched threads 50 at a time" failed on the baseline (one
  click listed 130, expected 55); `threadsScreenSurfaces` "details card scrolls only while its content overflows"
  failed on the baseline (`overflow-y: scroll`, expected `hidden`); its overflow half passes on the baseline too,
  so it is a valid guard. `Goat2BrowserHost.test.tsx` close test passes on the baseline (no bug) and fails when
  `forgetBrowserTabPoster` is removed from `forgetShown`.
- Green on b61f4d54e2 (observed now): `pnpm --filter @goat2/web typecheck` and `pnpm --filter @goat2/desktop typecheck`
  exit 0; `pnpm check:ratchets` pass; `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings; `apps/web` unit `src/v1/seam/goat2/browser`,
  `src/v1/browser`, `src/v1/seam/goat2/sidebar`: 49 files, 346 tests pass; browser project
  `src/v1/seam/goat2/sidebar` and `src/v1/seam/goat2/perf/threadsScreen*`: 7 files, 21 tests pass.

### Timeline breakdown (A-Gate round 1 asked for it; observed now on b61f4d54e2, same probe)

| Timeline change (one CSS rule each) | GPU shared images | Raster tiles | Layers (drawing) |
|---|---:|---:|---:|
| none | 74 | 50 | 19 (14) |
| timeline hidden | 52 | 36 | 11 (8) |
| animations and transitions off | 74 | 50 | 19 (14) |
| sticky and fixed made relative | 75 | 50 | 19 (14) |
| will-change off | 74 | 50 | 19 (14) |
| transforms off | 75 | 50 | 19 (14) |
| contain / content-visibility off | 76 | 50 | 19 (14) |
| opacity forced to 1 | 73 | 50 | 19 (14) |
| filters off | 74 | 50 | 19 (14) |
| clip-path off | 73 | 50 | 19 (14) |
| masks off | 68 | 44 | 17 (13) |

The only mask is GOAT 2's 40 px bottom fade on the timeline scroller (`apps/web/src/v1/seam/v1-entry.css`,
`[data-goat2-timeline-root] .messages-timeline-scroll`, from d4751eb9fb). A mask on a composited scroller makes Chrome
draw it through an offscreen surface: 6 shared images and 2 layers. Replacing it with a gradient overlay in the canvas
colour looks the same over a plain canvas but no longer fades the scrollbar or content with its own background, so it
is a visual change and left to the owner. The rest of the timeline (about 16) is its live scrollport while it streams.

What remains on the threads screen against a blank page (48): the timeline scrollport and its fade (about 22), the six
running sidebar spinners (12, one composited layer each), the sidebar scrollport. None of it goes without changing
what the screen shows.

NOT RUN: live macOS `vmmap` IOSurface region count on this head (DevToolsSecurity disabled on the lane Mac; `vmmap`
hangs on every process from a GOAT shell). The brief's 63 -> <=40 regions is therefore not verified, and on the
proxy above it is not reached: Chrome shared images are not `vmmap` regions (blank page 48 against 25), so no
region number is claimed. NOT RUN: packaged Electron app; desktop tests (no desktop code changed); Rust (none changed);
full CI.

## Open Gaps (Wave 2)

1. GPU surfaces 63 -> <=40 `vmmap` regions: open. Owner options: run `vmmap` on this head from a shell with developer
   tools access; decide on the timeline's bottom fade (mask, 6 shared images) and on the running sidebar spinners
   (12).
2. Phone launch groups: "+N more" still lists every child (`launchFold.ts:350` showAll), in a per-row virtualized list,
   so the mount stays bounded; the list model is not paged.

### Reviews (Wave 2)

- A-Gate round 1 (Grok 4.7 xhigh, read-only, on b61f4d54e2): BLOCK, one P1: the GPU proxy does not show
  63 -> <=40 `vmmap` regions, and the timeline had not been broken down. Answered in ca991cb99c: the timeline
  breakdown above, no region number claimed, the target left open with a NOT RUN line. P2/P3 fixed the same way:
  green proofs and NOT RUN lines recorded, the test's leftover poster forgotten, the paging comment corrected.
- C-Gate round 1 (Grok 4.7 xhigh, read-only, on b61f4d54e2): PASS, no P0/P1. P2s:
  - "+N more" named the whole remainder while a press reveals 50: it now names the next page,
    `min(hidden, 50)`, like the sections' "Show N more" (`Goat2SidebarLaunchGroup.tsx`; tests updated).
  - Known limit, kept: Base UI re-measures the details card's overflow when the viewport box resizes, not when its
    content does (the lifted `ThreadDetailsCard.tsx` ScrollArea does not set `observeContent`). The card grows with
    its content, so growth re-measures, except when the card already sits at its height cap (835 px at 1440 x 900)
    with content that exactly fits, or content grows wider after mount. Then the idle rule keeps the viewport
    unscrollable until the next resize of the viewport. A plain `overflow: auto` does not drop the layers (81 shared
    images, 23 layers on the probe), so only `hidden` saves them.
