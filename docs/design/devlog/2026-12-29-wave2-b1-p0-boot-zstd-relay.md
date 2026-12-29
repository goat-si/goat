# Wave 2 Batch 1 P0 Fixes: Boot Shell Stall, O(P^2) Zstd Paging, and ScreenRelay Zombie Watchdog

## Goal
Eliminate three high-impact startup, history-read, and desktop-relay defects from R2-1 while staying strictly inside the Wave 2 Batch 1 exclusive file scope (`crates/goat2-host-core/src` `+0L`, `apps/desktop/src/updates/` `+0L`, `apps/desktop/src/main.ts` `+0L`):
1. **P0 #1 — Double login-shell boot stall (1–6 s typical, up to 47 s worst case):** remove login-shell wait from live-host attach and warm cached Desktop/headless boots while preserving cold Finder launch credentials/proxies/session CA and single-threaded `pre_exec`/`spawn` safety.
2. **P0 #3 — O(P^2) `.jsonl.zst` re-decompression on multi-page backward/forward history reads and WS replay:** load each sealed segment once into a bounded, handle-verified snapshot cache and use single-snapshot `read_after_bounded_sized` on WS replay.
3. **P1 #9b — `ScreenRelay` zombie socket detection:** mirror the host WS 30 s ping / 90 s silence timeout on the Desktop relay client so half-open sockets are torn down, ports disposed, and reconnected automatically.

## Baseline & Audit Evidence
- Baseline commit: `fc119ed77b1dd2e1319e658d8effe1eac89f81db` (`origin/goat2` at lane launch, 2026-12-29).
- Observed before fixes (RED tests run on baseline):
  - `apps/desktop/src/shell/DesktopShellEnvironment.ts`: cached launches without owed live-only env still blocked `hostStartReady` on login-shell discovery; `apps/desktop/src/mainReady.ts` gated `host.start()` behind `hostStartReady` even when attaching to an already running host.
  - `crates/goat2-host/src/main.rs` + `crates/goat2-host-kit/src/shell_environment.rs`: headless host ran a synchronous login-shell probe (`5 s + 20 s` retry, `37 s` budget) on every boot with no disk cache.
  - `crates/goat2-thread-store/src/store/read.rs` + `crates/goat2-host-ws/src/ws/replay_branch.rs`: paging backward through 6 compacted `.jsonl.zst` segments opened zstd `15` times instead of `6` (`paging_backwards_through_compacted_segments_decompresses_each_segment_once` RED failure: `left: 15, right: 6`).
  - `apps/desktop/src/screen/ScreenRelay.ts`: no liveness watchdog timer was armed on open or incoming frames (`ScreenRelay.test.ts` RED failure: `expected an active zombie-socket liveness watchdog timer`).

## Decisions
- **Desktop attach & warm-cache boot (`apps/desktop/src/hostSupervisor.ts`, `mainReady.ts`, `shell/DesktopShellEnvironment.ts`):**
  - Added `HostSupervisor.setSpawnReady(ready)` so attaching to a live host bypasses `shellEnv.hostStartReady` completely; only spawning a new host awaits the gate (with `try/catch` fault tolerance so a rejected gate never strands phase in `"starting"`).
  - Warm cached launches with no owed live-only credentials/proxies await only fast macOS `launchSessionCA` (`#sessionCAReady`, 0 ms on Linux/Windows) and refresh the login shell lazily in the background; cold uncached Finder launches are bounded by `COLD_LAUNCH_SHELL_WAIT_MS = 3_000` with immediate macOS `LC_CTYPE=en_US.UTF-8` fallback on cached launch.
- **Headless host shell hydration (`crates/goat2-host/src/main.rs`, `crates/goat2-host-kit/src/shell_environment.rs`):**
  - Replaced Round 1 background-thread warming after C-Gate Round 1 flagged multi-threaded `pre_exec(setsid)` / unlocked `spawn()` hazards and unused `WarmedShellEnv`.
  - Implemented single-threaded `shell_environment::hydrate_cached(&cfg.data_dir)` called before `tracing_subscriber`, `harden_process()`, and `tokio::runtime` start: warm boots apply hardened `shell-env-cache.json` (`O_NOFOLLOW | O_NONBLOCK`, `fstat` regular file + `uid == getuid()` + `mode & 0o077 == 0`, `Read::take(MAX_CACHE_BYTES + 1)`, `ZDOTDIR` in cache key, `FNM_MULTISHELL_PATH` stripped on load/save) in `<1 ms` with zero shell spawns; cold misses probe single-threaded with tightened `STARTUP_BUDGET = 12 s` / `5 s` retry, apply immediately, and persist atomically via unique nonce temp file (`create_new(true) + mode(0o600) + O_NOFOLLOW`).
- **Bounded single-snapshot `.jsonl.zst` reader (`crates/goat2-thread-store/src/store/{lifecycle.rs,read.rs}`, `crates/goat2-host-ws/src/ws/{replay.rs,replay_branch.rs}`):**
  - Added `load_segment_snapshot` backed by a bounded LRU cache (`76 MiB` max after `shrink_to_fit()`, `8` entries, `15 s` idle TTL, missing-path pruning on insert, root-prefix eviction on `Store::open_inner`).
  - `SegmentCacheKey` opens `seg.path` once and captures `FileId` (Unix `(dev, ino)` and Windows NTFS identity), `file_len`, `modified`, Unix `ctime`, and 16-byte zstd `head`/`tail` (covering trailing XXH64 checksum) so equal-length rewrites cannot collide even on coarse NTFS mtime; post-read key verification closes TOCTOU before insert, and open/mismatch errors evict the path immediately.
  - Note: `gate_delete.rs` and `connector_purge.rs` were outside the Wave 2 Batch 1 exclusive file scope and left untouched; key fingerprinting + 15 s TTL + missing-path pruning guarantee correctness and bounded retention inside scope.
  - `replay_branch.rs` and `replay.rs` use single-snapshot `read_after_bounded_sized` instead of repeated cursor paging.
- **`ScreenRelay` liveness watchdog (`apps/desktop/src/screen/ScreenRelay.ts`):**
  - Added monotonic-clock `livenessTimeoutMs` watchdog (default `90_000 ms`, guarded for `Number.isFinite` and `> 0`, `.unref?.()` on default Node timers), armed on connect and refreshed on open/ping/frame; silence beyond timeout drops the socket, disposes ports, cancels in-flight requests, and schedules backoff reconnect.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/03186cb9` | Wave 2 Batch 1 P0 Fix Lane | Boot shell stall, zstd snapshot paging, ScreenRelay watchdog | Local commit on `fc119ed77b1dd2e1319e658d8effe1eac89f81db` (2026-12-29, delivered as verified git bundle; not pushed) |

## Verification Proofs
All observed on current working tree after C-Gate Round 1 fixes (and re-checked on committed `HEAD`):
- `cargo test -p goat2-host-kit --lib shell_environment` -> `15 passed; 0 failed`
- `cargo test -p goat2-thread-store --lib` -> `191 passed; 0 failed` (including `paging_backwards_through_compacted_segments_decompresses_each_segment_once`: 6 opens across 6 segments, equal-length rewrite invalidation verified)
- `cargo test -p goat2-host-ws --lib replay` -> `52 passed; 0 failed`
- `cargo clippy -p goat2-host-kit -p goat2-thread-store -p goat2-host-ws -p goat2-host --lib --bins -- -D warnings` -> `0 warnings`
- `cargo fmt --check` -> `0 diffs`
- `node --test apps/desktop/src/shell/DesktopShellEnvironment.test.ts apps/desktop/src/hostSupervisor.test.ts apps/desktop/src/mainPostPaint.test.ts apps/desktop/src/mainBootNoReload.test.ts apps/desktop/src/screen/ScreenRelay.test.ts apps/desktop/src/screen/ScreenRelayTabList.test.ts apps/desktop/src/screen/ScreenRelayCancel.test.ts apps/desktop/src/screen/ScreenRelayCancelPorts.test.ts` -> `136 passed; 0 failed; 2 skipped` (`zsh` not installed on Linux runner)
- `pnpm --filter @goat2/desktop typecheck` -> `0 errors`
- `pnpm check:parity` -> `0 findings`
- `pnpm check:ratchets` -> all ratchets `PASS` (all 15 code/test files `<= 1000` lines)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> `0 finding(s)`
- Independent Code C-Gate Review (`gemini-4-neon`, `thought_level: high`):
  - Round 1: `CHANGES_REQUESTED` (5 P1, 3 P2, 3 P3).
  - Round 2: **`PASS`** (0 P0, 0 P1, 0 P2; 1 optional 32-bit-only P3 nit noted).
- `NOT RUN: cargo test -p goat2-host --test electron_run_as_node --test otlp_export` — container lacks system `libstdc++` required by `ort` at `rust-lld` link time (`crates/goat2-host` verified via `cargo clippy -p goat2-host --lib --bins -- -D warnings`).
- `NOT RUN: macOS / Windows native builds and zsh login-shell tests` — executed on Linux container without `zsh`.

## Open Gaps
- **P3 (optional follow-up, outside this lane's exclusive scope):** Wire explicit `evict_segment_cache_path` / `evict_segment_cache_prefix` calls from `crates/goat2-thread-store/src/store/connector_purge.rs` and `gate_delete.rs` for instant pre-TTL eviction on purge/delete.
- **P3 (32-bit nit):** Cast `head.len() as u64` before `.min(file_len)` in `crates/goat2-thread-store/src/store/lifecycle.rs` if 32-bit targets are ever supported.
