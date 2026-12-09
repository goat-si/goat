# G-INSPECT: the Node inspector guard finds the Node that really runs

## Goal

The host's Node inspector guard removes inspector argv from every child that is really the Node
runtime, including a Node reached through a renamed symlink on the child's PATH when an earlier PATH
entry holds a same-named file this user cannot execute.

## Baseline & Audit Evidence

Baseline `origin/goat2` `e3cb83e359` (2026-12-09).

- Observed: `crates/goat2-engine-api/src/node_inspector.rs` `executable` accepted any regular file
  with `mode & 0o111 != 0`, so a file with only group or other execute bits (owner = this user)
  ended the PATH search; execvp skips it with EACCES and runs the later entry.
- Observed: `crates/goat2-engine-api/src/path_env.rs` `runnable` and
  `crates/goat2-engine-acp/src/process.rs` `executable` already use `access(X_OK)`.
- Audit of the rest of the lane brief (security / sandbox / fuses), from `docs/backlog`:
  Electron fuse readback on Linux and Windows and the Linux updater apply path are IN PROGRESS in
  `goat2_p1_release_packaging` (`docs/backlog/P1.md`); the RunAsNode fuse is an owner PROPOSAL
  (`docs/backlog/P2.md`); the macOS seatbelt profile size limit in `goat2-sandbox` fails closed and
  is an OPEN P2 item of its own. None was taken into this slice.

## Decisions

- Reuse the engine-api check (`path_env::runnable`, now `pub(crate)`) instead of a third copy;
  Windows keeps `is_file`, as before.
- Review (codex gpt-6.1-terra xhigh, A+C gate, one round on `83dedd61492`): PASS, no P0/P1. P3 fixed
  forward: `access` checks the real ids while exec checks the effective ones, so `runnable` now
  calls `faccessat(AT_FDCWD, path, X_OK, AT_EACCESS)`; this also moves `path_env::resolve_program`
  to the effective ids. The reviewer found no GOAT 1 guard this slice lacks.
- The renamed-copy residual stays accepted: telling a copied Node binary apart needs running it.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_ginspect_access` | Part 4 G-INSPECT lane | engine-api guard, docs | see the lane report (2026-12-09) |

## Verification Proofs

- Red first: `cargo test -p goat2-engine-api --lib node_inspector` on the baseline plus the new test
  -> `an_earlier_entry_this_user_cannot_run_does_not_hide_a_renamed_node` FAILED
  (`runs_as_node` false).
- After the fix: `cargo test -p goat2-engine-api` -> 85 lib tests and all integration tests pass.
- The new test skips itself as root (an X_OK check passes root on any execute bit).

NOT RUN: macOS and Windows runs of the test (the change is Unix-only; Windows code is unchanged).

## Open Gaps

- Renamed copy of the Node binary: not identified by path (accepted residual, NODE_OPTIONS still
  stripped).
- `crates/goat2-engine-acp/src/process.rs` `executable` keeps its own `access(X_OK)` copy (real
  ids); it only differs for a set-ID host, which GOAT does not ship. Next: call the engine-api check.
