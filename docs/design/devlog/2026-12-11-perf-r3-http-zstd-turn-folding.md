# Perf-R3: broad HTTP zstd/weak ETag, opt-in settled-turn folding, wire-budget harness

## Goal

One PR against `goat2` that cuts host-to-client bytes on three paths without changing what existing
clients receive:

1. More read-heavy host GET routes answer with zstd and a weak `ETag` (`304` on a match), while
   secrets, streams and already-compressed media pass through untouched.
2. A thread subscription may ask the host to fold settled turns: a fresh replay sends each older,
   settled turn's input, frame, pauses, file changes and answer, and a digest for the reasoning, tool
   calls and commentary it left out; `read_page` brings them back. Clients that do not ask get the
   same bytes as before.
3. A regression harness pins the wire bytes of each scenario between a floor and a ceiling.

## Baseline & Audit Evidence

Baseline: `goat2` at `23d6cb34ca` (2026-12-11). Read in code at that commit (inferred from reading):

- `crates/goat2-host-ws/src/http_wire.rs` (bundle 3, devlog
  [2026-12-11-wire-zstd-capture-guard-reclaim-reveal-bundle3.md](./2026-12-11-wire-zstd-capture-guard-reclaim-reveal-bundle3.md)):
  `snapshot` was crate-private and on `/diagnostics` and `/help/docs` only; 1 KiB floor; no
  `no-store` or `Content-Range` guard.
- `crates/goat2-host/src/server.rs` `start`: the fleet, artifact render, code cell script and mesh debug
  routers had no compression or validator.
- `crates/goat2-host-ws/src/ws/replay.rs` `replay_once`: a fresh replay sends every line of the latest
  ten turns (G28, `REPLAY_RULE` 2); tool-heavy turns are mostly reasoning, command and tool lines.
- Command output already leaves the log line for a blob (`ItemCompleted.blob`, thread store seal), so
  the remaining per-line weight is the item envelope, reasoning text, command input and tool input.

## Decisions

- **Guards before buffering.** `snapshot` returns the response as built (no buffering, no `ETag`, no
  `Vary`, no `304`) for a non-200 status, `Content-Encoding`, `Content-Range`, any
  `Cache-Control` directive `no-store`, `text/event-stream`, `multipart/x-mixed-replace`,
  `image/png|jpeg|webp`, `video/*`, `audio/*`, `application/zstd` and `application/wasm`. A
  `no-store` body never gets a compression side channel (BREACH) or a validator. The floor is 512 bytes
  and a body zstd does not shrink goes out as it is. `image/svg+xml` is text and now compresses.
- **Which routes.** The middleware sits on the fleet control router (its GETs: drain state and
  decommissions; its POSTs pass straight through), the artifact render router, the code cell script
  router and the mesh debug router. Artifact frames and code cell scripts answer `no-store`, so on those
  two the layer is a guarded no-op by design: the test proves a script never gets an encoding, an
  `ETag` or a `304`. It is not on ws tickets, speech, the device proxy, uploads, MCP, the OAuth
  gateway or the account/routing router.
- **Folding is opt-in and additive.** `ClientFrame::SubscribeThread.foldSettledTurns` (absent-only
  `Option<bool>`) and `HostFrame::ThreadCaughtUp.foldedTurns` (`Vec<FoldedTurnDigest>`, omitted
  when empty). Absent and `false` send identical bytes (tested over the real WebSocket). An older host
  ignores the field (no `deny_unknown_fields` on `ClientFrame`) and sends every line, so no capability
  is needed: no digests means nothing folded. Peers get the field through the forwarded frame.
- **What folds.** Only on a fresh or reset replay (a cursor resume never folds). A turn is
  `run.started` up to the next `run.started`; it folds only if it holds its own `run.finished` and a
  `checkpoint` after it, and it is not the replay's last turn. Within it only `item.completed` lines
  of its own run fold, and only these kinds: reasoning, command execution, dynamic tool, web and file
  search, screen cell, workspace preparation, and assistant messages other than the answer. The answer
  is the last assistant message without a `delivery`; when it is thin (under 260 characters with no
  heading, code fence, table row or list item) the nearest earlier substantive assistant message stays
  too. Inputs, run lines, checkpoints, requests, approvals, questions, plans, todo lists, file changes,
  subagents, notices, errors, async deliveries and unknown item kinds always stay.
- **Digest.** `turnIndex` (0 = oldest turn of the replay), `runId`, `fromSeq`/`toSeq` (first and
  last omitted seq), `omittedItems`, `omittedBytes` (stored JSONL bytes), `durationMs`
  (`run.finished` minus `run.started` time, absent if either does not parse). `read_page` with
  `before: toSeq + 1` returns the whole range including lines already sent; clients merge by seq. The
  store format is unchanged.
- **Native agents and compact snapshots** are computed from the unfolded tail, before folding.
- Generated contracts (`packages/contracts-rs`) were re-blessed; `apps/web/src/host/` (Perf-R1) is
  untouched and no client opts in yet.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_perf-r3-http-zstd-turn-folding` | Perf-R3 lead | items 1-3 | see the PR head (2026-12-11) |

## Verification Proofs

Wire bytes, observed 2026-12-11 with `cargo test -p goat2-host-ws --test wire_budget -- --nocapture`
(HTTP rows count body bytes; thread and text rows count serialized `HostFrame` text as the WebSocket
writer sends it):

| scenario | baseline bytes | wire bytes | saved | budget (wire / baseline) |
|---|---:|---:|---:|---|
| diagnostics-zstd (real collector, 100 log entries) | 21264 | 2171 | 89.8% | 0.04-0.25 |
| diagnostics-304 | 21264 | 0 | 100% | exactly 0 |
| help-docs-zstd (`USER_GUIDE_DOCS`) | 7065 | 3182 | 55.0% | 0.30-0.60 |
| no-store-never-compressed | 4363 | 4363 | 0% | exactly 1.0, no `ETag`, no `304` |
| thread-10-turn-tool-heavy-unfolded | 306666 | 306666 | 0% | 200-450 KiB |
| thread-10-turn-tool-heavy-folded | 306666 | 65449 | 78.7% | 0.12-0.40 |
| live-text-delta-coalesced (model) | 62178 | 22725 | 63.5% | 0.25-0.55 |

The thread rows use the real thread store (ten turns of 36 intermediate items each, command output
sealed to blobs as in production) and the public `fold_settled_turns`; nine turns fold, the latest is
sent line for line, and `read_page` over every digest range rebuilds the log exactly. The same path over
the real WebSocket (`ws/tests/fold_settled.rs`, 4 shorter turns) measured 42673 -> 20798 bytes and
checks absent/`false` byte identity, the cursor, the latest turn and lossless expansion through
`read_page` frames. The text-delta row is a model: the shipped `WsOptions` coalescing window (25 ms,
4096 bytes) applied to 600 deltas at 10 ms with the real `text_append` frame; it is not a run of
`ws/streams.rs` (its own tests cover the coalescer).

VERIFICATION_PLACEHOLDER

## Open Gaps

1. P2 (review round 1, fix forward): a client that caches folded replays must keep the digests with
   the lines (the contract doc says so); `packages/goat2-client/src/snapshotCache.ts` stores lines and
   `replayRule` only. Next step: the client lane that opts in persists digests or drops folded caches.
2. P2: no client requests `foldSettledTurns` yet; web and mobile need an expand row that calls
   `read_page` (Perf-R1 owns `apps/web/src/host/`).
3. P3: compression and hashing still run on the request task (bundle 3 gap 6).
