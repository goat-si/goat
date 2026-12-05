# Lane goat2_spawn_cloexec

Rows: docs/backlog/P1.md:70-75 ("macOS: new pipes and socketpairs can leak into children spawned meanwhile").
Class C4 (process/sandbox): full review. Rules: AGENTS.md, docs/lanes/PART1.md, PART_HOT_W2.md.

## Design
One process-wide mutex in `goat2_engine_api::spawn_guard`. Every child spawn runs inside
`spawn_locked(|| cmd.spawn())`; every pipe or socketpair is made inside `create_locked(|| ...)` (or
`unix_stream_pair()`) until close-on-exec is set on every end. Only the spawn goes inside the lock: wait,
`output()`, `status()` and `.await` stay outside it. A nested call on one thread panics (it would deadlock
or spawn while its own descriptor is open); never call it from a `pre_exec` hook.

- Spawns take the lock exclusively (the backlog proposed shared): std makes a child's `Stdio::piped()`
  pipes inside `spawn()` without atomic close-on-exec on macOS, so two spawns at once leak into each other.
  The stress test caught such a spawn-to-spawn leak without the lock.
- The lock is taken on every system (Linux does not need it): one code path, and the proof checks under
  the lock on Linux too. On Linux that proves the locking, not the macOS race.
- It protects only sites that use it. Until every crate's sites go through it, an unguarded spawn can
  still inherit a guarded descriptor and a guarded spawn can still inherit an unguarded one.

Ratchet `unlocked-spawns-and-pipes` (`scripts/lib/ratchet-source.ts`): production Rust `.spawn()`,
`Command::spawn`, `.output()`, Command `.status()` (statement builds a Command or receiver named
cmd/command), `UnixStream|UnixDatagram|Socket::pair`, `io|libc|unistd::pipe`, `pipe(`, `socketpair`,
`posix_spawn(p)`, as calls or as function references. A call counts as guarded only directly inside one
`spawn_locked(`/`create_locked(` closure (no async, .await, second closure head or `fn` item before it); a
function path only as the whole argument (`create_locked(UnixStream::pair)`); `.output()`/`.status()`
always count. Per-file caps in `scripts/lib/spawn-guard-allowlist.ts` (106 sites in 68 files when slice 1 landed; 86 in 56 after slice 11);
any other file has cap 0. Caps only go down. Not caught lexically: macros, renamed imports
(`use Command as C`), a Command `.status()` under another receiver name, a raw site swapped for another
in the same file.

## Proof (slice 1)
`crates/goat2-engine-api/tests/spawn_guard_stress.rs` (own test binary, every spawn and descriptor in it
locked). A far end is checked from the near end after its owner closed it: EOF = closed, EAGAIN = some
process holds it. macOS can close a child's copies a few ms after `posix_spawn`/`waitpid` returns (seen
up to 100 ms under load, also with the lock), so an end closed within 1 s counts as "late" and only one
held longer counts as inherited; every child that can inherit stays alive until all checks are done.
- `a_spawn_waits_while_a_descriptor_is_not_yet_close_on_exec`: a raw socketpair without close-on-exec is
  held open inside `create_locked`; a spawn asked for meanwhile must not finish within 2 s, must finish
  after, and its child must not hold the far end.
- `guarded_descriptors_never_reach_a_child_spawned_meanwhile`: socketpairs and pipes against 400 `sleep`
  holders and shells with piped stdout that close it and say so on stderr (spawn against spawn); signal
  reads are bounded (10 s, missing = inconclusive).
macOS (juniui-Macmini, load 5-11 on 10 cores), lock replaced by a passthrough: both tests fail in every
run (forced window: spawn ran inside it; stress: 2-6 inherited ends and 220-340 late closes per run;
an earlier version also caught a spawn-to-spawn stdout pipe). With the lock: both pass, 0 inherited,
0-1 late closes.
`goat2-host-cua` `overlay_channel_pair_waits_for_the_descriptor_lock`: red with the raw
`UnixStream::pair`, green through `unix_stream_pair()`.

## Residuals
socket()/accept() for TCP and Unix listeners are also non-atomic on macOS (std/mio) and not counted. The CUA
embedded daemon's client socket (`cua/driver.rs` `daemon_exchange_raw_with_phase`) is made under `create_locked`
since slice 12; other `connect`/`bind`/`accept` sites are not.
tokio's SIGCHLD and signal pipes, and third-party crates that spawn or make pipes inside, are outside it.
A child shares every O_CLOEXEC descriptor from fork until exec, flock locks included (they belong to the open file):
in production a worktree lease (lease_registry.rs) can look alive while a sibling child holds a copy between fork and
exec (however long that takes: scheduling and pre-exec work stretch it, a stalled exec or a fork without exec longer still), the safe direction (a
claim refuses, it never double-claims); the tests wait, bounded, for the lock to read free (s30).
A spawn() that itself hangs (stuck exec) holds the lock for every guarded spawn; the shell-environment probe, whose
worker is abandoned at a deadline, therefore stays outside it (s23 review P1).

## Slices
| # | Scope | Landed (goat2) |
|---|---|---|
| 1 | goat2-engine-api spawn_guard (lock, unix_stream_pair) + stress/forced-window tests; ratchet `unlocked-spawns-and-pipes` + per-file allowlist (106 sites / 68 files baseline); goat2-host-cua cua/driver.rs overlay socketpair and its 3 spawns | `dfd21b3f095` (train B2) |
| 2 | goat2-host-memory: the 5 OS metered-network probes (`run_metered_probe`) | `ed7463f7db5` (B8, carried by s9) |
| 3 | goat2-host-diagnostics: stray-scan `ps` | `e468f32781f` (B6) |
| 4 | goat2-host-terminal: `hc server start` | `f634ad1ed7b` (B6) |
| 5 | goat2-host-secrets: 1Password CLI | `0b6e7b45778` (B6) |
| 6 | goat2-host-device: 7 sites + spawn_guard `tokio_output` / `tokio_status` | `a6090d9e59f` (B8) |
| 7 | goat2-host-mesh: vcs_refs git | `65fe5856dff` (B6) |
| 8 | tests: spawn_guard tokio helpers against tokio (slice 6 review P2) | `cf10d6c023f` (B8) |
| 9 | tests: metered probe timeout + kill, probe split into spawn/finish (slice 2 review P2) | `ed7463f7db5` (B8) |
| 10 | goat2-host-kit: staging `chmod -N` / `icacls`, keep-awake inhibitor | `9bc2ea422a1` (B6) |
| 11 | goat2-fleet: label probe; goat2-fleet -> goat2-engine-api edge and docs/structure/40_deps.md rows (coordinator-approved, owner-delegated) | `f626f3ad3b9` (B6) |
| 12 | goat2-host-cua: the embedded daemon's client socket under `create_locked` (red-first `daemon_connect_waits_for_the_descriptor_lock`); the crate's test binary makes every spawn and socket under the lock, so `concurrent_unrelated_spawns_never_inherit_overlay_socket_or_pipes` stops catching other tests' sockets on macOS | branch `goat2_cua_macos_spawn_flakes` |

Every slice: red-first (the file's allowlist entry removed first: `check:ratchets` FAIL, then PASS), gpt-6.1-terra
xhigh review (APPROVE, no P0/P1; light checks for the test-only slices), clippy -D warnings, the crate's tests with
RUST_TEST_THREADS=4, ratchets. Slice 1 also: 50x under load on macOS (stress 50/50 held 0) and Linux cc-07 (50/50;
lidge was unreachable). Fake-child tests (s8, s9): ready-first bounded waits, mutations caught, 50x under load.

Left under caps on goat2 `cf10d6c023f`: 86 sites in 56 files (scripts/lib/spawn-guard-allowlist.ts), by crate:
goat2-host-service 7 files, goat2-parity 6, goat2-host-core 5, goat2-host-worktree 4, goat2-host-cua 4 (rest of the
crate beyond driver.rs), goat2-engine-acp 4, goat2-host-screen 3, goat2-host-assets 3, goat2-host 3,
goat2-engine-claude 3, goat2-host-projects 2, goat2-host-forge 2, goat2-host-cli 2, goat2-engine-sdk 2, goat2-mesh 1,
goat2-host-engines 1, goat2-host-checkpoint 1, goat2-engine-codex 1, and goat2-host-device test_exec.rs (test-only:
`#[cfg(test)] mod test_exec`, which the per-file ratchet cannot see). Each crate gets its own slice after its active
lanes land; until then an unguarded spawn there can still inherit a guarded descriptor and the other way round.

Merging goat2 into a waiting slice: resolve a conflict in spawn-guard-allowlist.ts by taking goat2's file and
removing only the slice's own entries (never the slice's whole file: it would bring back entries other slices
already removed). Slices that remove adjacent allowlist lines go in different trains.

## Verdicts
| Row | Verdict |
|---|---|
| P1.md:70 defect (CUA overlay socket first, then every spawn/pipe) | partly fixed: the CUA overlay socket (cua/driver.rs) and 8 crates (memory, diagnostics, terminal, secrets, device, host-mesh, host-kit, fleet) spawn under the lock; 86 sites in 56 files remain under caps, one slice per crate as its lanes land |
| P1.md:72 fix 1 (lock + ratchet) | taken and landed (`dfd21b3f095`): exclusive spawns (std makes a child's piped stdio inside spawn()), lock on every system, per-file caps that only go down |
| P1.md:73 fix 2 (spawn broker) | not taken |
| P1.md:75 interim mitigations | unchanged (sandbox shm policy, fail-closed status pipe) |
