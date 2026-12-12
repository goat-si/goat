# Perf-R1: timer-free idle renderer memory reclaim and main-process compile cache

## Goal

A long-lived GOAT 2 desktop window gives back JS heap, Blink (Oilpan / PartitionAlloc) memory and decoded WebCache
resources once the person has moved on (switched thread, closed a panel, a stream went idle, the window hid), without
a polling timer, without GC pauses while they work, and without ever reaching a guest <webview>. Separately, the
Electron main process reuses V8 code for its lazily loaded chunks across launches through Node's module compile cache.
Pure TypeScript/Electron: no Rust, no new dependency.

## Baseline & Audit Evidence

- Baseline: goat2 at 05487db1df (2026-12-11). Lane head before this work had no idle reclaim and no compile cache
  (observed: no enableCompileCache, getBlinkMemoryInfo, getResourceUsage or HeapProfiler.collectGarbage under
  apps/desktop/src at 05487db1df).
- apps/desktop/src/main.ts loads the subsystem chunk with import("./mainSubsystems.ts") at top level (SB-02); the boot
  chunk dist/main.js is 139 KiB with 12 lazy chunks (observed: node scripts/bundle-main.ts --report).
- apps/desktop/src/main.ts and preload.cts were 980 and 969 lines against the 1000-line ratchet, so the logic lives in
  new modules and each of those files gained only wiring (now 996 and 988).
- Observed on the baseline, unrelated: apps/desktop/src/updates/applyVerifiedUpdate.test.ts has 5 failures on this
  Linux machine (37 pass / 5 fail with the change stashed), so the full desktop suite reports them on both.

## Decisions

- Controller lives in the main process (apps/desktop/src/window/idleMemoryReclaim.ts, pure, injected clock). It holds
  0 timers at rest; a candidate event (thread-switch, panel-close, stream-idle, window hide/minimize, blur) arms one
  one-shot timer (20 s visible, 30 s hidden), later candidates restart it. Input only records a time; the armed timer
  checks it when it fires and postpones itself to 10 s after the last input (recordUserInput never arms). Lazy
  postponement keeps mouse moves from churning timers. (lead, from the spec)
- Gates: unused JS heap >= 12 MiB, heap growth over the baseline >= 16 MiB, Blink growth >= 4 MiB, reclaimable
  WebCache >= 4 MiB. The baseline is the lowest reading since the last full reclaim (ratchets down with natural GC)
  and is reset to the post-reclaim sample. A WebCache-only gate clears only the WebCache: no GC pause and no
  cooldown. (lead; flagged to the reviewer, not objected to)
- Cooldown after a full reclaim: clamp(30 s, round(durationMs * 500), 5 min). A candidate inside the cooldown arms for
  its end. A GC that could not run keeps baseline and deferral and waits the minimum 30 s. (review P2, fixed)
- Hidden while a turn streams: WebCache only, the full reclaim deferred; stream-idle is itself a candidate. Input or a
  new candidate arriving while the sample is out cancels the GC and starts the quiet window again. (review P2, fixed)
- Full reclaim = HeapProfiler.collectGarbage over the window's own webContents.debugger (V8 full GC, unified heap
  traces Oilpan), attached and detached around the call, left alone if another part of the app holds it. No
  --js-flags / --expose-gc switch anywhere, so no guest partition gets a GC hook. (lead)
- Samples come from the trusted page's preload: goat2:renderer-memory-probe -> goat2:renderer-memory-sample with
  process.getHeapStatistics / getBlinkMemoryInfo (KB, converted to bytes) and webFrame.getResourceUsage (size -
  liveSize). Accepted only from the probed window's own top frame, while main.ts trustedInvoke trusts it, for an id
  main asked for; 5 s probe timeout. The preload registers the probe and exposes goat2Desktop.noteRendererActivity
  only to a page main trusts; guestPreload.cts is untouched. (lead)
- Web signals: apps/web/src/host/desktopIdleReclaim.ts, mounted in WorkspaceCardSync; it selects "any thread running"
  only when the bridge exists, so the browser build pays nothing.
- Kill switch: GOAT2_RENDERER_IDLE_RECLAIM=0 (logs once, attaches nothing).
- Compile cache (apps/desktop/src/runtime/compileCache.ts): main.ts enables it right after app.setPath("userData")
  and moved import("./mainSubsystems.ts") just below it, so the subsystem chunk is compiled with the cache on. Folder:
  ~/Library/Caches/<bundleId>/node-compile-cache/<version>-<commit> on macOS, <userData>/node-compile-cache/<key>
  elsewhere. NODE_COMPILE_CACHE set: enableCompileCache() without a folder (the person's folder wins). AppImage
  (APPIMAGE set): skipped, its mount path changes at every launch and is part of every cache key (review P2, the
  reviewer reported GOAT 1 does the same). Other versions' folders unused for 7 days are pruned after the first paint;
  the current folder's mtime is refreshed each launch.
- Warm mode GOAT2_WARM_COMPILE_CACHE=1 replaces boot(): imports every lazy dist chunk, flushes, writes .ready into the
  cache folder only when every chunk loaded and the flush went through (an older .ready is removed first), exits 0
  (else 1), 60 s cap. (review P2 made .ready strict)
- Clean-room: no GOAT 1 code read or copied; the AppImage rule came from the reviewer's behavioural report.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat/87671ae6 | Perf-R1 lead (Opus 5.5) | code: cc19e79c8c, c971e3de9d, b9199b75da, 472c7ef131, 3de984d14b; devlog | open PR (2026-12-11) |

## Verification Proofs

All on 472c7ef131 unless noted (lidge, Linux x64, Node 26.12.1, Electron 45.5.0 / Node 24.22.3).

- RED first: the three new suites failed with ERR_MODULE_NOT_FOUND before the modules existed (node --test, 3 fail).
- node --test src/window/idleMemoryReclaim.test.ts src/window/idleMemoryReclaimWindow.test.ts
  src/runtime/compileCache.test.ts src/preload.idleReclaim.test.ts -> 39 pass, 0 fail. They cover 0 timers at rest,
  one timer per quiet window, input deferral without arming, hidden-while-streaming WebCache-only plus the deferred
  full reclaim on stream-idle, cooldown math and its application, baseline ratchet, each gate at its threshold, the
  kill switch, main-frame-only / trusted-only / same-window IPC, probe timeout, mid-sample interruption, failed GC,
  7-day pruning (current kept and touched, links/files/odd names left alone), NODE_COMPILE_CACHE pass-through,
  AppImage skip, warm .ready rules and the 60 s cap. All use fake clocks; no wall clock or sleeps.
- Desktop suite (pnpm test in apps/desktop) at 3de984d14b: 1529 tests, 1520 pass, 5 fail, 4 skipped; the 5 failures are
  the baseline applyVerifiedUpdate.test.ts ones above. One earlier full run also failed ScreenTabOps.test.ts "golden
  end-to-end" (refused instead of ok) under suite load; alone it passed 5 of 5 (with and without dist/), and the next
  full run passed it. It is untouched by this change and is recorded as a load flake.
- Web: pnpm exec vitest run --project unit src/host/desktopIdleReclaim.test.ts -> 3 passed.
- Gates: pnpm -r typecheck, pnpm check:ratchets, pnpm check:parity, pnpm check:i18n, python3 scripts/v1-lift.py --check,
  node scripts/check-discipline.ts (0 findings): final-head results are in the PR description.
- Live, real Electron 45 on Linux, scratch data dir, no host, scrubbed environment:
  - Warm mode: exit 0 in about 150 ms, 12 lazy chunks loaded, 0 failed, .ready written; no window, tray or host.
  - NODE_DEBUG_NATIVE=COMPILE_CACHE on the next run: "V8 code cache for ESM ... mainSubsystems-*.js was accepted"
    (262 KB entry) and the same for the other lazy chunks.
  - Measured gain is small on this machine: the warm run's 12 chunk imports take 35-36 ms from a filled cache and
    37-39 ms from an empty one.
  - Idle reclaim: the trusted page's goat2Desktop.noteRendererActivity("thread-switch") (called over Chromium's
    remote-debugging port) armed the 20 s window; desktop.log then showed "idle reclaim: full (unused-heap) in 15 ms,
    heap 20.5->19.9 MiB, blink 4.2->3.5 MiB, next not before 30 s". With about 1M objects held, the next
    thread-switch inside the cooldown fired at its end: "full (heap-growth) in 47 ms, heap 61.8->61.8 MiB" (held
    objects survive, as they must).
- Independent review: Codex gpt-6.1-terra, reasoningEffort high, on b9199b75da: SHIP, no P0/P1, four P2 (all fixed in
  472c7ef131 with tests).

NOT RUN: macOS (Library/Caches path, asar-packaged app, app.getVersion of a packaged build) and Windows; the
packaging hooks do not call warm mode yet; hidden-while-streaming and the input guard were proven by unit tests only,
not in the live app; a long-session memory comparison with and without reclaim.

## Open Gaps

1. P2: no packaging hook runs warm mode yet (scripts/build-dev-app.sh and the release packager). Next: call the packaged
   app once with GOAT2_WARM_COMPILE_CACHE=1 after install on the same machine, and prove it on macOS.
   2026-12-13: Linux and Windows release packages now ship a prepared cache made by the packaged app itself
   (GOAT2_WARM_COMPILE_CACHE=prepare); macOS is still open
   ([P14-7 devlog](./2026-12-13-p14-7-compile-cache-packaging-index-refresh.md)).
2. P2: dist/main.js itself (the 139 KiB boot chunk) is not cached because the cache turns on inside it. The reviewer
   reports that GOAT 1 enables it from a tiny boot entry. Next: a small entry that enables the cache and then imports
   main.js, measured on macOS before landing.
3. P3: skipped reclaims are not logged (by design, to keep desktop.log quiet); add a debug counter if field data is
   needed.
4. P3: measure idle RSS of a long session (hours, many thread switches) with GOAT2_RENDERER_IDLE_RECLAIM=0 against the
   default on macOS.
