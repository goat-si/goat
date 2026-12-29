# Engines, ACP, Screen, CUA & Terminal CPU-Spin, Polling, Probe-Churn & Buffer-Bloat Audit

## Goal
Eliminate measurable idle CPU wakeups, tight polling loops, repeated failing/unauthenticated provider CLI probe churn, redundant hot-path subprocess spawns, and frame/scrollback/buffer memory bloat across `goat2-engine-acp`, `goat2-engine-codex`, `goat2-engine-claude`, `goat2-host-engines/src/engine`, `goat2-host-screen`, `goat2-host-cua`, and `goat2-host-terminal`, while keeping `crates/goat2-host-core/src` at `+0L`.

## Baseline & Audit Evidence
- Baseline commit: `d3a821103c` (`origin/goat2`, 2026-12-29).
- Method: full production-code scan + 4 parallel read-only subsystem audits (verified firsthand in source before patching).

### Confirmed Findings & Fixes (Observed in source @ `d3a821103c`)

#### 1. Polling Loops & Idle Wakeups
- **CUA 40 Hz forever-spinning `cua-human-input` thread** ([gate.rs](../../../crates/goat2-host-cua/src/cua/engine/gate.rs), [human_input.rs](../../../crates/goat2-host-cua/src/cua/human_input.rs), [any_input.rs](../../../crates/goat2-host-cua/src/cua/human_input/any_input.rs)): `InputMonitor` started for live-control takeover never stopped after lease release when `ORDINARY_INPUT_PAUSES == false`. Added `InputMonitor::start_while` + `is_alive()` so the 25 ms polling thread exits automatically once no lease remains and restarts on demand.
- **CUA 200 Hz `cua-secure-watch` thread on Linux/Windows** ([guards.rs](../../../crates/goat2-host-cua/src/cua/engine/guards.rs), [settings_overlay.rs](../../../crates/goat2-host-cua/src/cua/engine/settings_overlay.rs)): `SecureWatch::start_latched` spawned a 5 ms polling OS thread on every desktop observe/screenshot/findText even where `secure_input_active()` is unconditionally `false`. Added `SecureWatch::start_latched_passive` (preserving start/finish probes + `secure_input_rises` atomic latch with zero thread spawn on non-macOS).
- **Codex per-process 5 s `NewLogFiles::watch` loop** ([log_files.rs](../../../crates/goat2-engine-codex/src/log_files.rs)): every live Codex process spawned an independent 5 s `spawn_blocking` loop calling `read_dir` + `open` + `fstat` on all matching log files. Added directory `mtime`/`ctime` stamp gating (with a 2 s coarse-tick rescan margin so same-tick creations are never missed) and bounded backoff (`5s -> 15s`, resetting on change).
- **Terminal `end_processes` 25 ms full-system PID/env sweep** ([server_ops.rs](../../../crates/goat2-host-terminal/src/terminal/service/server_ops.rs)): polled `ports::marked` every 25 ms for up to 4 s (up to 160 full-system `/proc` or `KERN_PROCARGS2` sweeps). Now tracks known PIDs with cheap `is_running()` checks, rescans `ports::marked` at most every 250 ms (+ final confirmation scan before returning), and backs off poll sleep (`25ms -> 100ms`).
- **Claude sync `git ls-files` 10 ms poll on Tokio worker** ([inner_process.rs](../../../crates/goat2-engine-claude/src/engine/inner_process.rs)): offloaded `build_launch` / `build_strict_mcp_launch` / `build_bot_api_confined_launch` (which call `project_mcp::gate_for_launch`) onto `tokio::task::spawn_blocking`.
- **CUA sync `gnome-shell --version` 15 ms poll on Tokio worker** ([linux_gnome.rs](../../../crates/goat2-host-cua/src/cua/permissions/linux_gnome.rs), [linux_env.rs](../../../crates/goat2-host-cua/src/cua/driver/linux_env.rs)): cached GNOME Shell major version per process in `OnceLock` and offloaded the probe onto `spawn_blocking`.

#### 2. Repeated Failing Provider Probes & Redundant Subprocess Spawns
- **Claude unsigned-in 3-CLI probe storm & uncached `--version`** ([probe.rs](../../../crates/goat2-engine-claude/src/probe.rs), [select.rs](../../../crates/goat2-engine-claude/src/probe/select.rs)): wired `VersionCache` into `select_version` for native binaries, and added bounded `unauth_hint` memory (keyed by config dir mtime + `.credentials.json` mtime + env API key presence) so repeated probes of an unsigned-in `claudeAgent` skip speculative `stream-json initialize` spawns and rotation-lock contention while still detecting sign-in via `auth status`.
- **Grok unauthenticated 5+ CLI probe storm & per-probe TLS client** ([probe_grok.rs](../../../crates/goat2-engine-acp/src/probe_grok.rs), [usage_grok.rs](../../../crates/goat2-engine-acp/src/usage_grok.rs)): short-circuited `Unauthenticated` Grok probes before binary-drift `--version` spawns, SHA-256 disk hashing, and 9-20 s `grok agent stdio` ACP handshakes; shared one `reqwest::Client` in `usage_grok`.
- **fx unauthenticated skills skip & concurrent status/models** ([probe_fx.rs](../../../crates/goat2-engine-acp/src/probe_fx.rs)): runs `fx status --json` and `fx models --json` concurrently via `tokio::join!` (preserving unauthenticated model listing parity) and skips `machine_skills` when unauthenticated.
- **Shared ACP & Codex `--version` caching** ([exec.rs](../../../crates/goat2-engine-acp/src/probe_support/exec.rs), [version.rs](../../../crates/goat2-engine-codex/src/probe/version.rs)): wired `VersionCache` into `probe_version` (ACP) and `cli_version` (Codex) for native executables.
- **Codex `chatgpt_models` 30x sync `models_cache.json` reads** ([models.rs](../../../crates/goat2-engine-codex/src/probe/models.rs)): gated reads on async `tokio::fs::metadata` `(mtime, len)` changes and offloaded file read/JSON parse to `spawn_blocking`.
- **CUA `enrich_screen_target_app_icons` 2*N OS app enumerations** ([icons.rs](../../../crates/goat2-host-cua/src/cua/desktop_apps/icons.rs)): lazily captures `collect_live_snapshot` at most once per call and resolves all targets (bundle ID + display name fallback) from that single snapshot.
- **Claude `kill_group` duplicate OS-wide process-table scan** ([process.rs](../../../crates/goat2-engine-claude/src/process.rs)): changed `self.launch_record.clone()` to `self.launch_record.take()` so `Drop` never spawns a second full-system sweep.

#### 3. Frame / Capture / Terminal / Transcript Buffer Bloat & Handle Leaks
- **CUA `TRANSCODE_MEMO` 64 MiB raw PNG retention & Tokio-thread transcode** ([png_to_jpeg.rs](../../../crates/goat2-host-cua/src/cua/live_frames/png_to_jpeg.rs), [driver_source.rs](../../../crates/goat2-host-cua/src/cua/live_frames/driver_source.rs)): replaced retained raw `Vec<u8>` PNG keys with `(sha256: [u8; 32], png_len)` keys, added `clear_transcode_memo()` called on stop/empty targets, and offloaded transcoding to `spawn_blocking`.
- **CUA `Inner::observations` leak** ([mod.rs](../../../crates/goat2-host-cua/src/cua/engine/mod.rs)): stopped inserting empty `ScreenObservations` via `.or_default()` in `drop_bound_target`, and removed `thread` from `observations` in `drop_thread_targets`.
- **CUA `helper_source` unbounded stdout line allocation** ([helper_source.rs](../../../crates/goat2-host-cua/src/cua/live_frames/helper_source.rs)): replaced `BufReader::lines()` with reusable bounded `read_bounded_line` enforcing `MAX_HELPER_LINE_BYTES` during reads.
- **Screen `encode_live_jpeg_with_cap` 4x redundant RGB resizes & base64 pre-check** ([ops_live.rs](../../../crates/goat2-host-screen/src/direct_cdp/ops_live.rs), [worker.rs](../../../crates/goat2-host-screen/src/screen/live_frames/worker.rs)): resizes once per scale (reusing one `jpeg` `Vec<u8>` across the quality ladder) and rejects oversized base64 payloads before decoding.
- **Screen `ControlMediaStreamHub` `active_capture_count` leak & `tab_origins` unbounded growth** ([hub.rs](../../../crates/goat2-host-screen/src/screen/control_media/hub.rs), [broker.rs](../../../crates/goat2-host-screen/src/chrome_bridge/broker.rs)): moved `active_capture_count` into `Arc<AtomicU32>` with a lock-free `ActiveCaptureGuard` constructed before `tokio::spawn` (no mutex lock on drop) and pruned `tab_origins` on `tab.removed` and profile disconnect.
- **Terminal `BoundedHistory` 16 MiB `VecDeque` doubling & unshrunk capacity** ([history.rs](../../../crates/goat2-host-terminal/src/terminal/history.rs)): pre-drops surplus front bytes before `extend` when incoming bytes fit `max_bytes`, and shrinks oversized capacity after `trim`.
- **Terminal `HcClient` writer leak, `Registry::controls` leak, `watch_labels` O(K^2)/unbounded buffer** ([client.rs](../../../crates/goat2-host-terminal/src/terminal/client.rs), [service.rs](../../../crates/goat2-host-terminal/src/terminal/service.rs), [attach.rs](../../../crates/goat2-host-terminal/src/terminal/service/attach.rs)): aborts writer on reader EOF, removes `controls` on `ended` eviction past `KEEP_ENDED`, and uses linear cursor + bounded pending buffer in `watch_labels`.
- **Terminal `BgProcessManager` unbounded ended-entry retention, serial stop stalls, O(K^2) line drain, leaked `monitor_handle`** ([bg_process.rs](../../../crates/goat2-host-terminal/src/bg_process.rs), [bg_process_supervisor.rs](../../../crates/goat2-host-terminal/src/bg_process_supervisor.rs)): added global ended-entry cap (`256`), concurrent `JoinSet` stopping in `end_thread`/`shutdown_all`, linear cursor scanning in `pump_stream`, and `monitor_handle.abort()` on timeout.
- **ACP `Utf8Stream` O(N^2) memmove, `send_gate` fast-path defeat, `registry_engine` map leak, Claude `Wake::frames` cap** ([client_terminals.rs](../../../crates/goat2-engine-acp/src/client_terminals.rs), [send_gate.rs](../../../crates/goat2-engine-acp/src/send_gate.rs), [registry_engine.rs](../../../crates/goat2-host-engines/src/engine/acp/registry_engine.rs), [inner_turns.rs](../../../crates/goat2-engine-claude/src/engine/inner_turns.rs)): linear cursor in `Utf8Stream::push`, bounded `unwritten` + fast-path bypass for non-cancel frames when `registered` is empty, `clear_deleted_instance` removes `probing`/`confirmed`, and `Wake::frames` capped at 512 preserving terminal `result` frames.

## Decisions
- Stayed strictly inside the 7 authorized crate paths (`crates/goat2-host-core/src` `+0L`; untouched: `probe_aside.rs`, `usage_ledger/`, `external_volume.rs`, `providers/auto_refresh.rs`).
- Note on out-of-scope finding: `crates/goat2-host-engines/src/providers/auto_refresh.rs` caps `ERROR_BACKOFF_MS` at 15 min (`STEADY_TTL_MS`) and `PROVISIONAL_BACKOFF_MS` at 5 min (300 s) indefinitely for failing/unauthenticated providers; recorded under Open Gaps rather than editing outside exclusive write scope.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/e951e029` | C3 engines/screen/CUA/terminal perf lane | 7 crates within exclusive write scope | pending commit (2026-12-29) |

## Verification Proofs
- `cargo test -p goat2-host-terminal --lib -- terminal::history bg_process terminal::client::writer_guard` -> 38 passed, 0 failed.
- `cargo test -p goat2-engine-codex --lib -- log_files probe::` -> 29 passed, 0 failed.
- `cargo test -p goat2-engine-claude --lib -- probe::` -> 34 passed, 0 failed (including `repeated_unauthenticated_probe_skips_speculative_initialize`).
- `cargo test -p goat2-engine-acp --lib -- send_gate client_terminals probe_grok probe_fx usage_grok fx_pins_status_and_models grok_pins_models_and_initialize` -> 27 passed, 0 failed.
- `cargo test -p goat2-engine-acp --test probe_status` -> 29 passed, 0 failed.
- `cargo test -p goat2-host-cua --lib -- cua::human_input cua::live_frames::png_to_jpeg cua::live_frames::driver_source cua::live_frames::helper_source cua::desktop_apps cua::permissions::linux_gnome cua::engine::guards` -> 41 passed, 0 failed (3 ignored).
- `cargo test -p goat2-host-engines --lib -- engine::acp` -> 31 passed, 0 failed.
- `cargo test -p goat2-host-screen --lib -- screen::control_media screen::live_frames chrome_bridge::broker direct_cdp::ops_live::frame_cap_tests direct_cdp::ops_live_tests::live_jpegs` -> 33 passed, 0 failed.
- `cargo test -p goat2-host --test vault_fence_starts` -> 1 passed, 0 failed.
- `cargo clippy -p goat2-engine-acp -p goat2-engine-codex -p goat2-engine-claude -p goat2-host-engines -p goat2-host-screen -p goat2-host-cua -p goat2-host-terminal --lib --tests -- -D warnings` -> 0 warnings, 0 errors.
- `cargo fmt --check` -> ok.
- `node scripts/check-discipline.ts d3a821103c HEAD` -> 0 findings.
- `pnpm check:parity` -> 0 findings.
- `pnpm check:ratchets` -> pass.
- `NOT RUN:` macOS/Windows native compilation & Chrome-backed `direct_cdp::ops_live*_tests` (Linux headless environment without local Chrome or macOS/Windows SDKs); full workspace `cargo test --workspace`.

## Open Gaps
1. **P1 (out of exclusive write scope)**: `crates/goat2-host-engines/src/providers/auto_refresh.rs` keeps retrying `Unauthenticated` / `Error` providers every 15 min (`STEADY_TTL_MS`) and provisional catalogs every 5 min forever; recommend extending `ERROR_BACKOFF_MS` / `UNAUTH_BACKOFF_MS` in a follow-up lane owning `crates/goat2-host-engines/src/providers/`.
2. **P2 (deferred)**: ACP `Shared::on_notification` per-chunk `idle_timer` respawn optimization (requires restructuring `Turn.idle_timer` verified directly by `url_completion_tests.rs`), and `ports::pids_only` split for `server_end` (macOS `lsof` skip).
