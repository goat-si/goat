# Terminal GPU presentation and input (T1)

## Goal and plan

On `feat/terminal-gpu-engine-t1`, keep the existing React/Electron and libghostty-vt boundary. Work only under
`apps/web/src/terminal/ghostty/` and in this log. No transport, host, mobile, mux, dependency or protocol changes.
The plan is one C3 delivery. Establish a production bundle baseline and red surface tests, separate input and
pointer handling, add a bounded output queue and visibility gates, then introduce the compositor cursor,
resize veil and retained WebGL2 presentation. Verify both backends, browser return, sizing, shortcuts and IME,
then typecheck, run ratchets, compare production bundles and request a local independent review. Publish a
draft with only `ci:web`. The coordinator owns merge.

## Baseline and audit

Observed on `deb3338fc8a7ea8a227ad40689290041c0c198ba` on 2026-12-14. Paths below are relative to
`apps/web/src/terminal/ghostty/`. The 2,434-line `surface.ts:612` writes synchronously. At
`surface.ts:747` it defers backing store resize during synchronized output, but CSS still stretches the previous
frame. The PTY notification already debounces 150 ms and flushes on release (`surface.ts:807`). Measure
network lag from dispatch. The blink loop at `surface.ts:2224` schedules a recursive 500 ms timeout.
GOAT 1 at `916b5ccc1b2` uses the same Canvas presentation and JS blink at
`apps/web/src/terminal/ghostty/surface.ts:1854-1885`. No external terminal implementation is used.

Keep the Canvas input target stable through context changes. Repaint the last complete snapshot on loss, and
refresh the GPU resources on restoration. Ghostty owns synchronized mode and the deadline for an incomplete
group must not expire just because bytes are queued locally. Preserve immediate small writes for replies and
predictive echo. Reset and dispose must discard queued work. Apply physical Hangul controls only after
interception, composition, AltGr and clipboard shortcuts. The initial bundle check measured 4,822,878 raw
and 1,420,802 gzip bytes of entry JS.

## Implementation and red-first evidence

At the base above, `pnpm --filter @goat2/web test src/terminal/ghostty/` had all 112 existing
assertion groups passing and six new failures. These included immediate consumption of the full flood,
an intermediate deadline, hidden writes, the idle blink timer, stretched sizing, and Ctrl+ㅑ / Ctrl+ㅡ
returning escape sequences. The six new Chromium cases also failed on the old production code,
including the missing driver probe and missing instanced draw.

Commit `00d2dcccd7d7584704973e96835960c490a87f25` separated input, pointer and mouse helpers.
`surface.ts` loads `presentation.ts` alongside the terminal font. The existing `renderer.ts` stays
unchanged. `webglRenderer.ts` keeps a preserved drawing buffer, hashes only candidate rows, compares
equal hashes against retained immutable rows, and submits instanced quads. `webglAtlas.ts` packs
glyphs and wide pairs into a bounded texture. For shaping, decorations, selection, backgrounds and
Powerline seams it rasterizes a complete row with the reference painter and uploads tiles. This trades
some CPU work for shared layout behavior. The cursor uses the same painter for a single-cell canvas
with a CSS opacity animation. The pointer target survives both context loss and restoration.

`outputPacer.ts` accepts the first small write immediately, then shares a 16 KiB UTF-8 budget among
writers. Large backlogs and returns permit 256 KiB bursts. Only pending hidden work schedules a 200 ms
timer. A return holds presentation until the backlog observed on return has drained. Reset replay still
uses the core's existing synchronous PTY-reply suppression. A synchronized resize waits to call
`core.resize` because that call itself ends synchronized mode. Resize feedback follows dispatch by
120 ms and expires after one second. A null shared grid means there is no network size to compare.

Commit `f521b1d9c6bc6721e4077a64ed0fd81f8115f5b4` added explicit guards and moved the pinned canvas
out of layout. The old one-canvas assertion failed with two on Canvas fallback. The browser test at
`apps/web/src/terminal/terminalIdleSuspend.browser.test.tsx` now verifies exactly one input target,
one cursor, at most one GPU canvas, their total, and zero canvases on suspension. The 1.25 DPR pixel
comparison first found 422 differences at the underline. Retaining the original rounding phase and
nominal CSS height reduced that count to zero. Light and dark captures were inspected with a Korean
prompt, Japanese text, Powerline, emoji and a block cursor.

## Measurements

The first static import exceeded the terminal drawer first-frame gzip ceiling by 1,798 bytes.
`node apps/web/scripts/check-entry-bundle.mjs --report <report>` passed on `f521b1d9c6` with
4,822,878 raw / 1,420,806 gzip entry bytes. The two entry module lists and their rendered sizes
matched the base exactly. Gzip differed by four bytes. The separate presentation chunk was 13,393
raw bytes. Threads with the drawer open used 2,957,737 gzip bytes against the 2,960,000 ceiling.
The browser-perf return probe on `00d2dcccd7` reported 512 KiB of output, 0 KiB resent when kept,
512 KiB resent after eviction, one resubscription and zero long tasks in either return.

## Local verification

The implementation through `f521b1d9c6` passed the following local checks.

- `pnpm --filter @goat2/web test src/terminal/ghostty/` passed 122 tests in eight files.
- `pnpm --filter @goat2/web test:browser src/terminal/ghostty/` passed 31 tests in three files.
- `pnpm --filter @goat2/web test src/terminal/ src/components/ThreadTerminalDrawer.test.ts` passed 193 tests.
- `pnpm --filter @goat2/web test:browser src/terminal/ src/components/ProviderAuthTerminal.browser.test.tsx`
  passed 45 tests including suspension and remount.
- `pnpm --filter @goat2/web test src/perf/terminalReturn.performance.browser.test.tsx` exited 1 with
  no files selected. The package's test alias selects only unit projects. The actual runner
  `pnpm --filter @goat2/web test:browser-perf src/perf/terminalReturn.performance.browser.test.tsx --reporter=verbose --silent=false`
  passed again on `f521b1d9c6` with the same 512 / 0 / 512 KiB results and zero long tasks.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `node apps/web/scripts/check-web-flat.mjs`,
  `node --test apps/web/scripts/check-web-flat.test.mjs` (11 tests), scoped `pnpm lint:oxlint` and
  `node scripts/check-discipline.ts origin/goat2 HEAD` passed. The largest changed file was 975 lines.
  The test harness moved to the test folder after the seam audit identified a test-only export in product
  code. Guarding resources and joining paced parts cleared the remaining ratchets.

Chromium exercised real WebGL2 shaders with a test-only override of the driver admission probe.
Software rejection was checked separately. The first recovery test dispatched synthetic events. A stronger rerun used
`WEBGL_lose_context` to lose and restore the actual Chromium context, wrote output while on Canvas and
verified that the retained row survived recovery (seven of seven engine browser tests passed).
NOT RUN: native hardware GPU throughput comparison against other terminals, packaged Electron with a live
PTY, a physical Korean IME and OS-level idle CPU sampling. Browser tests cover synthetic composition, render
calls and timer scheduling. The return benchmark measures history traffic and long tasks, not GPU throughput.

## Independent review and follow-up

The local Claude Opus 5-5 (high) C-gate reviewed the range `deb3338fc8a7..00d2dcccd7d7` read-only.
Verdict PASS with no P0 or P1. The reviewer verified the input/selection moves against the base and
found all 49 former surface test titles. The review predated the following changes.

- On `69ddb4a1e8` with the bitmap isolation change, four new unit cases and two browser cases reproduced
  the cursor going dark during typing, a selection silently changing to replacement text, 2,080,768 queued
  UTF-16 units during timer throttling, missed hidden grid resend and indefinite synchronized output.
  `859ea4dae1ff25376b4db8144cba2ed791e2f6d5` resets the running CSS animation on activity, checks
  selection text around deferred writes with the drawer's 3,000-cell limit, and drains excess hidden
  work in bursts on incoming writes above 1,048,576 queued UTF-16 units. The 500 ms watchdog drains
  the tail already received at its deadline before recovery. New arrivals cannot postpone recovery.
  Minimized sessions can resend their grid without drawing.
- The intermediate suspension test edit was withdrawn. `apps/web/src/terminal/drawerGrid.ts:22` and
  `apps/web/e2e/mux-spaces.spec.ts:239-257` expect one public interaction canvas per pane.
  `bitmapLayer.ts` isolates cursor and GPU bitmaps in private shadow roots. The original suspension
  tests passed unchanged. The demo-host Playwright tests for OSC title, split inheritance, focus,
  reconnect, notification and exit in `e2e/mux-spaces.spec.ts` passed, two of two with one worker.
- The driver rejection list deliberately retains Mesa as requested, including hardware-backed Mesa.
  Accelerated glyphs on macOS have an extra low-opacity coverage pass. The Canvas fallback retains
  its original text weight. Korean Ctrl deliberately emits legacy ASCII controls, including in Kitty
  mode. The host may evict contexts under pressure. Each can recover through the Canvas path.
  Full-screen styled output still pays the shaped-row rasterization cost. No speedup over a native
  terminal is claimed from this browser test.

## Delivery checks

On `859ea4dae1`, rerunning the commands above passed 126 Ghostty unit tests, 31 Ghostty browser
tests, 197 broader terminal unit tests, 45 broader browser tests, the browser-perf return case,
workspace typecheck, ratchets, scoped oxlint and discipline. The return numbers remained 512 / 0 / 512
KiB and zero recorded long tasks. Both production bundle reports had the same 1,672 entry modules,
4,822,878 raw bytes and 1,420,802 gzip bytes. Presentation is a separate 13,959-byte raw lazy chunk.
The open-drawer route measured 2,957,756 gzip bytes, inside its 2,960,000 budget.

`pnpm --filter @goat2/web exec playwright test e2e/mux-spaces.spec.ts e2e/terminal-panel.spec.ts --grep 'OSC title|terminal states: reconnecting|a terminal tab draws its output' --workers=1`
passed three of three on the isolated demo host. Vite logged a ResizeObserver notification during
the right-panel transition. The terminal still occupied the expected area in both layouts.
The same panel test logged the same notification and passed with the baseline `deb3338fc8a7`
`surface.ts` restored for that isolated run. The working copy was then verified against the delivery
commit. Only the log changed after these checks. Merge remains with the coordinator.
