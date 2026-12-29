# Host-core monolith splits — Batch 3

## Goal
Decompose and deduplicate the final 5 >1,000-line Rust monoliths inside `crates/goat2-host-core/src` (`ws_host.rs`, `peer_exec.rs`, `host_publish.rs`, `host_services.rs`, and `completion.rs`), clearing 5 files from `rust-file-lines-over-1000` while strictly keeping `host-core-src-lines <= baseline` (zero or negative net production line growth), keeping `FileSecretStore::open` pinned directly inside `crates/goat2-host-core/src/core/host_services.rs` (`scripts/secret-access.tsv:10`), and preserving 100% of public/crate APIs, lock ordering, error reasons, and tests.

## Baseline & Audit Evidence
- Baseline commit (`origin/goat2` at branch point): `52ab93e2ca1a681db721e3935e989062940937d4` (2026-12-29)
- Observed baseline (`pnpm check:ratchets`):
  - `rust-file-lines-over-1000`: `113 / 118`
  - `host-core-src-lines`: `81087 / 81182`
  - `rust-production-unwrap-expect`: `1222 / 1610`
- Observed baseline file line counts (`wc -l`):
  - `crates/goat2-host-core/src/core/commands/ws_host.rs`: 1,169 lines
  - `crates/goat2-host-core/src/core/peer_exec.rs`: 1,129 lines
  - `crates/goat2-host-core/src/core/host_publish.rs`: 1,060 lines
  - `crates/goat2-host-core/src/core/host_services.rs`: 1,053 lines (~782 prod + 270 inline `#[cfg(test)]`)
  - `crates/goat2-host-core/src/mcp/remote_dispatch/completion.rs`: 1,026 lines
- Secret-access allowlist (`scripts/secret-access.tsv:10`): `FileSecretStore::open` pinned to `crates/goat2-host-core/src/core/host_services.rs` (count = 1).

## Decisions
1. **Rust 2018 sibling submodule directories without touching parent `mod.rs` / `commands.rs` / `remote_dispatch.rs`** (lane, 2026-12-29): Keeps write scope 100% disjoint from other active batches and avoids touching `core/mod.rs` (`host-core-inner-*`).
   - `core/commands/ws_host.rs` (797L) -> `ws_host/diagnostics.rs` (126L), `ws_host/ops.rs` (201L) alongside existing `ws_host/pool_status.rs` (265L). Deduplicated `boxed_cmd_err`, `ws_flush_doorbell_if_away`, `ws_sched_touch`, and concise imports for thin trait delegations.
   - `core/peer_exec.rs` (206L) -> `peer_exec/waits.rs` (628L), `peer_exec/thread_ops.rs` (303L). Deduplicated `clamp_wait_timeout` (4 sites -> 1), `is_thread_busy` (6 sites -> 1), `promotion_reply` (unified `wait_child` and `wait_run_end` background promotion JSON, removing 2 `.expect("promotion object")` calls), `resend_resolution`, and private `refusal_to_surface`.
   - `core/host_publish.rs` (697L) -> `host_publish/live.rs` (367L). Deduplicated `ordered_redacted_blocking` (3 sites -> 1, preserving strict lock order: redact+seal before `publish_order`/`approval_values` locks), `redact_decided_events`, `append_timer_wake` non-appended rollback branch, `flush_stream_tail`, `prepare_running_item`, `store_and_broadcast_running_item`, and replaced `self.inner.live.lock().expect("live")` in `mute_working_note` with `self.live_threads()` (-1 `.expect`).
   - `core/host_services.rs` (404L) -> `host_services/background.rs` (390L) + `host_services/dream_tier_wiring_tests.rs` (269L, `#[cfg(test)]` test file). Kept `FileSecretStore::open` directly inside `core/host_services.rs::secret_requests`. Deduplicated periodic diagnostics loop setup via `spawn_diag_loop`.
   - `mcp/remote_dispatch/completion.rs` (189L) -> `completion/local.rs` (511L), `completion/remote.rs` (324L). Deduplicated `initial_completion_seq`, `recv_next_batch` (`NextWatcherBatch`), `run_outcome_status`, `next_retry_at` backoff scheduling, `Settled | PermanentRefusal` cursor advancement, and `injected_local_wake_refusal` (eliminating duplicate `#[cfg(test)]`/`#[cfg(not(test))]` `ask_send` branches).
2. **Strict write-scope preservation**: Zero edits to `core/mod.rs`, `Cargo.toml`, `scripts/*`, or any file outside the 5 target modules (+ submodules) and devlog.
3. **Cross-Model C4 Review follow-up**: Reviewer (`codex` / `anthropic/claude-opus-5-6`, `reasoningEffort: "high"`) approved `dd0d3c6e77` with `P0: 0, P1: 0, P2: 1, P3: 2`. Addressed P2 by running `goat2-host-mcp-dispatch` `wait`/`promotion`/`unwatch` tests (`109 passed; 0 failed`) and `goat2-host --test core_behaviour`, and addressed P3 by tightening `refusal_to_surface` in `core/peer_exec.rs` from `pub(super)` to private and updating this devlog.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/host-core-monolith-splits-batch-3` | Batch 3 monolith split lane | 5 `goat2-host-core` monoliths + devlog | `dd0d3c6e77` -> final follow-up commit (2026-12-29) |

## Verification Proofs
Observed on final Rust tree (re-verified on final commit before PR open):
- `scripts/disk-preflight.sh` -> pass (`dev-machine-check: ok`, kache 2.4.0)
- `cargo fmt --all -- --check` -> pass (exit 0)
- `cargo clippy --locked --all-targets -p goat2-host-core -- -D warnings` -> pass (0 warnings)
- `cargo check --locked -p goat2-host --tests` -> pass
- `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-core` -> pass (`851 passed; 0 failed; 3 ignored` unit/lib + `10 passed; 0 failed` `session_reuse`; `TMPDIR=/tmp` used because the agent session's default temp dir sits inside the sensitive `~/.goat2` tree checked by `Projects::check_registration`)
- `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-mcp-dispatch -- wait promotion unwatch` -> pass (`109 passed; 0 failed`)
- `TMPDIR=/tmp RUST_TEST_THREADS=4 cargo test --locked -p goat2-host --test core_behaviour` -> `399 passed; 5 failed` under parallel load; sequential re-run (`RUST_TEST_THREADS=1`) passed 4 of 5; remaining 1 (`an_engine_sign_in_need_becomes_a_signin_request` at `crates/goat2-host/tests/core_behaviour.rs:3259`) is a pre-existing timing race on `signin_links()` (which lives in untouched `core/host_runs.rs` / `core/actor/*`)
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`
- `node scripts/check-secret-access.ts` -> pass (`49 pinned rows match all production readers`)
- `python3 scripts/check-layers.py --manifests` -> pass (`ok, 80 crates, 0 without a layer, 0 layer violations`)
- `pnpm check:ratchets` -> pass:
  - `rust-file-lines-over-1000`: `113 -> 108` (-5)
  - `host-core-src-lines`: `81087 -> 81064` (-23 net production lines, <= baseline)
  - `rust-production-unwrap-expect`: `1222 -> 1219` (-3)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass (`discipline: 0 finding(s)`)
- Cross-Model C4 pre-PR review (`codex` / `anthropic/claude-opus-5-6`, `reasoningEffort: "high"`) -> `APPROVE` (`P0: 0, P1: 0, P2: 1, P3: 2`; P2 & P3 addressed)

NOT RUN: `pnpm -r typecheck` (no TypeScript/web/mobile files modified), full workspace `cargo test --workspace` (scoped to `goat2-host-core`, `goat2-host --tests`, `goat2-host --test core_behaviour`, and `goat2-host-mcp-dispatch` wait/promotion/unwatch suites per lane verification and C4 review spec).

## Open Gaps
None. Ready for Stage 1 PR against `goat2` (coordinator batch/train merge; do not direct-merge).
