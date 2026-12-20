# Native Background Pre-Compaction and In-Turn Stream Retry Recovery

## Goal and baseline

On `origin/goat2` at `a80e8006ed` (originally built on `a468adbc3d59c2c8c3e689b3cc3305157636627c` and cleanly rebased onto `origin/goat2` preserving #6879's `modelProviderMismatch` auto-fork fallback and #6864's GenUI sanitization; branch `feat/ade-precompaction-and-stream-retry-recovery`, Work Class C3), implement two P1 engine latency and turn-streaming resilience upgrades:

1. **Native background pre-compaction wiring** for Codex (`crates/goat2-engine-codex/`) and Claude (`crates/goat2-engine-claude/`) in standalone helper modules with minimal call sites, strict user opt-out preservation, version gating, and per-instance failure latches.
2. **In-turn stream retry partial-response recovery** (`crates/goat2-host-kit/` + `crates/goat2-host-core/src/core/actor/`) so transient mid-turn provider retries preserve emitted partial assistant text, deduplicate overlapping prefixes without duplicating paragraphs, flush non-superseded partials chronologically, and settle cleanly on retry exhaustion.

## Architecture and review decisions

- **Phase A (independent Neon A-Gate, `thr_4321643976f80af1c1dad8b35b267966`):** Identified a P0 `host-core-src-lines` ratchet ceiling risk (46 lines of headroom in `crates/goat2-host-core/src/`). Placed the pure Layer-1 `StreamRetryRecovery` state machine in `crates/goat2-host-kit/src/stream_retry_recovery.rs` with thin actor call sites across all three `ActiveRun` construction sites (`begin_run.rs` x2, `started.rs` x1), `waits.rs`, `engine_events.rs`, and `finish.rs`. Incorporated all A-Gate P1 refinements: `u128`/`i64::MAX`-bounded 85% token limit math, launch `CODEX_HOME` precedence, `origins`-aware `config/read` parsing, scoped RPC rejection retry, per-attempt 3-state `BootExitPolicy`, stderr drain prior to Claude flag-rejection classification, and Windows `USERPROFILE` config directory fallback.
- **Codex (`crates/goat2-engine-codex/src/compaction.rs`):** Enables `features.async_compaction: true` on Codex `>= 0.163.0` (plus 85% `model_auto_compact_token_limit` only when `model_context_window` is explicitly configured and no custom `model_auto_compact_token_limit` is set). Respects user `config.toml`, project `.codex/config.toml`, `origins`-verified `config/read`, CLI `-c`/`--config`/`--enable`/`--disable` (last wins), and environment opt-outs (`GOAT_DISABLE_PRECOMPACTION`, `CODEX_DISABLE_ASYNC_COMPACTION`, `GOAT_CODEX_ASYNC_COMPACTION`). Confined (`bot_api_confined`, `strict_mcp_only_tools`) sessions are excluded. An RPC rejection naming `async_compaction` or `model_auto_compact_token_limit` latches off the instance and retries the thread open once cleanly.
- **Claude (`crates/goat2-engine-claude/src/pre_compaction.rs`):** Injects `"precomputeCompactionEnabled": true` into the trailing `--settings` JSON on normal launches when not opted out (`--settings`, project/local/user `settings.json`, `autoCompactEnabled: false`, `DISABLE_COMPACT`, `DISABLE_AUTO_COMPACT`, `DISABLE_PRECOMPUTE_COMPACTION`, `GOAT_DISABLE_PRECOMPACTION`, `CLAUDE_CODE_PRECOMPUTE_COMPACTION`) and not latched off. A per-attempt `BootExitPolicy` holds speculative boot EOF while startup stderr drains; flag rejection latches off the `provider_instance_id` and performs one clean fallback spawn without spurious `EngineEvent::Exited` or broken turns. `SEND_REFUSED_MEMORY_WITHDRAWN`, timeouts, and spawn errors never latch or retry.
- **Stream retry recovery (`crates/goat2-host-kit/src/stream_retry_recovery.rs` + actor wiring):** Reconciles assistant text deltas and completions across `EngineEvent::ProviderRetry`: same-item chunked prefix deduplication, partial-prefix divergence rollback with paragraph separation, word-boundary suffix-prefix deduplication, new-item superseding replay (buffered until overtaking prior, then atomically retiring prior), chronological flushing of non-superseded pre-retry partials before newer items, blank completion recovery, and redundant-stream retirement on retry exhaustion. Boxed `ActiveRun::steers` to keep `enum Phase` within `clippy::large_enum_variant`.
- **Phase C (independent Neon C-Gate, `thr_73636f33cf6bf3d08ea72e101f0df16b`):** Round 1 returned `BLOCKED` with 3 P1 findings (Codex `GOAT_*` host env opt-outs masked by child `without_host_identity()` prefix scrubbing; same-item suffix-prefix continuation missing pre-retry text on completion; same-item truncated prefix completion duplicating the prefix) and 2 P2 notes. All were fixed with dedicated regression tests, and Round 2 on the same auditor returned **PASS**.

## Verification

Observed fresh on Linux after the final code changes:

- `cargo fmt --check`: exited 0.
- `cargo clippy --locked -p goat2-engine-codex -p goat2-engine-claude -p goat2-host-kit -p goat2-host-core --all-targets -- -D warnings`: exited 0 (0 warnings).
- `cargo test --locked -p goat2-engine-codex compaction`: 11 lib tests + 1 items test passed, 0 failed.
- `cargo test --locked -p goat2-engine-codex --lib external_mcp` and `bot_api_confinement`: passed, 0 failed.
- `cargo test --locked -p goat2-engine-claude pre_compaction`: 5 tests passed (including end-to-end legacy CLI rejection latch and turn recovery), 0 failed.
- `cargo test --locked -p goat2-engine-claude --test launch`: 15 tests passed, 0 failed.
- `cargo test --locked -p goat2-host-kit stream_retry_recovery`: 13 tests passed, 0 failed.
- `cargo test --locked -p goat2-host-core stream_retry_recovery`: 3 actor integration tests passed, 0 failed.
- `pnpm check:ratchets`: exited 0 (`rust-file-lines-over-1000` 133/134, `host-core-src-lines` within ceiling, `goat2-host` facade `+0L`, zero ratchet raises).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `git diff --check origin/goat2 HEAD`: exited 0.

NOT RUN: live Codex/Claude network API calls, cross-OS (macOS/Windows) native runs, and full 10k-test workspace sweeps (per focused local test directive).
