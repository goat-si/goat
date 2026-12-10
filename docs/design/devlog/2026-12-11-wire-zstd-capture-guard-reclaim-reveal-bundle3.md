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
  Review round 1 (P1) changed the clear rule: blur, hide and minimize no longer drop protection at
  once (the renderer had not masked yet); the renderer masks and releases, and a 1 s fallback timer
  clears a hold it never releases. A crashed renderer's last frame stays protected until the next
  document loads; navigation drops the old document's holds on load or after the grace period; a
  closed window or destroyed web contents clear at once.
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
- Implementation slices and the review ran on Codex `gpt-6.1-terra` at high reasoning effort, per
  the lane brief.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_b3-wire-capture-reclaim-reveal` | Bundle 3 lane | items 1-4 and review fixes | see the PR head (2026-12-11) |

Commits: `377896b215` wire compression, `1991b13638` streaming tail reveal, `c7a21d101c` capture
guard, `4c7c4989bf` idle reclaim, `d2cba5d472` desktop clear order (review P1), `129a0ff998`
selection hold (review P2), the idle-reclaim admission fix (review P1/P2) and this devlog.

## Verification Proofs

Red before each fix (observed, each on the tree just before its fix):

- `cargo test -p goat2-host-ws help_docs_negotiates_compression_and_conditional_requests`: failed on
  the missing `Content-Encoding` header of the real `/help/docs` route.
- `cargo test -p goat2-host-cua idle_reclaim_`: `idle_reclaim_stops_the_driver_after_grace` failed
  ("idle driver should be reclaimed"), `idle_reclaim_new_call_restarts_the_grace_period` failed (driver
  kept after renewed inactivity), `idle_reclaim_bounds_a_hung_capture_stop` failed (zero capture stops,
  then "hung capture stop is abandoned after six seconds"); the admission test failed with the
  admitted call losing its driver.
- Desktop guard tests failed 0/9 before the guard; the blur test failed on the round-1 guard
  ("protection must outlast the masked frame"). Web `useProtectedSecret.test.tsx` failed with the value
  shown while protection was pending or refused; the mobile guard test failed with the clearing call
  before the pending acquire completed.
- `StreamingMarkdownReveal.test.tsx`: 3 failed before the reveal (no tail spans, selection lost);
  2 failed before the selection-hold fix (`selected.isConnected` false on new block and stream end).

Green: recorded on the final head in the PR description (Rust fmt/clippy/tests for both crates,
desktop suite, touched web and mobile tests including `freezeGuard` and `reactCompilerCoverage`,
`pnpm -r typecheck`, ratchets, parity, i18n, `v1-lift --check`, discipline check), plus the 50-run
CPU-load proof of the idle-reclaim tests on an idle Linux lane machine.

NOT RUN: Android native build and an on-device `FLAG_SECURE` capture check; a real desktop screen
recorder against content protection on macOS and Windows; host checks on Windows and Linux beyond the
load proof; a manual visual check of the streaming reveal in the app.

## Open Gaps

1. P2: an Android build and device check of `setSecureWindow` (Kotlin compiled only through review).
   Next step: the Android emulator lane builds the head and checks a screenshot of a revealed secret
   is black.
2. P3: the idle-reclaim loop body is one long async block that rustfmt leaves as written; split it
   into named steps when the module is next touched.
3. P3: compression and hashing run on the request task; move them to a blocking thread if large
   diagnostics snapshots show up in request latency.
4. P3: every inactive `StreamingWordReveal` now listens for `selectionchange` (a containment check per
   event).
