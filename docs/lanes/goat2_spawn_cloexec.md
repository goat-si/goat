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
always count. Per-file caps in `scripts/lib/spawn-guard-allowlist.ts` (106 sites in 68 files at slice 1);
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
socket()/accept() for TCP and Unix listeners are also non-atomic on macOS (std/mio) and not counted.
tokio's SIGCHLD and signal pipes, and third-party crates that spawn or make pipes inside, are outside it.

## Slices
| # | Scope | State |
|---|---|---|
| 1 | engine-api spawn_guard + tests, ratchet + allowlist, goat2-host-cua cua/driver.rs overlay socket and its 3 spawns | in review |
| 2 | goat2-host-memory: the 5 OS metered-network probes spawn under the lock (`run_metered_probe`); allowlist entry removed | in review |
| 3+ | one crate per slice after its active lane lands (agent stdio first: engine-acp, -claude, -codex, -sdk, host-engines) | planned |

## Verdicts
| Row | Verdict |
|---|---|
| P1.md:70 defect (CUA overlay socket first, then every spawn/pipe) | open: CUA overlay socket guarded in slice 1; 104 sites in 66 files remain under caps |
| P1.md:72 fix 1 (lock + ratchet) | taken, with exclusive spawns and the lock on every system |
| P1.md:73 fix 2 (spawn broker) | not taken |
| P1.md:75 interim mitigations | unchanged |
