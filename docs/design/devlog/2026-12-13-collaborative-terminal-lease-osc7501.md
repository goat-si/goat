# Collaborative Terminal Typing Lease, Monotonic Input Ledger, and OSC 7501 Program State

## Goal
Implement Part 8-3 §3.3(4) and §4.1 in `crates/goat2-host-terminal` (C3/C4):
1. `H-45` single-writer typing lease per pane (`holder_client_id`, monotonic `lease_epoch: u64`, renewable `ttl_ms`, `AcquireTypingLease`, `ReleaseLease`, audited `TakeoverLease`, `LeaseHolderChanged` broadcast, `InputRejected { reason: "not_lease_holder", holder }`).
2. Monotonic input ledger `(lease_epoch, input_seq: u64)` with server idempotent dedup (`input_seq <= last_acked_seq` -> `InputAck { epoch, acked_seq }`) and non-retryable `WriteOutcome::OutcomeUnknown { input_seq, retryable: false }` when transport disconnects after sending `PaneInput` and before receiving `InputAck`.
3. `OSC 7501` program state protocol (`idle | working | done | blocked | error | clear`, `BlockedKind::{Permission, Question, Auth}`, monotonic revision, yielding to active native agent status) with strict anti-DoS caps (raw `<= 4096 B`, message `<= 2048 B`, title `<= 192 B`, id `<= 128 B`, JSON nesting depth `<= 8`, `<= 256` LRU records per terminal, discard C0 control chars, strip Bidi chars, expire previous state on `OSC 133 A`).

## Baseline & Audit Evidence
- Baseline commit: `6b22610466` (`origin/goat2`, 2026-12-13).
- Observed (`scripts/disk-preflight.sh`): `disk-preflight: ok`, `dev-machine-check: ok`.
- Observed (`cargo test -p goat2-host-terminal --lib --no-run`): compiles cleanly on baseline.
- Observed via `repo.map` and code inspection:
  - `crates/goat2-host-terminal/src/terminal/service.rs` (1019 lines, already over 1000-line ratchet threshold; keep additions minimal and place new logic in dedicated submodules `lease.rs` and `osc7501.rs`).
  - `crates/goat2-host-terminal/src/terminal/client.rs` (892 lines; keep strictly below 1000 lines).
  - `crates/goat2-host-core/src/core/mcp_terminal.rs:224-264` matches exhaustively on `TerminalError`; keep `TerminalError` unchanged so `crates/goat2-host-core/src/` has ZERO net lines changed.
  - `crates/goat2-host-ports/src/terminal/ws/output.rs:307-347` matches exhaustively on `TerminalEvent`; add non-breaking handling for new `TerminalEvent` variants.

## Decisions
- **2026-12-13 (Phase P):**
  - Place H-45 typing lease, takeover audit log, and monotonic input ledger in `crates/goat2-host-terminal/src/terminal/lease.rs`.
  - Place streaming `OSC 7501` / `OSC 133;A` parser, sanitizer, and 256-entry LRU store in `crates/goat2-host-terminal/src/terminal/osc7501.rs`.
  - Keep `TerminalError` untouched and surface lease rejection + non-retryable `OutcomeUnknown` via `WriteOutcome` so `crates/goat2-host-core/src/` requires zero edits.
  - Use an injectable clock abstraction for lease TTL evaluation so unit/integration tests are 100% deterministic without sleeps or wall-clock assertions.
  - Pending A-Gate audit (`codex` / `anthropic/claude-opus-5-5` `xhigh`).
- **2026-12-13 (Phase A — A-Gate resolved, `thr_a7493642fa809395cb39a34ce34773e6`):**
  - **P0-1 (`hc 0.1.22` OSC 7501 grammar):** Verified pinned `hc 0.1.22` binary supports `]7501;state=...` key=value grammar, `]7501;clear`, capability query `]7501;?`, and `herdr_core::status::Status` (`state`, `kind`, `progress 0..=100`, `msg`, `records`, `turn`, `status_changed_ms`). Host `Osc7501Parser` will accept both `herdr-core` `key=value` and structured JSON payloads (with pre-serde linear nesting depth `<= 8`), and `attach.rs` will also ingest & sanitize `herdr-core` `status` events through the same bounded `ProgramStateStore`.
  - **P0-2 & P0-3 (Writer-side Drop-guarded fate + synthesized `InputAck`):** `hc` has no wire input-ack frame. `TerminalService` synthesizes `InputAck` only when `spawn_writer` finishes writing the full single-frame payload (`<= MAX_LEASED_INPUT_BYTES`). Add Drop-guarded `WriteFateGuard` on `OutboundFrame` recording `Written | NotWrittenRejected | NotWrittenClosed | NotWrittenBrainDeadline | OutcomeUnknown` directly into the pane ledger even if the caller is cancelled or the writer task is aborted mid-`write_all`. `LateWrite` is recorded as `Written`.
  - **P0-4 (Strict contiguity & bounded per-epoch ledger ring):** Enforce strict contiguity (`input_seq == last_acked_seq + 1`, rejecting gaps with `InputRejected { reason: "seq_gap", .. }`) and unknown fence (rejecting later seqs after an `OutcomeUnknown`). Keep bounded per-epoch ledger ring (`<= 64` epochs) so retries of `OutcomeUnknown` across takeover/expiry never falsely report `not_lease_holder`.
  - **P1 resolutions:**
    - Fail closed on unleased `write` / `write_guarded` / `write_for_mcp` when an active typing lease is held, via honest `TerminalError::NotLeaseHolder` (keeping `crates/goat2-host-core/src/` at `<= 0` net lines!).
    - Issue opaque server `lease_token` on acquire/takeover (never broadcast in `LeaseHolderChanged`) so non-holders cannot spoof `client_id`+`lease_epoch`.
    - Store per-pane lease & program-state maps in `Registry` so `forget`/`forget_where`/`forget_thread`/`revoke` (`close`, `close_thread`, `close_under_path`, `reap_orphan_terminals`, `missed`, `labels`) clean up uniformly, without releasing leases on transient `hc` stream reconnects.
    - Expose lease & program-state snapshots on `Subscription` and `AttachHandle` for `Lagged` recovery; return `InputAck`/`InputRejected` to caller instead of flooding broadcast; coalesce `ProgramStateChanged`.
    - Sanitization: reject invalid `id` (`[A-Za-z0-9._:/-]`, `1..=128 B`, never truncate/strip); strip C0/DEL/C1 + Bidi from `title`/`message` then UTF-8-boundary truncate to `192 B` / `2048 B` with `*_truncated` flags; keep root OSC 7501 record pinned (never evicted by `<= 256` LRU) and keep per-id revision tombstones across `clear` / `OSC 133;A`.
- **2026-12-13 (Phase C — Dual C-Gate round 1 on `33498f6d06`: FAIL, 4 P1):**
  - Reviewers: `codex` / `anthropic/claude-opus-5-5` `xhigh` (`thr_95d9593e32853a66cc2bc48e3fe183f9`) and `codex` / `xai/grok-4.7` `xhigh` (`thr_1a448ae7e0fc24960f163dff3a35b6ad`).
  - P1 (both): a holder change could land while an already-allowed frame was still being written, and an unleased write could report success after its frame was dropped because a lease arrived in between. Fix: the pane's `input_order` lock is now one write gate. A leased write moves its owned guard into the writer's fate callback (held until the frame is written or dropped, even if the caller is cancelled); unleased writes (`write`, `write_guarded`, `write_for_mcp`) hold it until each frame is confirmed written and report `NotLeaseHolder` instead of a silent success; `acquire`/`release`/`takeover_typing_lease` are async and wait on it.
  - P1 (Opus): renewing handed the lease token to anyone sending the holder's public client id. Fix: `AcquireTypingLease.lease_token` (optional) must match to renew; otherwise `HeldByOther` without extending the lease.
  - P1 (Opus): a retry of an in-flight or written input after expiry/takeover answered `not_lease_holder`. Fix: each epoch ledger keeps its holder's `(client_id, token)`; a retry that proves it is answered from that ledger first (in flight -> `OutcomeUnknown`, written -> dedup ack); an epoch with a write in flight is archived; epochs older than the retained history fail closed as `OutcomeUnknown`.
  - P2 taken now: subscribe takes its event receiver before the snapshots; expiries the writer guard, unleased checks and subscribe observe are broadcast; the client-side unknown ring keeps an epoch floor instead of forgetting evicted records.
  - P2/P3 left as fix-forward: epoch reseeding after a control is dropped, controls of ended terminals kept until the next reap, an `u64::MAX` OSC revision pinning the root slot (kept by the A-Gate tombstone decision), `InputRejected` not matched to its input on the client transport, a hostile chunk building many OSC events before the store cap applies, `*_truncated` flags for native-agent status, and `PaneLeaseState`'s `Debug` including the token.
  - Base: `origin/goat2` `ab4dc06082` is 2 lines over `host-core-src-lines` since `982b6d4fb7` (#5833; #5846 fixes it in `finish.rs`). This branch trims the `bounded_lossy_utf8` doc comment in `mcp_terminal.rs` by 2 lines so its own ratchet run is green; host-core net is now -2. `fake_core.rs` (built with `test-support`, so counted as production) drops its two new `unwrap`s.
- **2026-12-13 (Phase C — Dual C-Gate round 2 on `6987abd7b8`: PASS, 0 P0/P1 from both reviewers):**
  - Both confirm all four round-1 P1s closed and no new P0/P1: no deadlock (order is the tokio gate, then the lease mutex; the gate is never re-entered and every path resolves or drops `on_fate` exactly once), no unwritten bytes reported as written, no lost `OutcomeUnknown`.
  - Fix-forward P2: `acquire`/`release`/`takeover_typing_lease` now wait on the gate without a bound, so a core that stops reading its socket stalls them as it already stalled writes (bound the wait, answer `Unavailable`); an expiry seen by `lease_snapshot` or subscribe can be broadcast before the last bytes of a frame that already passed its guard; `write_unleased` still answers `Ok` for a frame dropped for a replaced attach or the caller's own guard (the earlier contract).
  - Fix-forward P3: `AttachHandle::lease()` expires without broadcasting; `EpochLedger`/`PaneLeaseState` derived `Debug` prints tokens; an unleased input over 1 MiB that fails on a later chunk reports the error after earlier chunks were written.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/602230bc` | Collaborative Terminal C3/C4 lane | Part 8-3 §3.3(4) & §4.1 | baseline `6b22610466`, fast-forwarded to `ab4dc06082` before commit (2026-12-13) |

## Verification Proofs
- Baseline: `scripts/disk-preflight.sh` -> exit 0 (`322 GB free`, `kache 2.4.0 ok`).
- Baseline: `cargo test -p goat2-host-terminal --lib --no-run` -> exit 0.
- RED proof: `cargo test -p goat2-host-terminal --lib terminal::osc7501_tests` -> 0 passed, 4 failed; `terminal::lease_tests` -> 5 failed immediately on RED skeletons.
- GREEN proof: `cargo test -p goat2-host-terminal` -> 111 passed, 0 failed, 3 ignored (real-hc binary smoke tests); `cargo test -p goat2-host-ports --lib terminal` -> 15 passed, 0 failed.
- Lint & compile: `cargo clippy -p goat2-host-terminal -p goat2-host-ports --all-targets -- -D warnings` -> 0 warnings/errors; `cargo check -p goat2-host-core --tests` -> 0 warnings/errors; `rustfmt --check` -> 0 diffs.
- Ratchets: `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000` 134/134, `rust-production-unwrap-expect` 1939/1943, `host-core-src-lines` 0 net lines: `+13/-13` in `crates/goat2-host-core/src/core/mcp_terminal.rs`).
- Layers: `python3 scripts/check-layers.py --manifests` -> `61 crates, 0 without a layer, 0 layer violations`.
- Clean-room hygiene scan: 0 matches across all new/modified files; `.dSYM` count: `0`.
- NOT RUN: real `hc` binary smoke tests (`GOAT2_HC_SMOKE_BIN` unset); workspace-wide `cargo test --workspace` (affected crates verified locally; Fast CI covers PR gate).
- Re-verified after the provider switch on base `ab4dc06082` (no overlap with the 7 new base commits): `cargo fmt --all --check` -> exit 0; `cargo clippy -p goat2-host-terminal -p goat2-host-ports --all-targets -- -D warnings` -> exit 0; `cargo test -p goat2-host-terminal` -> 111 passed, 0 failed, 3 ignored; `cargo test -p goat2-host-ports --lib terminal` -> 15 passed, 0 failed.
- C-Gate round 1 fixes, RED: the 5 new tests (`renewal_needs_the_current_token_and_never_hands_it_to_a_copied_client_id`, `retries_after_a_takeover_or_expiry_report_the_inputs_real_fate`, `inputs_of_epochs_older_than_the_retained_history_fail_closed`, `transport_client_keeps_failing_closed_for_epochs_its_unknown_ring_evicted`, `writes_and_lease_changes_take_turns_on_the_pane_write_gate`) failed on a compile-only scaffold (optional token field, async lease methods), 2 existing lease tests passing alongside.
- GREEN: `cargo test -p goat2-host-terminal` -> 116 passed, 0 failed, 3 ignored; clippy `-D warnings` (host-terminal, host-ports) -> exit 0; `cargo check --locked --all-targets` on the 12 crates `scripts/ci-select-rust-crates.py --include-rdeps` selects -> exit 0; `pnpm check:ratchets` -> exit 0; `node scripts/check-discipline.ts` -> 0 findings.
- Load proof (16-core Linux lane machine, 100% busy from 16 spin loops, reaped after): the 14 lease tests (`lease` filter, including the 3 service tests with the fake core) at `RUST_TEST_THREADS=4` -> 50/50 runs passed.
- Callers outside the crate on `6987abd7b8`: `cargo test -p goat2-host-ports --lib terminal` -> 15 passed; `cargo test -p goat2-host-mcp-dispatch --lib mcp_terminal` -> 4 passed; `cargo test -p goat2-host-core --lib terminal` -> 22 passed, 1 ignored. One earlier run of that filter failed once in `worktree::host_tests::removal_tests::an_open_terminal_keeps_its_worktree_in_the_plan_and_before_the_move` at its first plan assertion, before any terminal opens; it passed 3/3 alone and 2/2 in the full filter afterwards.

## Open Gaps
- Ready PR against `goat2` (Fast CI only, no `ci:*` labels per the lane brief, merge by the coordinator after the `20261213.2` freeze).
- The fix-forward P2/P3 items above.
- Nothing outside `goat2-host-terminal` acquires a lease or calls `write_leased` yet; the websocket and MCP `terminal.write` stay on the unleased path (now fail closed while a lease is held). Wiring a client surface is the next slice.
