# Host Performance P0 & P1 Regressions (CPU, Syscalls, Event-Loop Stalls)

## Goal

Eliminate five measured host CPU, syscall, page-fault, and Tokio event-loop stall regressions
observed on live macOS hosts (`goat2-v0.1.2-nightly.20261229.1`, `1ae79a83d9e`) without weakening
any `#7727` external-volume TCC security invariant, remote audit durability/tamper invariant,
`cards.sqlite` crash/power-loss recovery invariant, Raft authorization fail-closed invariant, or
keep-awake process-group reaping guarantee, while keeping `crates/goat2-host-core/src` at `+0L`.

## Baseline & Audit Evidence

- **Baseline commit:** `52ab93e2ca1a681db721e3935e989062940937d4` (`origin/goat2`, 2026-12-29).
- **Reported live measurements (2026-12-29):**
  1. **P0-1 (`crates/goat2-engine-api/src/external_volume.rs:44-162`, `fs_gate.rs:268,730`, regression from `#7727` / `f0da9d0c2ff`):** Uncached `getfsstat()` + ~120 KB `std::mem::zeroed()` allocation (`memset`/`madvise`) + per-segment `readlink()` on every `fs_gate` probe (~3.7% host CPU, 4,400–4,900 page faults/sec).
  2. **P0-2 (`crates/goat2-host-kit/src/remote_audit.rs:316-356`, `ws/peer/rpc.rs:18`, `peer_entry.rs:707`):** Synchronous `fcntl(F_FULLFSYNC)` on Tokio async workers for every `/mesh/rpc` call (~100/min, 88% read-only UI polls), causing 5 event-loop stalls (108–186 ms) and 1–2% CPU.
  3. **P1-2 (`crates/goat2-thread-store/src/store/write.rs:146` -> `index.rs:355-391`):** `Index::mark()` toggled `PRAGMA synchronous=FULL` while holding `self.shared` mutex on hot appends (54–69 SQLite `fcntl` + 47–64 mutexwait + 50–51 `madvise` samples, ~3–5% CPU).
  4. **P1-3 (`crates/goat2-host-mesh/src/control_plane/transport.rs:507,773`):** Unauthorized Raft peers re-evaluated policy and logged `note_refused` every ~2.2 s (1,790 calls in 65 min).
  5. **P1-4 (`crates/goat2-host-kit/src/keep_awake.rs:137-166`):** `exited()` polled `waitid(P_PID, WEXITED|WNOHANG|WNOWAIT)` every 100 ms (10 Hz wakeups, 13 active samples).

## Decisions

1. **P0-1 (`external_volume.rs`, `fs_gate.rs`):**
   - Cached OS mount snapshots for 5 s (`MOUNTS_CACHE_TTL`) in `MountCache` using a reusable `Vec<MaybeUninit<libc::statfs>>` (zero per-call zeroing/`memset`/`madvise`), clamping `filled`, parsing `f_mntonname` with `CStr::from_bytes_until_nul`, and returning `Option<Vec<Volume>>` so transient `getfsstat` errors retain prior entries fail-closed.
   - Added a generation-gated, 5 s bounded `PathCache` (`paths` max 512, `non_symlinks` max 2048) caching only confirmed `EINVAL` startup-disk paths/prefixes and external-volume hits (missing `ENOENT`/unreadable paths are never cached as non-symlinks, so newly created symlinks into external mounts are detected immediately and never probed below the mount point).
   - Short-circuited `fs_gate::is_not_responding()` to check tracked folders and whether any external volume has stuck probes before calling `volume_of()`.
2. **P0-2 (`remote_audit.rs`, `goat2-host-peer/src/audit.rs`, `remote_settings.rs`, `peer_entry.rs`, `remote_vault/peer.rs`):**
   - Offloaded `record_remote_audit_best_effort*` off Tokio workers onto a dedicated background thread (`goat2-remote-audit`) with bounded channel (4096), batching (up to 128), FIFO ordering, symlink/reparse-point fail-closed checks, `0o600` permissions, and atomic `4 MiB x 5` rotation (always syncing the outgoing active file before rotating).
   - Replaced negated mutating checks with explicit fail-closed read-only allowlists in `is_read_only_peer_rpc` (and added `SecretProvidersRequest::Set`/`Remove` to `is_mutating_settings_frame`): read-only `Ok` polls batch and sync every 5 s; mutating, security-sensitive, and non-`Ok` records sync immediately in the background batch; vault transfers await `record_remote_audit_durable_async` (with `spawn_blocking` fallback if the writer channel closes).
3. **P1-2 (`goat2-thread-store/src/index.rs`, `store.rs`, `lifecycle.rs`, `write.rs`, `create.rs`, `gate_delete.rs`, `connector_purge.rs`, `DESIGN.md`):**
   - Kept `Index::mark_durable()` (`PRAGMA synchronous=FULL`) for rare structural mutations (`create_thread`, `delete_thread`, `purge_connector_data`).
   - Kept hot `append()` (`write.rs:146`) on WAL `PRAGMA synchronous=NORMAL` on macOS/Linux (falling back to `mark_durable()` on platforms without an OS boot ID).
   - Added durable `meta.unclean_boot_id` tracking (`KERN_BOOTTIME` on macOS, `/proc/sys/kernel/random/boot_id` on Linux): recorded durably once on `Store::open` and cleared durably after WAL checkpoint on clean `close()` / `Drop`. Same-boot process crashes reuse the intact WAL; OS power loss/reboot mismatches the stored boot ID and automatically rebuilds `cards.sqlite` from canonical `threads/*/goat.jsonl`.
4. **P1-3 (`goat2-host-mesh/src/control_plane/transport.rs`, `handle.rs`):**
   - Snapshotted `RouteWatch` (`routes`, `bindings`, `policy_watch`) **before** invoking `policy(machine)` in `route_watch_for_call` (adopting newly installed `policy_watch` without `borrow_and_update()` when previously absent), eliminating lost-wakeup races.
   - Parked `PermissionDenied` peers in `ClusterTransport::denied` with exponential capped backoff (30 s–300 s), stopping 2.2 s policy re-evaluations and `note_refused` log spam while waking immediately on any policy/binding/route watch change.
5. **P1-4 (`crates/goat2-host-kit/src/keep_awake.rs`):**
   - Replaced the 100 ms `tokio::time::sleep` loop in `exited()` with event-driven `tokio::signal::unix::signal(SignalKind::child())` subscribed before `waitid(P_PID, pid, WEXITED | WNOHANG | WNOWAIT)` (with `EINTR` retry), preserving PID reservation until `killpg(pid, SIGKILL)` + reap with 0 Hz polling while alive.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/686e02fb` | Host Perf P0/P1 C3 lane | P0-1, P0-2, P1-2, P1-3, P1-4 + C-Gate R1/R2 fixes | `4ab8423726` (code tip; devlog commit follows, 2026-12-29) |

## Verification Proofs

All checks run fresh on Linux x86_64 against code tip `4ab84237267a70fe85581eada94b5dac0316dbd9` (and re-checked on final devlog commit):

- `cargo test --locked -p goat2-engine-api --lib external_volume` -> **12 passed, 0 failed** (observed).
- `cargo test --locked -p goat2-engine-api --lib fs_gate` -> **12 passed, 0 failed** (observed).
- `cargo test --locked -p goat2-thread-store --lib index` -> **15 passed, 0 failed, 1 ignored (manual timing bench)** (observed).
- `cargo test --locked -p goat2-thread-store --test index --test restart` -> **14 passed + 12 passed, 0 failed** (observed, including `power_loss_boot_id_mismatch_rebuilds_and_settles_active_run_even_if_wal_dirty_mark_rolled_back`).
- `cargo test --locked -p goat2-host-kit --lib remote_audit` -> **6 passed, 0 failed** (observed).
- `cargo test --locked -p goat2-host-kit --lib keep_awake` -> **11 passed, 0 failed** (observed, including `exited_does_not_poll_on_timer_while_child_is_alive` and `exited_wakes_on_sigchld_and_reaps_child_and_process_group`).
- `cargo test --locked -p goat2-host-peer --lib audit` -> **2 passed, 0 failed** (observed).
- `cargo test --locked -p goat2-host-mesh --lib control_plane::transport_tests` -> **8 passed, 0 failed** (observed, including `permission_denied_parks_policy_checks_and_wakes_immediately_on_policy_watch` and `policy_grant_racing_with_denial_is_not_swallowed_by_park`).
- `cargo test --locked -p goat2-host-mesh --lib control_plane::tests::policy` -> **1 passed, 0 failed** (observed).
- `cargo clippy --locked -p goat2-engine-api -p goat2-thread-store -p goat2-host-kit -p goat2-host-peer -p goat2-host-mesh -p goat2-host-mcp-dispatch -p goat2-host-ws --all-targets -- -D warnings` -> **exit 0, 0 warnings** (observed).
- `cargo fmt --all --check` -> **exit 0** (observed).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> **`discipline: 0 finding(s)`** (observed).
- `pnpm check:parity` -> **surface parity 0 findings, client parity 0 findings** (observed).
- `git diff origin/goat2..HEAD -- crates/goat2-host-core/src` -> **0 lines (`+0L`)** (observed).
- Independent Code C-Gate review:
  - R1 on `a786c89b71`: FAIL (0 P0, 3 P1) — all 3 P1s and P2/P3 observations fixed in `4ab8423726`.
  - R2 on `4ab8423726`: **PASS (0 P0, 0 P1)**.

`NOT RUN:` macOS-specific live `getfsstat` / `KERN_BOOTTIME` runtime tests (`#[cfg(target_os = "macos")]` branches were compile-checked by inspection and covered via cross-platform cache/boot-ID logic on Linux; full macOS compilation/test runs in CI or on a macOS host).

## Open Gaps

- **P3 (optional follow-up):** On macOS, `read_os_boot_id()` uses `KERN_BOOTTIME`, which can shift slightly on NTP wall-clock steps (failing safely to a rebuild after a same-boot crash + NTP step). Switching macOS to `sysctlbyname("kern.bootsessionuuid")` would avoid even that rare spurious rebuild.
- **P3 (optional follow-up):** Wiring `goat2_host_kit::remote_audit::flush_remote_audit()` into the host graceful-shutdown path would flush the last <=5 s of buffered read-only audit polls on clean exit.
