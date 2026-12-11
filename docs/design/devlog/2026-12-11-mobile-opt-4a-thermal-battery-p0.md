# Mobile Opt 4A: long-session heat and battery drain (P0)

## Goal

The owner reported that the phone runs hot and drains its battery in long sessions ("아직 오래쓰면 발열이 심하고 배터리가").
This entry removes four kinds of steady background work that grow with session length or fleet size: repeated
persistence writes, background CPU and radio time, re-parsing a whole streaming reply on every delta, and in-memory
state that never shrinks on Hermes.

## Baseline & Audit Evidence

Baseline `ab80fa28d5` (goat2, 2026-12-11). Linux machine with no Xcode, simulator or `swiftc`; TypeScript only, no cargo.

- Inferred from code: `apps/mobile/src/connection/runtime.ts` `shell.saveBaseline` ran `JSON.stringify` over the
  whole fleet on every save, even when the result went to the compact cold index and the string was thrown away.
- Inferred from code: shell and thread baselines saved every 2 s (`SHELL_BASELINE_PERSIST_EVERY_MS`,
  `THREAD_BASELINE_PERSIST_EVERY_MS`); the hot-shell snapshot every 5 s; client-runtime caches every 10 s.
- Inferred from code: `flushGoat2CursorPersistenceSync` flushed the coalesced store before the background hooks, so
  what a hook wrote waited for a 500 ms timer that may never run once the app is suspended.
- Inferred from code: `GoatBackgroundGraceSubscriber.swift` held `beginBackgroundTask` until iOS expired it (~30 s) on
  every screen lock or app switch.
- Inferred from code: the 1-hop peer socket stayed demanded in the background unless the (off by default) hybrid socket
  cap was on.
- Inferred from code: Effect's `RpcClient` pinger writes a ping every interval whatever arrives
  (`effect@4.1.3` `dist/rpc/RpcClient.js` `makePinger`); GOAT sets `pingTimeout: Infinity`, so the ping only exists to
  draw a pong when the socket is silent.
- Inferred from code: `InboundBatcher.swift` batched native socket frames for 2 ms.
- Inferred from code: `LiveAssistantMarkdownContent` sent the whole growing reply through about 15 whole-text passes and
  one native re-layout per 100 ms delta.
- Inferred from code: `effect@4.1.3` `Atom.family` keeps a plain map when `FinalizationRegistry` is missing (Hermes), so
  the four kept-alive review families and the chip-icon family keyed by message content grew for the whole session.

## Decisions

- Lead (this lane): the compact shell index stays in use once chosen, also when the fleet shrinks; `loadBaseline` reads
  it at any size.
- Lead: baseline throttles move to 15 s, with a registry of live throttles that the app background hook flushes
  (`flushGoat2PendingPersistence`); hooks now run before the coalesced store's synchronous flush.
- Lead: client-runtime caches keep 10 s by default (web) and mobile opts into 30 s plus a flush signal on background.
- Lead: keepalive pings are skipped when a frame arrived within the interval; a silent socket still pings every
  interval. Applied in shared `packages/v1/client-runtime/src/rpc/protocol.ts`, so web and desktop also stop sending
  pings on a busy socket.
- Coordinator (reported 2026-12-11): sharing the wakeup and connectivity streams is done in PR #5186, so this lane does
  not touch `wakeups.ts` or `connectivity.ts`. Not checked here: GitHub was unreachable from this machine.
- Lead: streaming replies render as append-only settled chunks plus a live tail. A cut is a blank line outside fences,
  math, raw HTML, `<details>`, container directives and `★ Insight` blocks, before a column-0 line that is not a list
  item; replies with footnotes are not split; chunks are at least 1,500 characters. Reference definitions are collected
  per chunk and given to every chunk. The finished reply renders as one document again, in the same tree position, so
  text selection across paragraphs is unchanged after streaming. `EXPO_PUBLIC_GOAT_MOBILE_STREAMING_CHUNKS=0` turns it
  off.
- Lead: review UI state is one kept-alive store with an LRU of 32 threads, trimmed to the most recent thread on memory
  warning through a small hook registry (`apps/mobile/src/lib/memoryWarningHooks.ts`), so the memory-warning path does
  not load the review module at startup.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/e2877fb0` | Mobile-Opt-4A lead | all of the above | see PR |

## Verification Proofs

Each new test was seen failing on the old code before the change (RED) and passing after it.

| Change | Test | Before -> after |
|---|---|---|
| Skip full-fleet stringify in compact mode | `apps/mobile/src/connection/shell-cold-start.test.ts` | 1 full stringify of a 1,000-card fleet per save -> 0 |
| Baseline throttle 2 s -> 15 s | `packages/v1/client-runtime/src/goat2/persistenceThrottle.test.ts` | 31 writes/min at 5 cursor moves/s -> 5 |
| Background flush order | `apps/mobile/src/connection/cursor-persistence.test.ts` | hook write not on disk after flush (`null`) -> written |
| Hot shell while streaming | `apps/mobile/src/state/shell.test.ts` | 13 sync writes/min -> 5 (idle stays 13) |
| Cache persistence | `packages/v1/client-runtime/src/state/cachePersistence.test.ts` | 12 writes per 120 s -> 4; flush writes at once |
| Peer socket in background | `apps/mobile/src/connection/one-hop-demand.registry.test.ts` | peer kept indefinitely -> released after 10 s |
| Background history trim | `apps/mobile/src/lib/useUiRuntimeMemoryWarningGc.test.ts` | no trim -> trim 30 s after background |
| Ping piggyback | `packages/v1/client-runtime/src/rpc/protocol.test.ts` | 6 pings in 5 min with a frame every 10 s -> 0; silence still 1 per 45 s |
| Streaming markdown | `apps/mobile/src/features/threads/LiveAssistantMarkdownContent.streaming.test.tsx` | 425,745 chars sent to the markdown renderer over 50 deltas of a 12.7 KB reply -> 90,571 |
| Chunk scan | `apps/mobile/src/features/threads/streamingMarkdownChunks.test.ts` | 323,313 chars scanned over 50 deltas -> 69,275; max tail 2,231 chars |
| Review UI state | `apps/mobile/src/features/review/reviewState.test.ts` | 300 kept-alive atoms after 100 threads -> 1 store of 32 entries |
| Chip icon atoms | `apps/mobile/src/state/entities.threadLinks.test.tsx`, `apps/mobile/src/lib/boundedAtomFamily.test.ts` | every link set kept -> LRU of 64 |

Changes without a runnable test here: background grace 30 s -> 5 s (`GoatBackgroundGraceSubscriber.swift`) and the
inbound batch window 2 ms -> 16 ms (`InboundBatcher.swift`, Swift tests updated in
`apps/mobile/modules/goat-pen/tests/swift/main.swift`).

Suites on the branch head (exact SHA in the PR):

- `pnpm --filter @goat/mobile test` (in `apps/mobile`: `pnpm test`): 926 files passed, 4 failed; 8,630 tests passed, 6 failed,
  1 skipped. The same 6 tests (`SecretTextInput.android`, `SecretRequestCard`, `thread-settings-sheet-state`,
  `threadActivity`) fail on the baseline `ab80fa28d5` with the same errors (missing `Platform` in their
  `react-native`/`expo` mocks; one `threadActivity` expectation), so they predate this branch. Includes
  `startupModuleGraph`, `hermesRuntimeSafety`, `freezeGuard` and the React Compiler coverage project.
- `packages/v1/client-runtime`: `pnpm exec vp test run src/rpc src/connection src/goat2 src/state`: 278 files, 2,905 tests
  passed.
- `pnpm check:ratchets` exit 0; `pnpm check:parity` 0 findings; `pnpm check:i18n` 0 problems;
  `python3 scripts/v1-lift.py --check` 0 problems.
- `NODE_OPTIONS=--max-old-space-size=6144 pnpm -r --workspace-concurrency=1 typecheck`: exit 0.

NOT RUN: Swift build and the goat-pen Swift tests (no `swiftc` on this Linux machine); iOS Simulator and Android emulator
runs, so no simulator screenshot for the PR Evidence check; device energy and temperature measurement.

## Open Gaps

1. Device measurement: none of the before/after numbers above are battery or temperature readings. Next: a 30-minute
   streaming session on a device with Xcode Energy Log, before and after.
2. Chunked streaming layout: spacing between a settled chunk and the tail comes from separate native views. Next: boot
   `GOAT Dev iPhone` with a long streaming reply and check there is no jump when a chunk settles or when streaming ends.
3. The wakeup and connectivity stream sharing is assumed from #5186 (reported, not checked here).
4. Final review (Terra, high; no P0/P1), P2: the background cache flush wakes the persistence fibers but does not
   wait for them. They run within the 5 s background grace, but a kill inside that window can lose up to 30 s of
   cache updates (caches are rebuilt from the host). Next: an awaitable flush inside the grace task.
5. Final review, P2: when a chunk settles, its text moves from the tail view to a new chunk view, and at the end of
   streaming the chunks fold back into the tail. Interactive state inside that text (a `<details>` fold toggled while
   streaming) resets at those two moments. Next: key blocks by source offset across settle and finish.
6. Final review, P3: a memory warning keeps the most recently updated review thread, which may not be the one on
   screen if it was only opened. Next: touch the entry when the review sheet mounts.
