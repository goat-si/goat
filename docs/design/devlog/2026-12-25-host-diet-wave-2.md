# 2026-12-25 Host diet, wave 2: blocking work off async workers, smaller Rust files, fewer panic sites

Lane ROADMAP-7116-HOST-DIET (Refs #7116 goal 3), class C3. Planned, audited and reviewed on `039284051d7`, then rebased
without a conflict on `14b6531ca4` before anything was pushed. It continues
[2026-12-24-ratchet-headroom.md](./2026-12-24-ratchet-headroom.md).

## Goal

1. No recursive walk, bulk copy, bulk delete or per-file loop of the audited host paths runs on a Tokio worker thread.
2. `rust-file-lines-over-1000` at most 88 and `rust-production-unwrap-expect` at most 1290, with `scripts/ratchets.json`
   unchanged and `host-core-src-lines` not higher than before.

## Baseline (observed on `039284051d7`, `pnpm check:ratchets` exit 0)

| Ratchet | Count | Limit |
|---|---|---|
| `rust-file-lines-over-1000` | 104 | 118 |
| `rust-production-unwrap-expect` | 1442 | 1610 |
| `host-core-src-lines` | 87292 | 88000 |

## How files were chosen

Left out: the crates the lane brief excludes, every file an open pull request changes, and every file a remote branch with
a commit in the last three days changes and that still differs from `goat2`.

## Audit of blocking work in async functions

A script listed every direct `std::fs`, `std::process::Command`, path probe and `serde_json` call in an `async fn` or async
block of the `goat2-host-*` crates, outside `spawn_blocking` (867 hits). Reading the hits in the crates of this lane:

| # | Path | What runs on the worker | Size |
|---|---|---|---|
| B1 | `goat2-host-worktree/src/worktree/cow_seed.rs` `seed_pure_clean`, `seed_tracked_only`, `purge_worktree_except_git` | a clone of every tracked file of a new worktree, and the purge before a fallback checkout | the whole repository |
| B2 | `goat2-host-worktree/src/worktree/snapshot.rs` `capture` | one `lstat` for each changed or untracked file and for each file hidden from git status (every file outside a sparse checkout), and two copies of the Git index | changed files, index of tens of MB |
| B3 | `goat2-host-worktree/src/worktree/restore_core/apply.rs` `apply_snapshot_to_worktree` | deletes each file the snapshot deleted, `remove_dir_all` included, and checks every folder of every changed path | deleted and changed files |
| B4 | `goat2-host-worktree-runtime/src/worktree/wiring_cleanup.rs` and `wiring_scan.rs` | lists the expired forks, reads and parses every saved launch once for each of them and once for each old snapshot ref (there with the command lock held), and lists all cards | orphans x launches |
| B5 | `goat2-host-assets/src/html_render/browser_install.rs` `remove_stale_dirs` and `PoolProfile::drop` | `remove_dir_all` of old browser folders and of the profile of each closed browser, under the `ACTIVE_PROFILES` lock | a browser install or profile |
| B6 | `goat2-host-worktree/src/worktree/include.rs` (found by the plan audit) | copies the files `.worktreeinclude` lists into a new worktree | up to 100 MB |
| B7 | `goat2-host-worktree/src/worktree/carry/pack_handoff.rs` and `pack_handoff/{rpc,restore}.rs` (plan audit) | hashes a handoff pack twice on each side, reads its chunks, and removes expired transfers before each chunk | up to 32 MB |
| B8 | `goat2-host-worktree/src/worktree/carry/materialize.rs` `verify` (plan audit) | one `lstat` for each carried file | changed files |

Not changed, with the reason:

- Single `exists`, `metadata`, `canonicalize`, `rename` and small reads (`restore_core/{trash,verify,marker}.rs`, `removal.rs`,
  `managed_repo.rs`): a few calls for each command, or for each worktree of the repository or entry of the trash folder. Paths that may hang already go through `fs_gate::probe`.
- `goat2-host-store`: its slow calls are already documented and called from `spawn_blocking`, and its appends are short by design.
- `serde_json` of single frames and request bodies: bounded by the frame and body limits.
- `memory/dream/recovery.rs`: runs once at start over a few small run folders.
- `goat2-host-assets/src/assets/uploads/send.rs` `link_blob`: a hard link inside the data folder. It copies or hashes (up to 50 MB) only on a file
  system without hard links or after a crash in the middle of a send, inside a synchronous step that owns the message.
- `goat2-host-mcp-dispatch/src/mcp/offload.rs` reads and hashes a saved pack (up to 32 MB) when a handoff is sent again: the crate is outside this lane.
- Deleting a bot (`goat2-host-core/src/bot/{commands,registry}.rs`): one small folder each time a person deletes a bot, and an open pull
  request changes `commands.rs`.
- Hits in crates of other lanes (forge, mcp, channels, terminal, connectors): listed here only.

## Design of the async fix

- New `goat2-host-worktree/src/worktree/blocking.rs`: `bulk(step)` waits for one of 2 to 8 places (by CPU count), then runs the step with
  `tokio::task::spawn_blocking`. The place goes with the step, so the limit also holds for steps whose caller is gone. A panic goes on in the
  caller, and a step cancelled by the runtime's shutdown is an ordinary error.
- A dropped caller cannot stop a blocking step, which the old inline loops never had to handle. So the step gets a `Stop` flag that is set when
  the caller's future is dropped. Every per-file loop checks it before each entry, the recursive clone of a folder included
  (`CowCloner::clone_dir_entry` takes the flag). What has begun is finished: one file, one subtree clone on macOS, or one `remove_dir_all`.
- A step that writes also takes what keeps others out of the folder, so the lock is released only when the step has ended: the template lock
  (`Arc<TemplateLockGuard>`), the creation lock of the new worktree (`LockGuard` is shared, and unlocks when its last holder is gone) and the
  exclusive lease of a restore (`WorkspaceLease::hold`).
- B1: `execute_cow_seed_or_fallback` takes `Arc<C>` in place of `&C`. Its only callers are `create.rs` and the tests.
- B2: the step keeps the temporary folder, so a late copy cannot leave it behind. The hidden files are looked at in one step first and then judged in
  their old order.
- B4 and B7 do not wait for a place (`blocking::off_worker`): the cleanup can hold the command lock or a claim, and a handoff step must answer
  another machine in time, so neither may wait for the clone of a repository. The locks, the claim and the order of the checks stay as they are.
- B5: the lock covers only the check whether a profile is in use. A profile gets a new random name, so an unused folder never comes into use later.
  A closed browser's profile is deleted on the blocking pool and stays registered as in use until it is gone.
- Errors keep their type and text.

Tests, all on a current-thread runtime so that a blocked worker blocks everything:

- B1: a cloner waits inside `clone_file` until another task of the same runtime signals it (10 s limit). Inline work can never get the
  signal. A second test drops the caller in the middle of a clone and expects one cloned file, and that the template lock and the creation lock are held
  until that file is done.
- B2 to B8: a test-only probe records the thread of each step, and the test expects that none is the runtime's thread.
- `blocking::bulk`: other tasks run meanwhile, a panic reaches the caller, a dropped caller sets `Stop`, and never more steps run than places (with a
  semaphore of its own).
- The tests use new signatures and probes, so they cannot be built against the old code. Instead, `bulk`, the read helper of B4 and the deletes of B5 are
  changed for one run to call the step inline. Every regression test of B1 to B8 and the first and third test of `bulk` must fail then (a panic reaches the caller
  either way).

## Files over 1,000 lines (19 files, 104 -> 85)

Test modules move to `<module>/tests.rs`, or to a file with the module's own name.

| File | Lines | Also moves (production) |
|---|---|---|
| `goat2-host-cua/src/cua/desktop/launch.rs` | 1078 | - (three test modules) |
| `goat2-engine-api/src/fs_gate.rs` | 1130 | - |
| `goat2-engine-codex/src/transport.rs` | 1136 | - |
| `goat2-engine-acp/src/agents/antigravity_sign_in.rs` | 1169 | - |
| `goat2-engine-acp/src/usage_antigravity.rs` | 1315 | - |
| `goat2-engine-acp/src/agents/grok.rs` | 1324 | - |
| `goat2-engine-acp/src/mcp_tool.rs` | 1397 | - |
| `goat2-engine-acp/src/approval_identity.rs` | 1578 | - |
| `goat2-host-core/src/bot/registry.rs` | 1540 | - |
| `goat2-engine-acp/src/registry/contracts.rs` | 1412 | `contracts/sessions.rs`: the session types (list, import, delete) |
| `goat2-engine-acp/src/agents/grok_tools.rs` | 1520 | `grok_tools/notices.rs`: background and subagent notices |
| `goat2-engine-acp/src/probe_antigravity.rs` | 1591 | `probe_antigravity/runtime.rs`: finding the managed or custom runtime |
| `goat2-engine-acp/src/agents/antigravity_auth.rs` | 1767 | `antigravity_auth/login_files.rs`: private sign-in files and their sync |
| `goat2-host-device/src/device/operations.rs` | 1469 | `operations/ids.rs`: device id checks, PNG reading and error heads |
| `goat2-host-kit/src/http_guard.rs` | 2501 | `http_guard/challenge.rs`: the MCP runtime challenge |
| `goat2-memory/src/external.rs` | 1557 | `external/roots.rs` (registry and root policy), `external/walk.rs` |
| `goat2-host-bot/src/bot/pool_sync.rs` | 1076 | `pool_sync/publish.rs` |
| `goat2-host-screen/src/chrome_bridge/broker.rs` | 1109 | `broker/types.rs`: profile, error, event and heartbeat types |
| `goat2-host-screen/src/chrome_bridge/installer.rs` | 1169 | `installer/cli.rs`: the command line of the installer |

Rules: every public name is re-exported by name from its old path with its old visibility. A moved private item that the parent
or its tests use becomes `pub(super)`. Files loaded through `#[path]` (`probe_antigravity.rs`) name their children through `#[path]` too.
`goat2-engine-codex/src/engine/actor_internal.rs` (1011) stays: it is one function of 980 lines. The `xcrun` calls stay in `operations.rs` and the
measured query in `external.rs`, because allowlists name those files.

## Panic sites (274 calls behind 6 accessors, 1174 left)

Only repeated locks and one repeated invariant change. Each accessor is `#[track_caller]` and holds the one `expect` or `unwrap`, so a
poisoned lock still panics with the same message at the calling line (for a chain over several lines, at the line of the accessor call).

| Where | Accessor | Calls |
|---|---|---|
| `goat2-engine-acp/src/engine/*.rs` | `Shared::state()` in `engine.rs` for `state.lock().expect("state")` | 80 |
| `goat2-engine-acp/src/engine/shared_settle.rs` | `State::active_turn()` and `active_turn_mut()` in `turn.rs` | 15 |
| `goat2-host-device/src/physical_ios/mod.rs` | `Locked::locked()` in the new `goat2-host-kit/src/locked.rs` | 49 |
| `goat2-host-screen/src/screen/{child,supervisor,app_port,journal}` | the same | 106 |
| `goat2-host-core/src/bot/registry.rs`, `core/host_publish.rs` | `bot_writes()`, `Host::live_threads()` | 24 |

No call becomes a default value, a poison-ignoring lock or a swallowed error. In `shared_settle.rs` the accessors borrow the whole
`State`, so the five sites that also borrow another field of `State` at the same time keep their own `expect`.

## Verification

1. A moved-text check: each moved block of the base commit and its new file, formatted by the same rustfmt, must have the same
   tokens, comments and literals, apart from the listed visibility words.
2. `cargo test -- --list` names before and after for the crates whose tests move.
3. `cargo test -j 1` and `cargo clippy -j 1 --all-targets --locked -- -D warnings` for every touched crate, `cargo fmt --all -- --check`, and
   `cargo check --workspace --all-targets` for users of the re-exported names.
4. `pnpm check:ratchets`, `pnpm check:parity`, `python3 scripts/check-layers.py --manifests`,
   `node scripts/check-discipline.ts origin/goat2 HEAD`.
5. Independent Opus 5.6 high plan audit and code review.

## Plan audit (2026-12-25, independent Opus 5.6 high)

Round 1: FAIL, no P0, three P1. The include copies were missed (now B6), B4 missed the read under the command lock and could have waited there for a clone
(now separate), and B5 left the profile delete of a closed browser on a worker (now included). Of the seven P2, the stop flag inside folders, the locks held
by a step, shutdown errors, the other per-file loops, the pack hashes and the accessor locations are in the plan above. Attachment links and bot deletion
stay, with the reasons in the audit section.

Round 2: PASS, no P0 or P1, one P2, four P3. The sending side of a handoff pack and the sweep before each chunk moved too, except for the read in
`offload.rs`. The carried files keep the system's error text, the places test now needs two steps at once, and the wording above is corrected.

## Code review (2026-12-25, independent Opus 5.6 high)

Round 1: FAIL, no P0, two P1, one P2, two P3. Both P1 were Windows build errors that a Linux build cannot show: a moved value in the non-Unix loop of
`include.rs`, and a test-only re-export in `external.rs` that Windows does not use. The P2 (handoff steps waited for places behind clones) is fixed with
`off_worker`.

Round 2: the three fixes are right, and one new P1: the fork cleanup called the helper through a private module path. The path is fixed, and the Linux build and
tests of `goat2-host-worktree-runtime`, which the reviewer named as enough proof, pass. No P0 or P1 is open.

Accepted P3: a browser that is dropped while the runtime shuts down can leave its profile folder. The next cleanup removes it after 15 minutes, once the
process is gone.

## Results (observed 2026-12-25)

| Ratchet | Limit | `039284051d7` before | after | `14b6531ca4` before | after |
|---|---|---|---|---|---|
| `rust-file-lines-over-1000` | 118 | 104 | 85 | 104 | 85 |
| `rust-production-unwrap-expect` | 1610 | 1442 | 1174 | 1442 | 1174 |
| `host-core-src-lines` | 88000 | 87292 | 87291 | 87294 | 87293 |

The counts "before" on `14b6531ca4` come from the measuring functions of `scripts/lib`, the others from `pnpm check:ratchets` (exit 0).
`scripts/ratchets.json` is unchanged.

On the code rebased on `14b6531ca4` (Linux, 4 cores, `-j 1`):

- `cargo clippy --all-targets --locked -- -D warnings` for the 13 touched crates: exit 0.
- `cargo test` for the 13 touched crates: 7840 passed, 1 failed, 24 ignored. The failure is `auto_hub_idle_passes_send_no_heartbeats`
  (`goat2-host-bot`). It compares heartbeats with elapsed time and is a flake of the base: under CPU load it fails 10 of 100 runs on the unchanged
  `14b6531ca4` and 3 of 40 on this branch. It is not changed here.
- `goat2-host` integration tests for worktrees, forks, restores and handoffs (9 files): 112 passed.
- `cargo check --workspace --all-targets`: exit 0.
- `cargo fmt --all -- --check`, `pnpm check:parity`, `check-layers.py --manifests`, `check-discipline.ts`, `check-secret-access.ts`: exit 0.

On `039284051d7` with the same change:

- `cargo test` for the 13 crates: no test failed.
- Unit test names: none of the 6902 before is missing, 12 are new.
- With the steps called inline, 12 tests fail: all regression tests of B1 to B8 and three of the four tests of `bulk`.
- The new tests: 50 of 50 rounds pass with four busy loops on four cores.
- Moved text: every token of the 19 base files, comments and literals included, is in exactly one new file. Only module declarations, re-exports,
  `pub(super)`, `super::` paths and the accessor calls differ.

NOT RUN: macOS and Windows builds. The code for them was read in the review only, so the Windows and macOS CI lanes are still needed.
NOT RUN: the other `goat2-host` integration tests.
NOT RUN: a measurement of stall times on a live host. The tests prove on which thread the work runs.

## Open gaps

- `goat2-host-mcp-dispatch/src/mcp/offload.rs` still reads and hashes a saved pack on a worker, and attachments are still copied there on file systems without
  hard links.
- The audit script also lists hits in the forge, mcp, channels, terminal, connectors and cua crates that nobody has judged yet.
- `auto_hub_idle_passes_send_no_heartbeats` needs a bound that does not depend on elapsed whole seconds.
