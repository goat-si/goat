# WSL2 Distribution Discovery & Overload Host Thread Offload Planner

## Scope

Base `a80e8006ed2d3966d4bc2fbb53b51e29626ad519` (`origin/goat2`), branch `feat/ade-wsl2-path-discovery-and-overload-offload-planner`.

Two disjoint, zero-conflict P1 cross-platform and fleet Rust foundations (Work Class C3/C4, zero UI changes, zero new dependencies in `Cargo.lock`, zero edits to `crates/goat2-host/`, `crates/goat2-host-core/`, or `crates/goat2-fleet/`).

## Decisions

1. **P1 — WSL2 Distro Discovery & Bidirectional Path Normalization (`crates/goat2-host-kit/src/wsl.rs`, `wsl_tests.rs`; `7896ccb73`, `41728da1f`)**
   - Wired into `crates/goat2-host-kit/src/lib.rs` with a single `pub mod wsl;`.
   - Implemented cross-platform `decode_wsl_output`, `parse_wsl_list_verbose`, `parse_wsl_list_quiet`, `parse_wsl_probe_result`, `validate_distro_name`, `filter_wsl2_distros`, and `default_distro`.
   - `decode_wsl_output` handles UTF-16LE with BOM, BOM-less UTF-16LE (including CJK/Hangul code points with zero low bytes such as `U+AC00`), and UTF-8 with or without BOM; strips only trailing NUL padding, normalizes CRLF/CR to LF, and rejects odd- or even-offset interior NUL bytes, UTF-16BE, odd-length UTF-16LE, and unpaired surrogates fail-closed.
   - Verbose list parsing skips the `NAME STATE VERSION` header, handles the empty-distribution notice (including Windows 11 non-zero probe exits via `parse_wsl_probe_result`), supports space- and tab-delimited columns, identifies `*` default distros (rejecting duplicates), validates distro states (`Running`, `Stopped`, `Installing`, `Uninstalling`, `Converting`) and WSL versions (`1`/`2`), and rejects control characters or malformed/duplicate distro names.
   - Implemented strict bidirectional path translators (`windows_drive_to_wsl_path`, `wsl_mount_to_windows_path`, `windows_unc_to_wsl_path`, `wsl_path_to_windows_unc`, `normalize_windows_to_wsl`) supporting configurable mount roots (default `/mnt`, also `/` and nested roots) and both `\\wsl$\<distro>\...` and `\\wsl.localhost\<distro>\...` UNC forms.
   - Fail-closed path validation rejects NUL bytes, control characters, `..` traversal segments, drive-relative paths (`C:foo`), ADS colons (`:`), Win32 forbidden characters (`<`, `>`, `"`, `|`, `?`, `*`), backslash smuggling in POSIX paths, invalid distro names (`/`, `\`, `:`, leading `-`, whitespace), and non-WSL UNC/device paths (`\\server\share`, `\\?\...`, `\\.\...`).
   - Added Windows-only `probe_wsl_distros` resolving `System32\wsl.exe` via `GetSystemDirectoryW` (preventing PATH/CWD hijacking), suppressing console windows via `NoConsoleWindow::no_console_window()`, owning the full child tree via `ProcessTree::spawn` + `spawn_locked`, capping stdout at 256 KiB, clamping timeouts into `[1ms, 3s]`, and enforcing a bounded 250ms reap on timeout or overflow (`windows-visible-child: 0/0`, `unlocked-spawns-and-pipes: 0/0`).

2. **P1 — Deterministic Overload Host Thread Offload Planner (`crates/goat2-host-service/src/offload.rs`, `offload_tests.rs`; `de8fe0e36`, `41728da1f`)**
   - Wired into `crates/goat2-host-service/src/lib.rs` with a single `pub mod offload;`.
   - Reuses `goat2_contracts::HostPressureLevel` and `goat2_fleet::admission::DrainState` (with local `drain_state_serde` adapter so `crates/goat2-fleet/` stays untouched).
   - Implemented `plan_overload_offload(source, candidates, policy) -> OffloadDecision::{Offload(OffloadRecommendation), StayLocal(StayReason)}` with uniform camelCase JSON payload fields and machine-readable metrics + human-readable diagnostics for UI/MCP consumers.
   - Enforces fail-closed policy/source/candidate gates: disabled/non-finite policy, invalid/padded host IDs, self-host and duplicate-host exclusion, non-finite/negative telemetry (even when `min_free_gb == 0`), explicit host exclusions, `relay_protected` and optional `allow_relayed = false` checks, reachability, compatibility, `DrainState` (`Cordoned`/`Draining`/`Drained`), `Critical`/`Unknown` pressure, optional `allow_elevated_targets`, slot capacity (`max_slots == 0 || running >= max_slots`), and disk floor (`< min_free_gb`).
   - Computes deterministic composite health scores in integer basis points (`0..=10_000`) from pressure tier (`ok` > `elevated`), headroom ratio (`(max_slots - running) / max_slots`), `load_per_core`, `free_gb`, and direct-vs-relayed locality preference, evaluating the anti-ping-pong `min_health_margin` filter before ranking so a low-scoring `ok` peer below margin cannot mask a qualifying `elevated` peer. Breaks ties deterministically via total ordering (`f64::total_cmp` and ascending `host_id`).

## Review Gates

- **Phase A (independent Gemini Neon High, `thr_9950e0e7976ef2208c8dcb607507c5cd`):** `REVISE` — surfaced `DrainState` serde adapter, `HostPressureLevel` non-`Copy`/`Unknown` handling, UTF-16LE interstitial NUL smuggling & Hangul `U+XX00` handling, Windows `ProcessTree` + `GetSystemDirectoryW` + bounded reap + `windows-visible-child` direct call constraint, and offload `NaN`/underflow/margin-before-ranking/IEEE-754 drift hazards; all incorporated before Phase B.
- **Phase C Round 1 (independent Gemini Neon High, `thr_082ddd689cd13e3204fbab15957fa7cf`):** `REQUEST_CHANGES` on `de8fe0e36` — surfaced 2 P1s (odd-offset interior NULs in even-length UTF-8; Win32 forbidden characters `< > " | ? *` in path segments) and 3 P2s (tab-delimited verbose columns, non-zero exit with 0-distros notice in `probe_wsl_distros`, and camelCase JSON field casing on `StayReason`); all 5 fixed with regression tests in `41728da1f`.
- **Phase C Round 2 (same Gemini Neon High auditor via `continueFrom`):** `APPROVE` on `41728da1f922611624099b568f4a37df74349d2d` (0 P0/P1 findings).

## Local Verification

Observed on exact implementation head `41728da1f922611624099b568f4a37df74349d2d`:

- Fail-first red proof before implementation: `wsl::` 0/9 failed, `offload::` 0/7 failed.
- `cargo fmt --check` — exit 0.
- `cargo test --locked -p goat2-host-kit --lib wsl::` — 10/10 passed.
- `cargo test --locked -p goat2-host-service --lib offload::` — 7/7 passed.
- `cargo clippy --locked -p goat2-host-kit -p goat2-host-service --all-targets -- -D warnings` — exit 0.
- `pnpm check:ratchets` — exit 0 (0 regressions; `windows-visible-child: 0/0`, `unlocked-spawns-and-pipes: 0/0`, `crate-layer-violations: 0/0`; all touched Rust files `< 1000` lines: `wsl.rs` 901, `wsl_tests.rs` 404, `offload.rs` 659, `offload_tests.rs` 657; 0 production `.unwrap()`/`.expect()`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` — `discipline: 0 finding(s)`.
- `git diff --check origin/goat2..HEAD` — exit 0.

### NOT RUN

- Native `x86_64-pc-windows-msvc` compile and live Windows `probe_wsl_distros` execution — this host runs Linux without MSVC `cl.exe` or `wsl.exe`; pure parsing, timeout clamping, `System32\wsl.exe` resolution, and non-zero probe status mapping were unit-tested on Linux, and `#[cfg(windows)]` spawn/job/pipe code passed static `windows-visible-child` and `unlocked-spawns-and-pipes` ratchets (`0/0`) plus manual audit.
- Full-workspace test sweeps — deferred to remote PR CI per focused-local-tests directive.
