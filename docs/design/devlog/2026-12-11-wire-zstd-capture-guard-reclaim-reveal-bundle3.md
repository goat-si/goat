# Bundle 3: zstd/ETag wire compression, secret-reveal capture guard, CUA idle reclaim, streaming tail word reveal

## Goal

One PR against `goat2` that closes four P1 gaps, each with a test that failed before its fix:

1. Read-heavy host HTTP snapshot routes answer with zstd (level 5) when the client accepts it and
   with `304 Not Modified` for a matching weak `ETag`, while streams, media and tiny bodies pass
   through untouched.
2. While a secret is revealed, the OS cannot capture the window: desktop content protection and
   Android `FLAG_SECURE`, reference-counted, shown only after protection is in place, never stuck on.
3. The computer-use driver that sits idle is reclaimed by the live engine (the idle tracker was
   unit-tested only), and stopping live capture is bounded at 6 s.
4. The live streaming tail paragraph of an assistant Markdown message reveals new words with a
   one-shot fade, without remounting or fading settled blocks.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `338698197c` (2026-12-11). Read in code at that commit:

- `crates/goat2-host-ws/src/ws/mod.rs` `router_inner`: `/diagnostics` and `/help/docs` returned plain
  JSON with no validator and no compression. `tower-http` is in `Cargo.lock` only as a `reqwest`
  dependency without compression features and `async-compression` is absent; `zstd` 0.13 and `sha2`
  0.10 are already locked (inferred from `Cargo.lock`).
- `crates/goat2-host-cua/src/cua/leases.rs`: `IdleReclaimTracker` and `DEFAULT_IDLE_RECLAIM_GRACE`
  (90 s) carried `#[allow(dead_code)]` ("wired in a later wave"); nothing in the engine used them.
  The live-frames hub's `Stop` command awaited `set_targets`/`stop` with no deadline.
- `apps/web/src/lib/useProtectedSecret.ts` and `apps/mobile/src/components/ui/useSecretReveal.ts`
  masked on blur and auto-hide but did nothing at the OS level; `BrowserWindow.setContentProtection`
  was not used anywhere in `apps/desktop`.
- `apps/web/src/motion/StreamingWordReveal.tsx` existed (work-group rows) but the assistant Markdown
  body (`apps/web/src/v1/components/ChatMarkdown.tsx`, an adapted lift) did not use it.

## Decisions

- Wire compression is a small per-route axum middleware (`crates/goat2-host-ws/src/http_wire.rs`)
  on the already locked `zstd` and `sha2` crates, with no new crates. It buffers only exact-sized
  `200` bodies up to 64 MiB, skips `text/event-stream`, unknown-size, already-encoded, media
  (`image/*`, `video/*`, `audio/*`, `font/woff2`, zip, gzip, zstd, octet-stream, pdf) and bodies
  under 1 KiB, and compresses only when the result is smaller. The weak `ETag` hashes the
  uncompressed body, so one validator covers both encodings (`Vary: Accept-Encoding`). A 401 passes
  through untouched. Only clients that advertise `zstd` get it; the others get identity.
- Secret capture protection is "protect, then show". Desktop uses an invoked IPC channel
  (`goat2:set-secret-capture`, trusted sender and payload checked) that answers only after
  `setContentProtection(true)` (`{applied: false}` on Linux, which has no content protection, so the
  value shows there as before). The web hook keeps the value masked until that answer and fails
  closed on a refusal or error. Holds are per-reveal tokens counted per window.
  The clear rule went through both review rounds (P1 each time): the main process never drops
  protection on blur, hide or minimize, and there is no timer, because only the renderer knows when
  a frame without the value is on screen. The renderer masks (hide, auto-hide, blur, visibility
  loss, unmount), waits two animation frames so the masked frame has been presented, then releases.
  After a renderer crash or a main-frame navigation the old frame may stay painted, so the old
  document's holds are dropped only when the next document loads (or fails to load); a reveal in the
  new document keeps protection. A closed window or destroyed web contents clear at once. The cost:
  a renderer that hangs while a secret is shown keeps its window protected until it recovers,
  reloads or closes, which only blocks capture of that window.
- Android: `goat-native-controls` gains `setSecureWindow` (async on the main queue, rejects with
  `ERR_NO_ACTIVITY`). The JS guard counts holders, shares one pending native call and runs native
  calls in order; the value shows once `FLAG_SECURE` is set and re-masks if the call fails. iOS has no
  equivalent window flag, so iOS (and any build without the function) keeps today's behaviour.
- Idle reclaim lives in `crates/goat2-host-cua/src/cua/engine/idle_reclaim.rs`: after 90 s with no
  call in flight, app lease, session, pending approval, live-frames viewer or live-control lease, the
  engine stops the driver through the existing `stop_driver_and_monitor` path. A healthy reclaim
  marks the next start as a reconfigure restart (not charged to the respawn cap) and records no stop,
  refusal or emergency stop; an unconfirmed stop takes the existing fence. The hub is never shut down
  (that would end every viewer for good); the capture worker gets up to 6 s
  (`CAPTURE_STOP_DEADLINE`) to settle and is aborted and restarted if stuck.
  Review round 1 (P1): admission and the reclaim decision are now mutually exclusive through an
  admission gate that every call holds for its whole run; the reclaim takes it only with a
  non-waiting try, so an admitted call always keeps its driver.
- Streaming tail reveal is opt-in (`revealStreamingTail` on the assistant row). Only the last
  block's paragraph whose whole source is plain text animates; rich tails and documents the block
  splitter cannot split render as before (no reveal). At most 64 live fade spans; the text a reveal
  mounts with is shown settled. Review round 1 (P2): a paragraph with a held selection keeps its
  wrapper and text nodes when it stops being the tail, until the selection is released.
- `ChatMarkdown.tsx` and `TimelineAssistantRows.tsx` are adapted lifts: their pins in
  `scripts/v1-lift.d/markdown.txt` and `timeline.txt` were refreshed with the adaptation noted.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_b3-wire-capture-reclaim-reveal` | Bundle 3 lane | items 1-4 and review fixes | see the PR head (2026-12-11) |

Commits: `377896b215` wire compression, `1991b13638` streaming tail reveal, `c7a21d101c` capture
guard, `4c7c4989bf` idle reclaim, `d2cba5d472` desktop clear order (review P1), `129a0ff998`
selection hold (review P2), `f823ce3d79` idle-reclaim admission (review P1/P2), `8f55c2184e` this
devlog, then the round-2 capture clear rule (review P1) and devlog corrections.

## Verification Proofs

Red before each fix (observed, each on the tree just before its fix):

- `cargo test -p goat2-host-ws help_docs_negotiates_compression_and_conditional_requests`: failed on
  the missing `Content-Encoding` header of the real `/help/docs` route.
- `cargo test -p goat2-host-cua idle_reclaim_`: `idle_reclaim_stops_the_driver_after_grace` failed
  ("idle driver should be reclaimed"), `idle_reclaim_new_call_restarts_the_grace_period` failed (driver
  kept after renewed inactivity), `idle_reclaim_bounds_a_hung_capture_stop` failed (zero capture stops,
  then "hung capture stop is abandoned after six seconds"); the admission test failed with the
  admitted call losing its driver.
- Desktop: the 9 guard tests failed against a guard that applied nothing (expected `[true]`, got
  `[]`); the round-1 blur test failed on the first guard ("protection must outlast the masked
  frame"); the round-2 test (blur, crash, then one second) failed on the round-1 guard with
  protection `[true, false]` ("a stalled or crashed frame may still show the secret"). Web
  `useProtectedSecret.test.tsx` failed with the value shown while protection was pending or refused,
  and the round-2 test failed with the release sent before any frame was presented; the mobile guard
  test failed with the clearing call before the pending acquire completed.
- `StreamingMarkdownReveal.test.tsx`: 3 failed before the reveal (no tail spans, selection lost);
  2 failed before the selection-hold fix (`selected.isConnected` false on new block and stream end).

Green: recorded on the final head in the PR description (Rust fmt/clippy/tests for both crates,
desktop suite, touched web and mobile tests including `freezeGuard` and `reactCompilerCoverage`,
`pnpm -r typecheck`, ratchets, parity, i18n, `v1-lift --check`, discipline check).

Load proof (observed, at `8f55c2184e`; the Rust code did not change after it): on an idle 4-core
Linux x86_64 lane machine with one busy loop per core, `RUST_TEST_THREADS=4 cargo test -p
goat2-host-cua idle_reclaim_` (10 tests) passed 50 of 50 sequential runs, 0.5-1.3 s each; the busy
loops were reaped.

NOT RUN: Android native build and an on-device `FLAG_SECURE` capture check; the iOS Simulator
screenshot for the PR evidence check (the paired harness started and opened the pairing link, but
agent device access was off for the lane thread, a setting only a person can change, so no screen
was driven or captured); a real desktop screen recorder against content protection on macOS and
Windows; host checks on Windows and Linux beyond the load proof; a manual visual check of the
streaming reveal in the app.

## Open Gaps

1. P2: an Android build and device check of `setSecureWindow` (Kotlin compiled only through review).
   Next step: the Android emulator lane builds the head and checks a screenshot of a revealed secret
   is black.
2. P2: mobile simulator evidence for the PR (see NOT RUN). The seeded harness has no thread with a
   secret request or handoff, so a fixture turn that raises one is also needed to show the changed
   screen populated.
3. P2 (review round 2): the streaming tail reveal holds only a selection that lies inside the tail
   paragraph; a selection that spans paragraphs, or a tail that turns from plain into rich Markdown
   while selected, can still lose its nodes.
4. P3: on Android the release clears `FLAG_SECURE` right after the masked render is committed, not
   after the masked frame is presented; mirror the web two-frame wait if that shows up on a device.
5. P3: the idle-reclaim loop body is one long async block that rustfmt leaves as written; split it
   into named steps when the module is next touched.
6. P3: compression and hashing run on the request task; move them to a blocking thread if large
   diagnostics snapshots show up in request latency.
7. P3: every inactive `StreamingWordReveal` now listens for `selectionchange` (a containment check per
   event).
