# 2026-12-26 — Memory chunker UTF-8 safety (#7394) and embed-worker RSS lifecycle

## Scope & Work Class
- **Work Class:** C3 (`P -> A -> B -> C -> D`, independent `antigravity` / `gemini-4-neon` `thought_level: "high"` plan audit + code review).
- **Base SHA:** `926720eed4` (re-verified cleanly on `origin/goat2` `178047d8e1`).
- **Strict disjoint file scope (16 files):**
  - `crates/goat2-memory/src/chunker.rs`
  - `crates/goat2-host-kit/src/heap.rs`, `crates/goat2-host-kit/src/pressure/monitor.rs`
  - `crates/goat2-host-memory/src/memory/embed_worker.rs`, `crates/goat2-host-memory/src/memory/embed_helper.rs`, `crates/goat2-host-memory/src/memory/embed_helper/tests.rs`, `crates/goat2-host-memory/src/memory/model_manager.rs`, `crates/goat2-host-memory/src/memory/model_manager/tests.rs`, `crates/goat2-host-memory/src/memory/recall/prewarm.rs`, `crates/goat2-host-memory/src/memory/service.rs`, `crates/goat2-host-memory/src/memory/service/background.rs`, `crates/goat2-host-memory/src/memory/service/semantic.rs`, `crates/goat2-host-memory/src/memory/service/vector_build.rs`
  - `crates/goat2-host-core/src/core/host_open.rs`, `crates/goat2-host-core/src/core/actor/begin_run_helpers.rs`
  - `docs/design/devlog/2026-12-26-memory-chunker-utf8-and-embed-worker-rss.md`
  - Explicitly untouched (disjoint from sibling lanes): `dream*`, `recall/enrich.rs`, `service/policy.rs`, `service/sync.rs`, `settings.rs`, `host_lifecycle.rs`.

## Summary of Fixes
1. **Issue #7394 (`crates/goat2-memory/src/chunker.rs`):**
   - Fixed `extract_bullet_bracket_date`: replaced manual `is_char_boundary(11)` + `&after_open[10..11]` with `let date = after_open.get(..10)?; if after_open.as_bytes().get(10) != Some(&b']') { return None; } extract_iso_date_prefix(date)`.
   - Simplified `extract_iso_date_prefix` to use `trimmed.get(..10)?`.
   - Guarded `body_offset` in `chunk_markdown_doc` to always align to a UTF-8 char boundary.
   - Audited all byte slices in `chunker.rs` for UTF-8 safety.
2. **Process Footprint & Additive Multi-Hook Watchdog (`crates/goat2-host-kit`):**
   - `heap.rs`: added `current_process_footprint_bytes()` (Linux `/proc/self/statm` resident bytes * page size; macOS `libc::proc_pid_rusage(RUSAGE_INFO_V2).ri_phys_footprint`; `None` elsewhere).
   - `pressure/monitor.rs`: kept `set_watchdog_hook` (primary slot) intact and added additive `add_watchdog_hook` (`watchdog_hooks: Vec<WatchdogHook>`), invoked strictly after releasing `Monitor`'s mutex.
3. **Embed-worker Heap Trim, RSS Ceiling & Max-Age Recycle (`crates/goat2-host-memory/src/memory/embed_worker.rs`, `embed_helper.rs`):**
   - Added `WorkerLimits` (`idle_exit`, `idle_trim_after = 15s`, `max_rss_bytes = 512 MiB` via `GOAT2_EMBED_WORKER_MAX_RSS_BYTES`, `max_age = 600s` via `GOAT2_EMBED_WORKER_MAX_AGE_SECS`; `0` disables).
   - Called `release_free_heap()` after `Request::Load`, after `Request::Embed` (before footprint sampling), and once after `idle_trim_after` without extending the idle-exit deadline; stamped `last_activity` after response flush.
   - Added backwards-compatible `recycling: bool` on `Response`; when RSS or max-age triggers after `Embed`, flushes response with `recycling: true`, unloads backend, releases free heap, and exits cleanly (`0`).
   - `embed_helper.rs`: sets `MALLOC_ARENA_MAX=2` on Linux (`#[cfg(target_os = "linux")]`), re-applies `lower_spawned_priority` after `wait_hello` (post-exec, before `Load` spawns ONNX threads), drains stdout events (bounded up to 50 ms on process exit) before checking clean exit, and transitions cleanly on `recycling: true` / clean exit-0 with zero abandoned requests without calling `record_failure`.
4. **Offloaded Idle Reaper, Pressure Watchdog Wiring & Prewarm Suppression (`model_manager.rs`, `vector_build.rs`, `service.rs`, `service/background.rs`, `service/semantic.rs`, `recall/prewarm.rs`, `host_open.rs`, `begin_run_helpers.rs`):**
   - `model_manager.rs`: offloaded `start_idle_reaper` unload/rearm via `tokio::task::spawn_blocking`, called `release_free_heap()` when `run_with_embedder` detects a gone/recycled session, and added single-flight off-thread `trigger_pressure_unload` + `memory_pressure_probe` + suppression window.
   - `vector_build.rs`: skips cleanly (`Ok(VectorRebuildOutcome::Skipped)`) under memory pressure or clean recycle-cap exhaustion (`RECYCLED_MESSAGE`), transparently re-prewarms up to `MAX_RECYCLE_RELOADS_PER_PASS` (8) on clean mid-rebuild worker recycle, while preserving `Err(err)` propagation for real crashes and hard timeouts.
   - `service.rs` + `host_open.rs`: `MemoryService::attach_pressure_monitor` wires additive `WatchdogHook` (weak `BekkoModelManager` capture, 60s suppression + off-thread unload) and `watch::Receiver<Snapshot>` probe without editing `host_lifecycle.rs` or capturing `host.inner`.
   - Suppressed background embed-worker prewarm under memory pressure across `service.rs`, `service/background.rs` (external FS FTS-only, post-debounce sync, startup), `service/semantic.rs` (including post-download and post-prewarm checks), and `begin_run_helpers.rs` + `recall/prewarm.rs` (`TurnMemoryPrewarm::start_with_embed_prewarm(..., !memory_pressure_active)` keeps Exact + FTS5 + Bot-notes turn recall working under memory pressure while skipping Bekko prewarm).

## Audits & Verification Proofs

### Independent Audits (`antigravity` / `gemini-4-neon`, `thought_level: "high"`)
- **Phase A Plan Audit Round 1:** BLOCK (2 P0, 4 P1, 3 P2, 2 P3) — caught turn-recall drop in `begin_run_helpers.rs`, mid-rebuild `FallbackFtsOnly` wedge, macOS/Linux RSS ceiling headroom (raised to 512 MiB), `embed_helper.rs` drain/EOF races, paused-time `spawn_blocking` test race, and pressure suppression TOCTOU in `background.rs`/`semantic.rs`.
- **Phase A Plan Audit Round 2:** **PASS** (0 P0, 0 P1; 4 P2 guardrails incorporated into implementation).
- **Phase C Code Review Round 1 (`af8c78b397`):** BLOCK (0 P0, 2 P1, 3 P2, 2 P3) — fixed bounded stdout drain on `has_exited()`, recycle-cap skip, post-write `last_activity`, idle-trim test coverage, pre-prewarm pressure check, and post-prewarm pressure unload (`5e677779be`).
- **Phase C Code Review Round 2 (`5e677779be`):** BLOCK (0 P0, 1 P1 regression) — fixed `vector_build.rs` to distinguish clean recycle (`RECYCLED_MESSAGE` + `clean_recycle_exhausted`) from real worker crashes/timeouts (`87ea6fb9d4`).
- **Phase C Code Review Round 3 (`87ea6fb9d4`):** **PASS** (0 P0, 0 P1, 0 P2, 0 P3).

### Red -> Green Proof (Issue #7394)
- **Red (before fix):** `cargo test -p goat2-memory --lib chunker` failed 3/3 new tests (`issue_7394_bracket_tags_in_hangul_and_cjk_never_panic`, `issue_7394_memory_store_search_succeeds_with_korean_bracket_tag_file`, `multibyte_cjk_emoji_and_combining_fuzz_never_panics_in_chunker`) with `panicked at crates/goat2-memory/src/chunker.rs:388:19: start byte index 10 is not a char boundary; it is inside '오' (bytes 8..11) of '메모] 오늘 회의'`.
- **Green (after fix):** `cargo test -p goat2-memory --lib chunker` passed 7/7; full `cargo test -p goat2-memory` passed 186/186.

### Final Verification Matrix (commit `e467e02694` / rebased patch v4 on `origin/goat2` `178047d8e1`)
- **Linux (`lidge`, `e2e5b94365` on `178047d8e1`):**
  - `cargo fmt --all -- --check`: exit 0
  - `cargo clippy -p goat2-memory -p goat2-host-kit -p goat2-host-memory --all-targets -- -D warnings`: exit 0
  - `cargo check -p goat2-host-core --tests`: exit 0
  - `cargo test -p goat2-host-kit --lib heap`: exit 0 (2 passed, 0 failed)
  - `cargo test -p goat2-host-kit --lib pressure::monitor::watchdog_hooks_tests`: exit 0 (1 passed, 0 failed)
  - `TMPDIR=/tmp cargo test -p goat2-memory`: exit 0 (186 passed, 0 failed)
  - `TMPDIR=/tmp cargo test -p goat2-host-memory`: exit 0 (423 passed, 0 failed, 1 ignored; includes `linux_worker_sets_malloc_arena_max_to_2`)
- **macOS (`mac-studio`, `3346f1f5f5` on `178047d8e1`):**
  - `cargo fmt --all -- --check`: exit 0
  - `cargo clippy -p goat2-memory -p goat2-host-kit -p goat2-host-memory --all-targets -- -D warnings`: exit 0
  - `cargo test -p goat2-host-kit --lib heap`: exit 0 (2 passed, 0 failed; proves `proc_pid_rusage(RUSAGE_INFO_V2).ri_phys_footprint`)
  - `cargo test -p goat2-host-kit --lib pressure::monitor::watchdog_hooks_tests`: exit 0 (1 passed, 0 failed)
  - `cargo test -p goat2-host-memory --lib memory::embed_helper`: exit 0 (23 passed, 0 failed)
  - `cargo test -p goat2-host-memory --lib memory::model_manager`: exit 0 (17 passed, 0 failed)
  - `cargo test -p goat2-host-memory --lib memory::recall::prewarm`: exit 0 (3 passed, 0 failed)
- **Layer check:** `python3 scripts/check-layers.py --manifests`: exit 0 (78 crates, 0 violations).
- **NOT RUN:** Windows native compile/test (`current_process_footprint_bytes()` compiles to `None` fallback on non-Linux/macOS); whole-workspace `cargo test --workspace` (crate-scoped per lane packet); live ONNX Runtime RSS profiling on production hosts.
