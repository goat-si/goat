# Wave 2 Batch 2 — TTFT & Streaming Latency (Checkpoint, Engines/Skills, Mobile Coalescer, OpenCode v2)

## Goal
Eliminate four R2-1 TTFT and streaming latency bottlenecks without regressing checkpoint restore safety, engine/skill invalidation fidelity, mobile frame ordering/backpressure, or OpenCode v2 setup semantics:
1. **[P0-2] Checkpoint pre-run & Turn-0 overhead**: remove duplicate/unconditional undo/restored/redo git spawns, gate revert ref cleanup on actual presence, parallelize independent capture probes, and fast-path clean Turn-0 baselines.
2. **[P1-2] ACP/Claude double-spawn & unconditional skill filesystem walk**: cache ACP preflight winners and Claude binary selection with path/symlink/metadata/script-content/env invalidation, cache skill root discovery with settle + stat stamps + trust-policy validation, and reuse `GlobalSkills` catalog scans during turn skill resolution.
3. **[P1-6] Mobile double-48ms delta coalescer**: remove stacked 48ms + 48ms coalescing windows across `CoalescedFrameBatcher` and `ThreadSessionCoalescer` while preserving FIFO ordering, backpressure, and existing untagged/backfill/streaming-finish contracts.
4. **[P2-3] OpenCode v2 sequential setup calls**: parallelize independent RPC awaits during fresh session open and session resume using `tokio::join!` / `tokio::try_join!`.

## Baseline & Audit Evidence
- Baseline: started from `origin/goat2` @ `09b7e17717`, rebased cleanly onto `origin/goat2` @ `bbc8bb6a7f` (Train #7, 2026-12-29).
- **P0-2 (observed via RED test `checkpoint::tests::before_run_eliminates_duplicate_and_unnecessary_undo_git_spawns`)**:
  - `crates/goat2-host-checkpoint/src/checkpoint/before_run.rs` invoked `archive_and_delete_undo_ref` and `delete_undo_ref` unconditionally before and after baseline/turn capture (4 redundant spawns + 4 duplicate back-to-back spawns), resulting in 23 sequential git spawns on Turn 0 and 11 on Turn N.
  - `crates/goat2-host-checkpoint/src/checkpoint/capture.rs` issued sequential read-only probes (`rev-parse`, `ls-files`, `status`) and wrote full temp-index snapshots even on a clean Turn-0 worktree matching `HEAD^{tree}`.
- **P1-2 (observed via RED tests)**:
  - `crates/goat2-engine-acp/src/engine/factory_start.rs` re-probed candidate binaries on every start (`startup_path_caches_preflight_winner_and_invalidates_on_binary_change` showed bad candidate spawned 2x and winner double-spawned).
  - `crates/goat2-engine-claude/src/probe/select.rs` re-probed every candidate on every start (`select_version_caches_resolved_candidate_and_invalidates_on_change` showed bad candidate spawned 2x).
  - `crates/goat2-host-skills/src/skills/roots.rs` walked the filesystem on every call (`discover_skill_roots_caches_unchanged_roots_and_invalidates_on_change` showed 5 rescans instead of 0).
  - `crates/goat2-host-skills/src/skills/turn.rs` bypassed `GlobalSkills.catalog` (`turn_skill_resolution_reuses_catalog_without_rescanning_unchanged_roots` showed 0 catalog scans).
- **P1-6 (observed via RED test `wave2_perf_ffi::default_frame_batcher_does_not_stack_48ms_window_on_session_coalescer`)**:
  - `crates/goat2-client-ffi/src/batcher_ffi.rs` set `default_frame_batcher_config().window_ms = 48`, stacking on top of `ThreadSessionCoalescer`'s 48ms streaming window (`48-96ms` worst-case latency).
- **P2-3 (observed via RED test `v2::session::session_tests::open_parallelizes_independent_resume_and_create_setup_calls`)**:
  - `crates/goat2-engine-opencode/src/v2/session/mod.rs` awaited `model.list` before `session.create` on fresh open and awaited `model.list`, `session.get`, `session.active`, `permission.list`, `form.list`, `inbox.list`, and cleanup RPCs sequentially on resume.

## Decisions
- **Checkpoint single-ref-scan piggybacking**: added `ThreadRevertRefs` and `rebuild_index_and_reverts` / `index_with_reverts` (`crates/goat2-host-checkpoint/src/checkpoint/mod.rs`, `index_store.rs`) so one `git for-each-ref` over `thread_refs_prefix` yields turn refs plus `undo`/`restored`/`redo` presence, allowing `before_run.rs` and `after_run.rs` to skip revert ref writes when absent and batch cleanup via `update-ref --no-deref --stdin` (`restore.rs`). Added `capture_probe.rs` for parallel read-only probes and clean Turn-0 `HEAD^{tree}` reuse.
- **Engine/skill caching with fail-closed invalidation**:
  - ACP (`factory_start.rs`, `preflight_cache.rs`) and Claude (`select.rs`): bounded 64-entry process caches keyed by salted hash of inputs/cwd/env and candidate prefix stamps captured before probing and verified unchanged after probing (canonical path, symlink/target metadata, unix dev/ino/ctime, and content digest for small non-native scripts <= 64 KiB); Claude layers `SELECT_CACHE` over Train #7 `cached_version_probe`; ACP evicts on live launch failure without altering `failure.retryable`.
  - Skills (`roots.rs`, `roots_cache.rs`, `turn.rs`): bounded 64-entry root cache with 2s settle window, stat stamps across all watched host/workspace/ancestor/harness/plugin/marketplace/manifest paths and parent dirs, trust-policy checks, and home-move env hashing; `turn.rs` lazily queries `self.catalog.skills_of(ordered_roots)` once per turn with direct-folder fallback. Deleted dead replaced uncached lookup helpers in `disk.rs` and `scan.rs` (0 production consumers).
- **Mobile coalescer cadence without breaking legacy contracts**:
  - Preserved `DEFAULT_STREAM_COALESCE_MS = 48` for untagged legacy `enqueue_delta` tests and backfill contracts.
  - Exposed `CoalescedFrameBatcher::DEFAULT_ACTIVE_WINDOW_MS = 16` (`crates/goat2-client-core/src/batcher/mod.rs`) and used it in `default_frame_batcher_config()` (`crates/goat2-client-ffi/src/batcher_ffi.rs`).
  - Added `ThreadSessionCoalescer::STREAMING_FOREGROUND_WINDOW_MS = 16`, `with_streaming_window_ms`, and `with_idle_fast_path` (`crates/goat2-client-core/src/activity/session.rs`, data types extracted to `session_types.rs`), wiring `ThreadSessionHandle` (`crates/goat2-client-ffi/src/thread_session_ffi/handle.rs`) to `with_streaming_window_ms(16)` so foreground streaming cuts worst-case stacked delay from `48-96ms` to `16-32ms` while keeping streaming-finish coalescing semantics intact and updating `last_flushed_at_ms` on all flush paths (`switched_out`, empty/duplicate `is_final`).
- **OpenCode v2 parallel waves**: parallelized fresh open (`model.list` + `session.create` when no explicit variant is requested) and resume into three concurrent waves (`model.list` + `session.get` + `session.active`; `permission.list` + `form.list` + `inbox.list`; concurrent cancellations alongside sequential `session.update` -> optional `session.move`).

## C-Gate R1 Review & Fixes (prior HEAD `e606bb70c9`)
Independent Code C-Gate R1 returned FAIL (0 P0, 1 P1, 4 P2). All 5 findings were fixed with regression tests before R2:
- **P1 (`goat2-host-skills/src/skills/roots.rs`, extracted `roots_cache.rs`)**: expanded watched paths to cover all plugin/harness/marketplace config and manifest files, parent directories, and manifest-referenced skill roots (`discover_skill_roots_invalidates_on_plugin_and_manifest_edits`).
- **P2-1 (`goat2-host-checkpoint/src/checkpoint/capture_probe.rs`)**: passed `index_cfg` and `--ignore-submodules=none` to `is_clean_worktree_under` so Turn-0 fast path detects submodule gitlink changes even under `diff.ignoreSubmodules=all` (`clean_turn_zero_fast_path_detects_submodule_gitlink_changes_when_ignored`).
- **P2-2 (`goat2-engine-acp/src/engine/factory_start.rs`, extracted `preflight_cache.rs`)**: captured candidate stamps before probing and required them unchanged after probing (eliminating mid-probe race), and included `launch.cwd` in `preflight_cache_key`.
- **P2-3 (`goat2-client-core/src/activity/session.rs`)**: updated `session.last_flushed_at_ms = Some(now_ms)` on `switched_out` and empty/duplicate `is_final` flushes under `idle_fast_path` (`idle_fast_path_updates_last_flushed_at_on_switched_out_and_empty_final_flushes`).
- **P2-4 (`goat2-engine-opencode/src/v2/session/mod.rs`)**: kept `session.update` and `session.move` sequential on the same session ID while remaining concurrent with cleanup cancellations.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/1a96c5d9` | W2-B2-TTFT-CHECKPOINT-ENGINES-COALESCER | P0-2, P1-2, P1-6, P2-3 (bundle delivery, no push) | base `bbc8bb6a7f` (Train #7, 2026-12-29); code verified on `34a454fa0c` |

## Verification Proofs
Verified on exact code HEAD `34a454fa0c` (followed by devlog-only update re-checked with `check-discipline`, `check:parity`, and `check:ratchets`):
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-checkpoint -p goat2-engine-acp -p goat2-engine-claude -p goat2-host-skills -p goat2-client-core -p goat2-client-ffi -p goat2-engine-opencode` -> PASS (`4827 passed; 0 failed; 8 ignored` across all 7 crates).
- `cargo clippy --locked -p goat2-host-checkpoint -p goat2-engine-acp -p goat2-engine-claude -p goat2-host-skills -p goat2-client-core -p goat2-client-ffi -p goat2-engine-opencode --all-targets -- -D warnings` -> PASS.
- `cargo fmt --all -- --check` -> PASS.
- `pnpm check:parity` -> PASS (`surface parity: 0 finding(s)`, `client parity pairs: 81 pairs, 0 finding(s)`).
- `pnpm check:ratchets` -> PASS (0 regressions).
- `node scripts/check-discipline.ts HEAD~1 HEAD` -> PASS (`discipline: 0 finding(s)`).
- Independent Code C-Gate Review Round 2 (`gemini-4-neon`, `thought_level: high`, `thr_728f14e64218b5be9cfc8e3797c408f7`) -> **VERDICT: PASS (0 P0, 0 P1, 0 P2, 0 P3)**.
- NOT RUN: full workspace `cargo test --workspace` (other crates out of lane scope); macOS/Windows native builds and live iOS/Android simulator/emulator tests (Linux environment; zero changes under `apps/**`).

## Open Gaps
- None. Bundle (`wave2-b2-ttft.bundle`), `pr-body.md`, and `SHA256SUMS` delivered via `origin.report`; worktree left clean pending merge confirmation.
