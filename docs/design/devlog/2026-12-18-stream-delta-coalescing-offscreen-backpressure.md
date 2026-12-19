# Stream delta coalescing and offscreen backpressure in the mobile frame batcher

## Goal

While an agent streams, the phone's JS thread should parse one frame per stream per short window
instead of one per delta, and machines or threads the person is not looking at should cost
little JS time, without delaying the first frame after a quiet period and without dropping or
reordering anything a client needs.

## Baseline & Audit Evidence

Baseline: `goat/3f76a008` at `da5b182b50` (stacked work; the base branch is itself an open PR).

Inferred from reading code at the baseline:

- `crates/goat2-client-ffi/src/batcher_ffi.rs:20`: default `window_ms` was 8.
- `crates/goat2-client-core/src/batcher.rs:195-225`: queued frames left as a raw `Vec<String>`; a
  burst of `text_append` deltas for one item reached JS as that many frames, each parsed and
  dispatched on its own.
- `crates/goat2-client-core/src/batcher.rs:48-62`: the barrier list (transport, ping/pong,
  command results, errors, alerts, computer use, live view control, notification dismissal).
  Unchanged by this work.
- Wire semantics the folding relies on: `TextAppend` docs in
  `crates/goat2-contracts/src/subscribe/host_frame_cards_threads.rs` (offset in UTF-16 units,
  `replace` restarts the stream from `offset`); `terminal_output.cursor.position` is where the
  next read continues (`crates/goat2-host-terminal/src/terminal/history.rs` `HistoryRead`,
  `crates/goat2-host-ports/src/terminal/ws/output.rs`), and the client stores it as its resume
  point (`packages/goat2-client/src/hostClient/frames.ts`).
- Every status kind chosen for latest-wins carries its whole state: `usage.snapshot`,
  `thread_usage.usage`, `vcs_status_changed.status` (the client re-splits local and remote from
  the full status, `packages/client-runtime/src/goat2/gitMethods.ts`), `agent_cursor.snapshot` and
  a `preview_frame` picture. `card_changed` is not one: each transition of a card (a run ending,
  then another starting) makes the reader clean up live state
  (`packages/goat2-client/src/snapshotCache.ts`), so cards stay FIFO.

## Decisions

- Active window 48 ms; the first frame of a socket that has been quiet for a full window still
  goes out at once.
- Folding works in place on the last queued frame only: the follower's raw JSON string body is
  inserted before the closing quote of the queued `text` or `data` value. Raw JSON string bodies
  concatenate to the concatenation of their decoded texts, so the folded frame carries exactly the
  bytes of both. A follower must match every other member byte for byte.
  - `text_append`: next offset must equal the queued offset plus the queued text's UTF-16 length.
    A `replace` frame may take followers (the folded frame is still a valid replace) but never
    joins the frame before it. An ordinary append at offset 0 neither takes nor joins followers:
    the reader checks it against everything it holds (`appendStream` in
    `packages/goat2-client/src/threadSync.ts` replaces the stream unless the text is a prefix), so a
    folded mismatching follower would replace the stream where the separate frames ask for a resync.
  - `terminal_output`: same epoch, position not decreasing, no `gap` or `reset` on either frame;
    the folded frame takes the follower's cursor.
- Active scope = a set of socket ids plus a thread id. A frame with a thread id is in view when it
  is the active thread; a frame without one is in view when it arrived on an active socket. With
  no scope set, everything is in view (the 48 ms window).
- Offscreen window 250 ms (lower end of the requested range, so the latency cost of being wrong
  about what is visible stays small). Latest-wins applies only to offscreen frames of the five
  status kinds above (the requested card kind is left out, see above) and keys on every member
  except the payload (for `agent_cursor` also the snapshot owner without generation and sequence), so an
  unknown identity member keeps two snapshots apart. The search for the older copy stops at a
  reset, caught-up, page or card-list marker (the reader acts on what it holds when the marker
  arrives), and an agent cursor update with a lower (generation, sequence) never replaces a newer one.
- A scope change delivers at once every queue holding a frame the new scope shows (FIFO per
  socket); clearing the scope caps every queue at 48 ms from now.
- JS: the scope is environment plus thread. `penActiveScope.ts` holds a claim stack with no
  imports (screens stay out of the transport's module graph). The Rust adapter maps the
  environment to its open socket ids (`SocketOptions.environmentId`, falling back to the node id)
  and re-sends the scope when such a socket opens or closes. Native builds without the new module
  functions are left on the default window.
- A thread reached through another machine has a runtime id (`goat2-remote:<node>:<id>`); the scope
  names the id on that machine, which is what its frames carry, on the hub environment's sockets.
- `ThreadPenFocusScope` claims on screen focus only; when the app is backgrounded the native
  pipeline already flushes every frame at once.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| this PR's branch | this lane | batcher, FFI, native pipeline, JS scope | see the PR head (2026-12-18) |

## Verification Proofs

Observed on this branch (Linux):

- Fail-first: `cargo test -p goat2-client-core --test batcher_coalesce` against the unchanged
  batcher failed all three folding tests (frames delivered unmerged); the TS scope tests failed 3/12
  in `penTransportBridge.test.ts` with the old adapter.
- `cargo test -p goat2-client-core -p goat2-client-ffi` -> 317 passed, 0 failed (after the review fixes), including
  `crates/goat2-client-core/tests/batcher_coalesce.rs` (10 tests: byte-identical folding,
  no folding across another frame, barrier, gap, replace, offset-0 opening or changed stream
  kind, terminal cursor (also a shorter cursor text), no replacement across a marker, another
  cursor owner or an older cursor update,
  idle first frame at 0 ms, offscreen 250 ms window with latest-wins and no barrier loss,
  snapshots in view never replaced, scope switch flush, and a 200-round randomized replay check)
  and the updated `crates/goat2-client-ffi/tests/wave2_perf_ffi.rs`.
- `cargo clippy -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings` -> clean.
- `cargo fmt --check -p goat2-client-core -p goat2-client-ffi` -> clean.
- `apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check` -> deterministic, staticlib
  exports 40 frame batcher methods; generated Swift and Kotlin carry `setActiveScope`,
  `clearActiveScope`, `offscreenWindowMs` and the new stats.
- `pnpm typecheck` in `apps/mobile` -> exit 0.
- `vp test run` over `src/features/threads`, `src/connection`, the module graph and freeze guard
  tests and `modules/goat-pen-rs` -> 275 files, 4,233 passed, 2 skipped, 0 failed. The freeze guard
  (`apps/mobile/src/freezeGuard.test.ts`) first asked for the two new sync native entries to be
  reviewed; they are recorded in its `PEN_TRANSPORT_CALLS` list.
- `pnpm lint:oxlint`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat/3f76a008 HEAD`
  (0 findings), `git diff --check` -> clean.

NOT RUN: Swift 6 smoke test of the pipeline (needs macOS with swiftc).
NOT RUN: Kotlin compile of the Android module (no kotlinc on this machine; a Gradle build was
skipped to leave CPU to a concurrent Android build).
NOT RUN: `cargo clippy --workspace --all-targets` (ran on the two changed crates only).
NOT RUN: Release Hermes simulator run and screenshot for `apps/mobile` (no macOS here).
NOT RUN: on-device measurement of JS frames per second before and after.

## Review

Round 1 (independent reviewer, high effort): no P0. Fixed:

- P1: a card snapshot could be replaced across `cards_caught_up` -> fences stop the search.
- P1: agent cursors of different targets shared one key -> keyed by owner, ordered by
  (generation, sequence).
- P2: remote runtime thread ids never matched frame thread ids -> decoded in `ThreadPenFocusScope`.
- P2: an ordinary offset-0 append could hide a resync when folded -> it never folds.
- P2: a fold that shrinks the frame (shorter cursor text) underflowed the queue's byte count ->
  fixed, with a regression test.

Round 2 (same reviewer): no P0, no new P1. One remaining P1 fixed: two adjacent offscreen card
snapshots (idle, then running) still collapsed, skipping the cleanup the reader runs when a run
ends; `card_changed` no longer takes part in latest-wins. P2 left open (below).

## Open Gaps

1. Native compile of the Swift and Kotlin changes on a Mac and in a Gradle build, then the
   simulator screenshot the mobile PR evidence check asks for.
2. On-device numbers: JS frames delivered per second while one thread streams, with and without
   a second machine streaming in the background.
3. P2 from review: the scope compares the raw thread id only, so a thread with the same id on
   another machine also gets the 48 ms window. Only the batching cadence is affected; the next
   step is to carry the frame's `machine` into the scope match.
