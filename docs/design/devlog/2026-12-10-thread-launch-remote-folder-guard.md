# Remote thread.launch folder guard

## Goal

An agent's `thread.launch` to another machine always says where the new thread works. A launch with
`host` and neither `cwd` nor `projectId` (nor `scratch: true`) is refused with
`remote_target_folder_required` and an actionable hint, instead of filing a top-level thread in that
machine's home folder outside any project or worktree.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `613edc4b4b` (2026-12-10).
- Reported (live incident, 2026-12-10): an agent in a repository project called `thread.launch` with
  `host` set to three linked machines and no `cwd`, `projectId`, `scratch` or `workspaceStrategy`; nine
  top-level threads landed in those machines' home folders.
- Inferred from code at the baseline:
  - `crates/goat2-host-core/src/mcp/remote_dispatch/thread_launch.rs` forwards a remote launch to
    `launch_on_remote_peer` without checking its folder arguments.
  - `crates/goat2-host-core/src/mcp/remote_dispatch/peer_launch.rs` `execute_remote_launch` falls back to
    `opts.default_cwd` (the host's home on a desktop install) when neither `cwd` nor a project resolves; a
    worktree there was refused only when that folder was not inside a Git repository.
  - The `thread.launch` catalog example "Launch a top-level thread on a remote Pen 2 peer"
    (`crates/goat2-host-mcp-catalog/src/catalog/remote_dispatch.json`) itself showed a folderless launch.
- Callers audited: local `thread.launch` (inherits the caller's project and folder; unchanged), outside MCP
  clients (already need `projectId`/`cwd`/`scratch` locally), remote `task.create` (shares the peer RPC with
  `RemoteWorkKind::Task`; unchanged), GOAT Bot (told to use `thread.launch` only for an explicit sidebar thread,
  never with `host` in `crates/goat2-host-ports/src/bot/prompts.rs`), UI starts on another machine (separate
  `ui_start` path; unchanged). Five existing remote tests in `crates/goat2-host/tests/remote_dispatch_pen2.rs`
  (offline/revoked peers, Plan probes, legacy peer frame) launched without a folder; they now pass
  `scratch: true`, which keeps their old placement explicitly.

## Decisions

- One pure check, `require_remote_launch_folder` in `crates/goat2-host-ports/src/mcp/remote_dispatch.rs`:
  accepted with `projectId` (without `scratch`, which drops it on the peer), a non-blank `cwd`, a non-blank
  `existing_worktree` path, or `scratch: true`; a new `worktree` strategy needs `cwd` or `projectId`, and with
  `scratch` only `cwd` (it needs a repository; review r1 P2). The refusal is
  `invalid_request` / `remote_target_folder_required`, classed "refused before anything ran" in
  `failure_classes.rs`.
- Called twice: on the origin after the keyed-receipt check (a finished keyed launch still answers as before)
  and before attachments are admitted, skipped when the key already holds a pending reservation (an origin from
  before the check sent it and lost the answer; the retry reconciles it with the peer, review r1 P1); on the peer at the top of `execute_remote_launch` for
  `RemoteWorkKind::Launch` only, so an origin that predates the check cannot spray threads either.
- Guide: `thread.launch`'s guide states the rule and the coding-lane form
  (`workspaceStrategy:{type:"worktree", baseRef}`); the remote example now passes `cwd`.
- Prompt: the `- Remote:` orchestration rule says `\`host\` launch needs cwd/projectId`, paid for by
  tightening the same rule ("targets linked hosts" and "heavy work" wording): net 0 bytes, `prompt-budget`
  stays 15206 and the pinned profile sizes are unchanged.
- `host-core-src-lines`: two call sites and `SentLaunch::pending`, under the 152090 ceiling (numbers in Verification Proofs).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-thread-launch-remote-folder-guard` | remote-folder-guard lane | guard, guide, prompt, tests | see report (2026-12-10) |

## Verification Proofs

- RED (core call sites reverted, helper and tests kept):
  `cargo test -p goat2-host --test remote_dispatch_pen2 -- a_remote_launch_without_a_folder remote_launch_files_by_cwd`
  -> 2 failed: the folderless launch returned `Ok` with a new thread on peer-b, and the worktree case answered
  `target_required` from the peer.
- GREEN (Linux runner; branch head in the lane report):
  - `cargo test -p goat2-host --test remote_dispatch_pen2` -> 121 passed; `--test plan_children` -> 2 passed.
  - `cargo test -p goat2-host-core --lib` -> passed; remote dispatch and recovery subset after the review fixes -> 93
    passed, including `a_folderless_remote_launch_reserved_before_the_check_is_still_reconciled`.
  - `cargo test -p goat2-host-ports --lib` -> 200 passed; `cargo test -p goat2-host-mcp-catalog` -> 10 passed.
  - `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings` (ports, core, mcp-catalog) and
    `cargo clippy -p goat2-host --test remote_dispatch_pen2 --test plan_children -- -D warnings` -> clean.
  - `pnpm check:ratchets` -> `prompt-budget` 15206/15206, `host-core-src-lines` 152073/152090.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Review: `gpt-6.1-terra` (high). Round 1 BLOCK (P1 pending keyed reservations; P2 projectId with scratch for a
  worktree; P2 blank existing-worktree path; P3 prompt wording); P1 and both P2 fixed. Round 2 PASS, no P0/P1.
- NOT RUN: `cargo test -p goat2-host` over every test binary: linking them filled the runner's disk, and free space
  then stayed under the 40 GB preflight floor.

## Open Gaps

- P2 (review r2, fix forward): an end-to-end test with a pending origin receipt and a completed peer receipt that
  returns the original thread and makes no duplicate.
- P3 (review r2, fix forward): the resident `- Remote:` line names only cwd/projectId (prompt budget at its ceiling);
  the guide and the refusal message name scratch and existing worktrees.
- Remote `task.create` without `cwd` still uses the target host's default folder (its guide says it takes
  this thread's folder). Out of scope here; next step: decide whether a remote task should carry the caller's
  folder or need one.
- NOT RUN: GOAT 1 source comparison (no GOAT 1 checkout on this machine). Per `docs/lanes/MCP-T3.md`, GOAT 1's
  `thread.launch` has no `cwd` and takes `projectId` or the caller's project.
