# macOS renderer and Part 1 measurements

## Renderer at e05fea9e5668

On an Apple M5 Pro with 15 logical CPUs, macOS 27.0 (26A5378n), the profiled threads screen exceeded the budget of 20 GPU-helper IOSurface regions. Restoring the old Button style increased both compositing layers and IOSurface regions. The hidden-animation check passed in all three runs.

Every table gives the median of three independent runs, with the minimum and maximum in parentheses. A single value means all three agreed. Samples ran serially on the shared Mac without induced load. Disk preflight initially reported 222 GB available.

### Linux-comparable renderer counts

The existing React Compiler browser project mounted the real App on the same 140-card, 11-running FakeHost fixture at 1440 × 900. Every invocation passed both files and all six tests.

```sh
pnpm --filter @goat2/web exec vitest run --project browser --silent=false \
  --maxWorkers=1 src/v1/seam/goat2/perf/threadsScreen
```

| Playwright Chromium headless shell, revision 1255 | Mac result |
|---|---:|
| Compositing layers, idle / streaming | 30 / 28 |
| Streaming layers with Button will-change disabled / all backdrop filters disabled by injected CSS | 28 / 24 |
| Streaming Buttons with will-change / elements or pseudos with backdrop-filter | 0 / 2 |
| Hidden running animations, idle / streaming | 0 / 0 |
| Unrelated running card update, commits / component renders | 1 / 52 |
| Folded launched card update, commits / component renders / row renders | 1 / 31 / 0 |

At the GOAT 1 pin `916b5ccc1b2`, `apps/web/src/components/ui/button.tsx:9` applies standing scale promotion to eligible Buttons. Its client folds launched threads under their launcher in `packages/client-runtime/src/state/launchFold.ts:74` and retains the previous shell during routine streaming at `packages/client-runtime/src/state/threadShell.ts:310`. The old-style arm below restores that Button rule on GOAT 2. Native GOAT 1 GPU and React counts were unmeasured.

### Native GPU measurements

A temporary copy of the surfaces test ran full Chrome 157.0.8103.78 headless with `--enable-gpu --use-angle=metal`. Browser-level CDP confirmed GPU compositing and the Apple M5 Pro ANGLE Metal renderer. Each sample used a fresh browser and the fixture's one text append per animation frame. The trial order was current/old/glass-off, glass-off/current/old, old/glass-off/current.

| Streaming fixture | Idle / streaming layers | IOSurface regions | Metal time per 120 animation frames, ms |
|---|---:|---:|---:|
| Shipping styles, two glass elements | 30 / 28 | 83 (83–84) | 83.61 (81.18–92.14) |
| Old Button rule restored, six eligible Buttons | 39 / 37 | 91 (91–92) | 81.73 (81.39–90.68) |
| Shipping Buttons, both glass filters disabled | 27 / 25 | 101 (101–102) | 70.95 (67.24–86.83) |

The glass-off median was 12.66 ms lower over 120 frames, about 0.11 ms per frame. The ranges overlap. Disabling glass also increased the number of mapped regions. These observations cover the composer and dropdown together.

To reproduce, apply the old rule to elements with the lifted Button's `transition-[box-shadow,scale]` class token that lack `aria-haspopup`, are enabled and lack `aria-disabled=true`. Verify six Buttons acquire `will-change: scale`. For glass-off, apply the existing test's filter override before streaming and verify zero filtered elements. Start the counter window after the streaming layer sample. Resolve the test browser's GPU PID with `SystemInfo.getProcessInfo`. Before and after 120 rAFs, sum Metal `AppUsage.accumulatedGPUTime` from `ioreg -arl -c AGXDeviceUserClient` entries whose creator PID matches exactly. Each window had two Metal records at both ends and took 2.03–2.05 seconds including sampling overhead. While streaming continues, read the IOSurface row's non-coalesced REGION COUNT from `vmmap -summary -wide <gpu-pid>`. This is a process-wide count of mapped regions. The Linux comparison used CDP layer counts. [Linux renderer measurements](goat2_perf_renderer.md)

### Sidebar threshold

In the same 140-card renderer fixture, open the settled shelf, page to the end, and scroll the sidebar's actual overflow element from top to bottom and back over 90 rAF intervals using `scrollFps` from `subagentsScale.browser.test.tsx`. Both threshold arms used Chrome with Metal. Only the trial with threshold 40 replaced the exported constant during the test build.

| Threshold | Shelf opening, commits / renders | Running card update with shelf open, commits / renders | Mounted rows after paging and scrolling | Scroll FPS | Frames over 25 ms |
|---|---:|---:|---:|---:|---:|
| 200 (shipping) | 4 / 727 | 1 / 53 | 118 | 60.0 | 0/90 |
| 40 | 10 / 1,623 | 3 / 68 | 23 (23–24) | 59.3 | 1/90 |

Both arms mounted 11 rows with the shelf closed. At this fixture size the lower threshold reduced the fully paged DOM and increased the cost of opening and updating the shelf. The shipping threshold remains 200.

## Real-host folded-child proof at fa370539a8db

The desktop client still received one card frame for a routine update to a closed launch group. With only that frame delivered during the measurement window, the real App rendered four components in all three runs. The sidebar rendered zero rows. The end-to-end zero-commit target remains open.

The real macOS debug host, the production WebSocket transport and HostClient, and the React commit hook from the existing benchmark ran on loopback. The Rust build inputs were identical between the two measured revisions. The new revision narrowed read-baseline subscriptions. Three reruns of the unmodified 140-card suite passed 6/6 each, with one commit and 51 renders for the running card and one commit and 30 renders for the folded context-usage update.

For the live proof, seed three user threads in an isolated data home. Open one and leave the second, a launcher, in the sidebar. The third has `launchedBy.kind=launch`, points to the launcher and has no task parent. Expand the group, verify the scoped child row exists, collapse it and verify the row disappears. A second socket sends a turn to the child. The Codex fake replays `simple_turn` with an additional completed assistant item before the original answer. Hold the second completion at the fake's stdout boundary until the real host has published the first excerpt, the group reads “1 thread · 1 running” and React is quiet. Release the assistant item, keeping turn completion held. The resulting card changed exactly `latestAnswerExcerpt`, `updatedAt`, `appliedSeq` and `cardSeq`. Verify the second excerpt, the closed group and eventual completed run. No model calls.

| Three runs per condition | Child card frames | Whole-App commits | Component renders | Sidebar row renders |
|---|---:|---:|---:|---:|
| All live traffic during the assistant item | 1 | 7 (3–7) | 657 (8–689) | 2 (0–2) |
| Other inbound frames buffered through the quiet window | 1 | 2 (1–2) | 4 | 0 |
| Matched quiet window before releasing the item, other frames buffered | 0 | 0 | 0 | 0 |

The unrestricted window also contained unrelated publications. In the buffered arm, the gate at the transport callback delivered the actual child's card unmodified, then replayed the held frames after reading the counters. The four renders were PreviewSessionStack, PreviewSessionStackSurface, PreviewSessionCards and AgentScreenCardsToggle. The two subscribers use `useComputerUseSessions`, whose active-run selector compares the active card objects by identity. The desktop's captured `subscribe_cards` requested `includeRemote: true` and omitted `options.foldLaunched`. The host enables per-connection suppression when that option is true. [Desktop subscription](../../apps/web/src/host/client.ts) · [Preview subscription](../../apps/web/src/v1/seam/goat2/preview-sessions/useComputerUseSessions.ts) · [Host fold](../../crates/goat2-host-ws/src/ws/push_fold.rs)

As a separate control, repeating an already-applied child rename appended a log record but changed only sequence and timestamp fields. The store suppressed its card publication before the socket, with zero child frames. That control exercises a different host path from the changed excerpt. [Store publication](../../crates/goat2-thread-store/src/store.rs)

## Packaged Part 1 demo

Pending the four train 38 squashes on origin/goat2.
