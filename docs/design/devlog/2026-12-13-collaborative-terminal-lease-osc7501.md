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

## Open Gaps
- Dual C-Gate reviews (`codex` / `anthropic/claude-opus-5-5` `xhigh` and `codex` / `xai/grok-4.7` `xhigh`), then the Ready PR against `goat2` (Fast CI only, no `ci:*` labels, merge by the coordinator).
