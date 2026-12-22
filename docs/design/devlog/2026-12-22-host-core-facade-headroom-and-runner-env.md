# Host-core and facade headroom, Android reflection at zero, CI runner concurrency (P1-12 parts B and C)

- **Date:** 2026-12-22
- **Base:** `origin/goat2` `4875288b9fdc3105bd3100295a6a36ada1ffa3d6`
- **Branch:** `refactor/host-core-facade-headroom-and-runner-env`
- **Class:** C3. Part A (Kani and TLA+ kernel crate) is a separate lane.

## Result

| Ratchet | Before (value / ceiling) | After (value / ceiling) |
|---|---|---|
| `host-core-src-lines` | 91,488 / 91,495 | 86,976 / 88,000 |
| `goat2-host-src-lines` | 14,325 / 14,339 | 7,464 / 8,000 |
| `host-core-internal-deps` | 34 / 34 | 34 / 34 |
| `host-core-inner-fields` | 50 / 50 | 50 / 50 |
| `host-core-inner-locks` | 19 / 20 | 19 / 20 |
| `android-prod-reflection` | 0 / 18 | 0 / 0 |

The two line ceilings keep working room on purpose (1,024 and 536 lines): this change exists so that Wave 2 lanes can land
without a ratchet edit each. The next split lowers them again.

## Layer facts that decided the targets

- `goat2-host-bot` (layer 6) depends on `goat2-host-core` (5), so core code can move there only when core never calls it.
  Ports (4), peer (1) and kit (1) cannot name `Host`.
- The agent-side remote tools take a whole `Host` and are called only by `goat2-host-mcp-dispatch` (7), which already holds
  the MCP effects (`docs/design/adr-host-core-upward-mcp-bot-split.md`). They moved there.
- `pen_supervisor` names `goat2-host-mesh` (3), so it cannot live in `goat2-host-service` (2). It moved to mesh.
- `pen_service` names `Host`, `ws` and `phone_pairing`: it stays in the facade.

## What moved

| From | To |
|---|---|
| core `mcp/remote_dispatch/{thread_launch,task_create,origin_report,unwatch,remote_launch,remote_task_cancel}.rs`, the caller halves of `remote_control.rs` and `remote_read.rs`, `mcp/artifact_transfer_caller.rs` | `goat2-host-mcp-dispatch/src/mcp/remote_dispatch/` |
| core `core/peer_exec.rs` external mailbox watch, `search/host.rs` peer search | the same crate, as free functions over `&Host` |
| core `thread_actions/mod.rs` Git steps of `promote_worktree_branch` | `goat2-host-ports/src/thread_actions/promote.rs` |
| facade `shell_environment` | `goat2-host-kit` |
| facade `pen_supervisor` | `goat2-host-mesh`, re-exported by the facade |
| facade `ws/host_tests.rs` | `crates/goat2-host/tests/ws_host.rs` (and `tests/ws_host/`) |
| 22 public-API cases of facade `server/tests.rs` | `crates/goat2-host/tests/server_host_json.rs` |

`check_target_placement_admission` stays in core (`placement.rs`): the peer side calls it. The items the moved code names in
core became `pub`, and so did `pen_service::push_target` (a moved phone test reads it).

## CI worker sizing (#6777 part 2)

- `scripts/ci-runner-env.sh` computes the four worker counts per slot from vCPUs, RAM, cgroup limits and
  `LIDGE_RUNNER_SLOTS` (default 14). `.github/actions/prepare-runner-env` runs it right after checkout.
- 32 vCPUs and 128 GiB give 4 compile and 3 test workers with 14 slots, or 8 and 6 with 8 slots. Every job used 8 and 8
  (Vitest 6) before.
- Repository variables `CI_CARGO_BUILD_JOBS`, `CI_RUST_TEST_THREADS`, `CI_VITEST_MAX_WORKERS` and `CI_GOMAXPROCS` replace a
  computed value. A malformed value fails the job.
- The values are action inputs: `scripts/release/signpath-workflows.test.ts` refuses a workflow-level `env` in `ci.yml`.
- `goat2-release.yml` `desktop_other` had no limit on lidge and is sized now. A release build of a commit older than the
  action keeps a quarter of the vCPUs in `host_xbuild` (8 of 32, as before).

## Audits

- Plan audit: GO-WITH-FIXES, 1 blocker (`desktop_other` not sized), fixed. A first attempt ended on a provider rate limit
  without a verdict.
- Diff review: GO-WITH-FIXES, 0 blockers.
- Open P2, PR coverage: a PR that changes only `crates/goat2-host/src` no longer runs the relocated cases, because PR shards
  never start `host-it` for a source change (`scripts/ci-select-rust-crates.test.py` pins that rule). `lane=full` and
  `cargo test -p goat2-host` run them.
- Open P2, timing: the smaller worker counts are not measured against the job timeouts on the lidge box.

## Verification

On Linux x86_64, rustc 1.95, `CARGO_BUILD_JOBS=2`, `RUST_TEST_THREADS=2`.

- `cargo check --workspace --locked --all-targets`: exit 0, no warnings.
- `cargo clippy --locked --all-targets -D warnings` on the six touched crates: exit 0.
- Unit tests of the nine host crates concerned, plus `ws_host` and `server_host_json`: 4,114 passed, 0 failed, 4 ignored.
- Test names before and after are the same set (4,118 on Linux). Three relocated cases are macOS only.
- `cargo test --locked -p goat2-host --test '*'`: 169 binaries, 1,920 passed, 12 failed, 12 ignored. The 12 are in the three
  sandbox files: this VM has a world-writable folder in `PATH`, which the sandbox refuses, and one case needs
  `goat2-sandbox-exec` built first. With both corrected the three files pass, 15 of 15.
- Moved code: 327 items compared with the base, ignoring whitespace. 321 are identical, 6 differ only in the wiring of the new
  location or in import order.
- `cargo fmt --all -- --check`, `pnpm check:ratchets`, `check-native-mobile-ratchets.ts --android`,
  `check-layers.py --manifests`, `check-workflow-pins.py`, `ci-runner-env.sh --self-test`, `actionlint` 1.7.11: pass.
- `check-ci-cache-policy.test.ts` with `signpath-workflows.test.ts`: 27 of 28. "split cross-build" also fails on the base here,
  because rustup has no default toolchain on this VM.

After merging `goat2` `84ee147b17` (no conflicts): `cargo check --workspace --locked --all-targets` exit 0 with no warnings,
`pnpm check:ratchets` pass (`host-core-src-lines` 86,940), and the nine crates' unit tests plus `ws_host`,
`server_host_json`, `remote_dispatch_pen2`, `pen_supervisor`, `pen_supervisor_public` and `thread_actions`: 4,339 passed,
0 failed, 5 ignored. Clippy and the full integration run are from before the merge.

NOT RUN: Windows and macOS builds and tests, the workflows on a lidge runner, `lane=full`.

`scripts/disk-preflight.sh` refuses this VM (no kache, no `libssl-dev`). The builds ran as the lane brief asked.
