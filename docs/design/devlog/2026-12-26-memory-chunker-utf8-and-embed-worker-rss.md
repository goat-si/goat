# 2026-12-26 — Memory chunker UTF-8 safety (#7394) and embed-worker RSS lifecycle

## Scope & Work Class
- **Work Class:** C3 (`P -> A -> B -> C -> D`, independent `antigravity` / `gemini-4-neon` `thought_level: "high"` plan audit + code review).
- **Base SHA:** `926720eed4` (`origin/goat2`)
- **Strict disjoint file scope:**
  - `crates/goat2-memory/src/chunker.rs`
  - `crates/goat2-host-kit/src/heap.rs`, `crates/goat2-host-kit/src/pressure/monitor.rs`
  - `crates/goat2-host-memory/src/memory/embed_worker.rs`, `crates/goat2-host-memory/src/memory/embed_helper.rs` (+ tests), `crates/goat2-host-memory/src/memory/model_manager.rs` (+ tests), `crates/goat2-host-memory/src/memory/recall/prewarm.rs`, `crates/goat2-host-memory/src/memory/service.rs`, `crates/goat2-host-memory/src/memory/service/background.rs`, `crates/goat2-host-memory/src/memory/service/semantic.rs`, `crates/goat2-host-memory/src/memory/service/vector_build.rs`
  - `crates/goat2-host-core/src/core/host_open.rs`, `crates/goat2-host-core/src/core/actor/begin_run_helpers.rs`
  - Explicitly untouched (disjoint from sibling lanes): `dream*`, `recall/enrich.rs`, `service/policy.rs`, `service/sync.rs`, `settings.rs`, `host_lifecycle.rs`.

## Plan (Phase P — Revised after Plan Audit Round 1)
1. **Issue #7394 (`crates/goat2-memory/src/chunker.rs`):**
   - Fix `extract_bullet_bracket_date`: replace manual `is_char_boundary(11)` + `&after_open[10..11]` with `let date = after_open.get(..10)?; if after_open.as_bytes().get(10) != Some(&b']') { return None; } extract_iso_date_prefix(date)`.
   - Simplify `extract_iso_date_prefix` to use `trimmed.get(..10)?`.
   - Guard `body_offset` in `chunk_markdown_doc` to always align to a UTF-8 char boundary.
   - Red -> green tests for all 7 lines in issue #7394 + end-to-end `MemoryStore` repro + multi-byte Hangul/CJK/emoji fuzz cases.
2. **Process Footprint & Multi-Hook Pressure Monitor (`crates/goat2-host-kit`):**
   - `heap.rs`: add `current_process_footprint_bytes()` (`#[cfg(target_os = "linux")]` `/proc/self/statm` resident bytes * page size; `#[cfg(target_os = "macos")]` `libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V2, (&raw mut info).cast::<libc::rusage_info_t>())` -> `ri_phys_footprint`; `None` elsewhere).
   - `pressure/monitor.rs`: keep `watchdog_hook: Option<WatchdogHook>` (`set_watchdog_hook`) intact and add additive `watchdog_hooks: Vec<WatchdogHook>` (`add_watchdog_hook`), invoked strictly after releasing `Monitor`'s mutex.
3. **Embed-worker Heap Trim, RSS & Age Recycle (`crates/goat2-host-memory/src/memory/embed_worker.rs`):**
   - Add `WorkerLimits` (`idle_exit`, `idle_trim_after = 15s`, `max_rss_bytes = 512 MiB` via `GOAT2_EMBED_WORKER_MAX_RSS_BYTES`, `max_age = 600s` via `GOAT2_EMBED_WORKER_MAX_AGE_SECS`; `0` disables RSS/age limit).
   - Keep `serve(...)` signature delegating to `serve_with_limits(..., WorkerLimits::for_idle_only(idle), || None)` so in-process unit tests never self-recycle on test-binary RSS; `run_from_args` uses `WorkerLimits::from_env()` and `current_process_footprint_bytes`.
   - Call `release_free_heap()` after `Request::Load`, after `Request::Embed` (strictly *before* reading `current_process_footprint_bytes()`), and once after `idle_trim_after` of inactivity (without resetting `last_activity` / idle exit deadline; loop timeout = `min(remaining_idle_exit, remaining_max_age, remaining_idle_trim_if_untrimmed)`).
   - Add backwards-compatible `#[serde(default, skip_serializing_if = "std::ops::Not::not")] pub recycling: bool` on `Response`. If RSS or age threshold exceeded after `Embed`, flush response with `recycling: true`, unload backend, `release_free_heap()`, and exit cleanly (0). If idle/max-age/idle-RSS threshold exceeded while idle, unload, `release_free_heap()`, and exit cleanly (0).
4. **Helper Backend Clean Recycle, Linux `MALLOC_ARENA_MAX=2`, Post-Hello Renice (`embed_helper.rs`):**
   - `Worker::spawn`: on `#[cfg(target_os = "linux")]`, set `cmd.env("MALLOC_ARENA_MAX", "2")` before `extra_env`.
   - `HelperBekkoInferenceBackend::load`: after `worker.wait_hello(...)` succeeds (before `Request::Load`), on `#[cfg(unix)]` call `lower_spawned_priority(worker.child.id(), WORKER_NICE)` (idempotent; ensures post-exec main thread and ONNX threads inherit nice +10).
   - Add `Worker.recycling_seen: bool`, `Failure::Recycled`, `Worker::drain_events()`, and `Worker::is_clean_exit()` (requires `abandoned.is_empty()` after draining events, and either `recycling_seen` or bounded `try_wait()` exit status 0).
   - Always drain `self.events` *before* checking `has_exited()` / `is_clean_exit()` in `is_loaded()` and `settle_ready()`. In `Worker::request()`, latch `recycling_seen` on any settled response; if an abandoned response had `recycling: true` or `Event::Closed` arrives with `recycling_seen`, return `Err(Failure::Recycled)`.
   - On `response.recycling == true` (in `embed_batch`) or `Failure::Recycled` or clean exit in `is_loaded()`, transition cleanly to unloaded without `record_failure`.
5. **Model Manager Offloaded Reaper & Pressure State (`model_manager.rs`):**
   - Store `memory_pressure_probe`, `pressure_suppress_until`, and single-flight `pressure_unload_in_flight: AtomicBool` on `BekkoModelManager` (`is_memory_pressure_active()`, `set_memory_pressure_probe()`, `suppress_prewarm_for()`, `trigger_pressure_unload()`).
   - In `run_with_embedder`: call `release_free_heap()` after dropping `guard` when session went away / recycled.
   - In `start_idle_reaper`: pre-check due work, then offload `maybe_unload_if_idle_nonblocking()` + `maybe_rearm_after_backend_failure()` via `tokio::task::spawn_blocking` (handling `JoinError` cleanly). Update paused-time reaper test in `model_manager/tests.rs` to await `watch_status().wait_for(|st| st.state == ReadyUnloaded)`.
6. **Mid-Rebuild Recycle/Pressure Safety & Memory-Pressure Guards (`vector_build.rs`, `service.rs`, `service/background.rs`, `service/semantic.rs`, `recall/prewarm.rs`, `host_open.rs`, `begin_run_helpers.rs`):**
   - `vector_build.rs`: skip rebuild cleanly (`Ok(VectorRebuildOutcome::Skipped)`) if `mm.is_memory_pressure_active()` before or during build (never calls `record_semantic_failure`, so state stays `ReadyUnloaded`, never wedged in `FallbackFtsOnly`). If a worker cleanly recycles mid-rebuild (`ReadyUnloaded` while `!cancel && !mm.is_memory_pressure_active()`), transparently `mm.prewarm()` once and continue the remaining batches without discarding earlier batches.
   - `service.rs`: `MemoryService::attach_pressure_monitor(&Arc<Self>, monitor: &Monitor, pressure_rx: watch::Receiver<Snapshot>)` wires additive `WatchdogHook` (suppresses prewarm for 60s + single-flight off-thread `mm.unload()`) and `memory_pressure_probe` (`memory_pressure_active(&pressure_rx.borrow())`).
   - Suppress embed-worker prewarm under memory pressure in:
     - `service.rs`: `maybe_schedule_background_prewarm()`, `schedule_vector_sync()`
     - `service/background.rs`: `handle_external_fs_changes` (FTS-only when pressure active), `vector_sync_dirty` loop (re-check after debounce sleep), `start_background` startup prewarm
     - `service/semantic.rs`: `spawn_background_download` (already-installed branch), `spawn_prewarm_and_sync_vectors` (entry + before prewarm + before vector build)
     - `recall/prewarm.rs` + `begin_run_helpers.rs`: add `TurnMemoryPrewarm::start_with_embed_prewarm(..., allow_embed_prewarm: bool)`; in `begin_run_helpers.rs`, pass `allow_embed_prewarm = !memory_pressure_active(&self.host.pressure())` so Exact + FTS5 + Bot-notes turn recall STILL runs under memory pressure while Bekko embed-worker prewarm is skipped!
   - `host_open.rs`: call `host.inner.secrets.memory().attach_pressure_monitor(host.inner.pressure.monitor(), host.watch_pressure());` (holds zero refs to `host.inner`, zero edits to `host_lifecycle.rs`).

## Audits & Verification
- **Phase A Plan Audit Round 1 (`thr_52dc491202989ef23e683546b11929f1`, `antigravity` / `gemini-4-neon` high):** BLOCK (2 P0, 4 P1, 3 P2, 2 P3). All resolved in revised plan above.
- **Phase A Plan Audit Round 2:** pending.
- **Phase B / C Verification:** pending.
