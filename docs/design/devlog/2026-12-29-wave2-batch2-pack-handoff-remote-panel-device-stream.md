# Wave 2 Batch 2 — Pack Handoff Staging/Reuse, Remote Panel Stream Wedges & Phone `/ws/device-stream` Backpressure

## Goal
Resolve three P0/P1 reliability, performance, and resource-leak defects across cross-machine pack handoff, remote panel/thread streams, and paired-phone `/ws/device-stream`:

1. **[P0 #6]** Preserve staged pack-handoff chunks until `restore_pack()` succeeds and receipt is saved; replace 2x hex wire encoding with RFC 4648 base64 (keeping legacy `bytesHex` decode compatibility); reuse one authenticated Pen `/mesh/rpc` stream across offload chunks and restore (with `BrainStamp::NotGated`).
2. **[P1 #10]** Eliminate remote terminal/live-view stream wedges: remove inline `tx.wait_drained()` head-of-line blocking, replace per-keystroke standalone `/mesh/rpc` storms with a bounded serialized coalescing fallback worker, enforce 3 s `PREVIEW_SILENCE` on all preview writes with `biased;` deadline priority, clean up `RemotePanelConn` registries via generation-tagged RAII `Drop` guards on `Sub::drop`, and stop refreshing `last_seen` on outbound writes while prioritizing keepalive timers above outbound drains.
3. **[P1 #11]** Flush all held pointer touches, iOS HID keys, and in-flight multi-frame swipe/tap/key sequences on every `/ws/device-stream` (and `serve-emu/ws`) exit or revocation path, and add non-blocking latest-only frame-drop backpressure via a dedicated priority-control + 1-slot video writer.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` @ `09b7e177170` (post-Train #6), 2026-12-29.
- Observed in code before fix (and confirmed RED via regression tests before patching):
  - `crates/goat2-host-worktree/src/worktree/carry/pack_handoff/staging.rs` & `rpc.rs`: `HandoffStaging::finish()` removed the staging folder before `restore_pack()` ran, breaking retry on transient failure; `WireHandoffChunk` encoded bytes as 2x `bytesHex`.
  - `crates/goat2-host-mcp-dispatch/src/mcp/offload.rs`: `Peer::pack()` called `open_and_handshake_peer_rpc` + `send_peer_rpc` on every chunk without stamping `BrainStamp::NotGated` or reusing the Pen stream.
  - `crates/goat2-host-ws/src/ws/remote_panel/stream/panel_stream.rs`: inline `tx.wait_drained().await` HoL-blocked `commands.recv()` (e.g. `Ctrl+C`); initial and in-loop `write_text()` calls used a 10 s timeout instead of `PREVIEW_SILENCE` (3 s) and competed in an unbiased select.
  - `crates/goat2-host-ws/src/ws/remote_panel/stream.rs`: standalone `TerminalInput`/`TerminalResize` spawned unbounded concurrent `remote_panel_rpc` tasks; post-`await` map cleanup skipped when `Sub::drop` aborted the task.
  - `crates/goat2-host-ws/src/ws/peer/panel_stream.rs` & `thread.rs`: outbound write arms reset `last_seen = Instant::now()` and sat above `timer.tick()`/`preview_tick.tick()` in `biased;` selects.
  - `crates/goat2-host-ws/src/ws/phone_device_preview_ws.rs`: synchronous `send_client_bounded` on every upstream frame blocked input/revocation without dropping stale frames; several exit paths and mid-swipe disconnects skipped held-input release flushes.

## Decisions
- Added `HandoffStaging::assemble(&self, now)` + `HandoffStaging::complete(self)` while keeping `HandoffStaging::finish(self, now)` for direct callers; `rpc.rs::restore` validates `confine_path_to_roots` first, assembles without deleting staging, runs `restore_pack`, writes receipt, and only then removes staging.
- Encoded `WireHandoffChunk` with strict zero-dep RFC 4648 base64 (`bytesBase64`) while still accepting legacy `bytesHex` (rejecting neither/both).
- Extracted `remote_panel/stream/fallback.rs`, `remote_panel/stream/guards.rs`, and `phone_device_preview_ws_writer.rs` so every modified production Rust file stays under the 1,000-line ratchet ceiling.
- Addressed all 6 Code C-Gate Round 1 findings (1 P1, 2 P2, 3 P3), including monotonic `u64` generation tokens on `TerminalSubGuard`/`PreviewSubGuard` to prevent aborted prior subscriptions from clobbering same-`sub_id` replacements.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat/f519ede0` | Wave 2 Batch 2 P0/P1 Fix Lane | `pack_handoff/{staging,rpc}.rs`, `mcp/offload.rs`, `ws/remote_panel/stream*`, `ws/peer/{panel,panel_stream,thread}.rs`, `ws/phone_device_preview_ws*.rs` (`crates/goat2-host-core/src` `+0L`) | Code: `4e60419065e` + C-Gate R1 fixes `97ad71308cb` (2026-12-29) |

## Verification Proofs
All commands run fresh on `97ad71308cb` (exit code 0):
- `cargo test -p goat2-host-worktree --lib -- pack_handoff` -> `24 passed; 0 failed` (incl. 2 RED->GREEN tests)
- `cargo test -p goat2-host-ws --lib -- remote_panel ws::peer:: phone::device_preview` -> `57 passed; 0 failed` (incl. 10 RED->GREEN & C-Gate R1 regression tests)
- `cargo test -p goat2-host-mcp-dispatch --lib -- mcp::offload` -> `16 passed; 0 failed` (incl. 1 RED->GREEN stream-reuse test)
- `cargo clippy -p goat2-host-worktree -p goat2-host-ws -p goat2-host-mcp-dispatch --all-targets -- -D warnings` -> `0 warnings`
- `cargo fmt --check` -> clean
- `pnpm check:parity` -> `surface parity: 0 finding(s)`, `client parity pairs: 81 pairs, 0 finding(s)`
- `pnpm check:ratchets` -> `PASS` (`stream.rs`: 981L, `phone_device_preview_ws.rs`: 990L)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `discipline: 0 finding(s)`
- `git diff --stat origin/goat2 HEAD -- crates/goat2-host-core/src` -> empty (`+0L`)
- Independent Code C-Gate review (Round 1 -> Round 2): **VERDICT: PASS** (0 P0, 0 P1, 0 P2, 0 P3).

NOT RUN: full `cargo test --workspace` (scoped crate suites + clippy across all 3 modified crates run per lane scope); live cross-host Pen E2E / iOS Simulator / Android emulator UI run (unit/in-memory duplex & loopback WebSocket harnesses run instead).

## Open Gaps
None (ready for coordinator batch/train integration via verified git bundle).

## 2027-01-01 · PR #8288 follow-up

Verified the fetched carry branch at `0a34525a901579b33d27957e200473397a1d198b`.
The C4 plan covers the two pack RPC directions, saved offloads, retry after placement and terminal worker ownership.

- At `bccea66027f`, `pack_handoff/rpc.rs:80-111` accepts unknown fields on offer requests and probe replies.
  The offer result is JSON. The production sender in `mcp/offload.rs:758-829` reads the destination's probe,
  captures locally and saves the work. Advertise on both responses, opt in on direct offer requests,
  and default missing capabilities on old peers and saved moves to hex. The outer Pen frame stays unchanged.
- At the carry head, `pack_handoff/rpc.rs:492-495` removes staging even after a failed receipt write.
  Since `pack_handoff/restore.rs:94-103` requires a fresh branch and path, keep a replayable answer in
  staging on that failure. Return an error if neither location can persist it.
- At `remote_panel/stream/fallback.rs:49`, a stopped terminal can reuse the same state for a new resize.
  Match cleanup to the task owning the current abort handle.
- GOAT 1 at `916b5ccc1b2`, `apps/server/src/orchestration-v2/goat/RecreateWorktree.remoteFailure.test.ts:23`,
  exercises local recreation from a base. A search for `PackHandoff` and `WireHandoffChunk` in its server
  found no corresponding Pen transfer to port.
- Check the failure paths with focused tests first, then run formatting, Clippy, the worktree, MCP dispatch and
  WebSocket suites, diff discipline and repository ratchets on the final commit. Independent review precedes merge.

Observed with `cargo test -p goat2-host-worktree -p goat2-host-mcp-dispatch -p goat2-host-ws --lib --no-fail-fast -- failed_receipt_write offer_advertises_base64 retiring_worker a_transfer_cut_by_a_restart a_running_thread_continues`:
four failures and one passing modern-peer control before the changes, then five passed with zero failures.
The receipt test also checks replay after the receipts directory recovers and rejection of a changed branch.
The staged answer shares the existing staging expiry. A successful primary receipt keeps its seven-day retention.

NOT RUN: live two-machine upgrade. The tests drive both wire formats through the local RPC adapter and replay a saved transfer.
