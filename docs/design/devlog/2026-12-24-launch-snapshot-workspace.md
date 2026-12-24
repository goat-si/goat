# Launch snapshot workspace

## Goal

A coordinator can launch a read or verify thread on a repository without giving it the shared checkout.
`thread.launch` takes `workspaceStrategy: {type: "snapshot"}`: the new thread works in its own GOAT-managed
worktree holding the source folder's `HEAD` plus its uncommitted changes, so `git apply`, edits and builds in
its folder never change the source checkout.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `b0c18a7b07` (2026-12-24). Work class C4 (public wire and tool schema).
- Reported: in a live eight-lane orchestration a read/verify child launched with `cwd` at the main repository and no
  worktree strategy could change the parent's working tree.
- Confirmed in code at the baseline:
  - `crates/goat2-contracts/src/workspace.rs` `WorkspaceStrategy` has `root`, `worktree`, `existing_worktree`.
    Omitted means the folder itself. No variant protects it.
  - `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/thread_launch.rs` passes `cwd` to the engine as is, with
    the caller's runtime mode when none is given (normally `full-access`).
  - `crates/goat2-contracts/src/model.rs` `RuntimeMode` has no read-only mode, and each engine maps modes itself, so a
    provider sandbox cannot give one guarantee on macOS, Linux and Windows. A read-only folder also breaks verify
    work, which writes `target/` and `node_modules/`.
  - `crates/goat2-host-worktree/src/worktree/carry/capture.rs` `capture_snapshot` and `PrepareExtras.carry_snapshot`
    already copy `HEAD` plus uncommitted and untracked (not ignored) files into a new worktree for forks, without
    writing the source's index or files.
  - Local `task.create` refuses every `workspaceStrategy` and uses `isolation`. Remote `task.create` takes one.
  - Older Pen 2 peers cannot decode an unknown strategy type (`deny_unknown_fields`, tagged enum).

## Decisions

1. Contract: a fourth variant `{type: "snapshot"}` with no fields. The name says what the child gets. `read_only` was
   rejected because the child may write in its copy. `branch`, `baseRef`, `worktreePath` and unknown keys are refused
   by the closed decoder.
2. Enforcement: isolation by checkout, on every engine and OS. `prepare/flow.rs` handles the variant by capturing the
   source, then running the existing `Worktree` path with the captured base commit, `startFromOrigin: false` and the
   captured ref as `carry_snapshot` (`prepare/snapshot.rs`). The captured ref lives only for that attempt and is
   removed on success and on failure, so the saved launch never names it. A Retry continues in a checkout already
   recorded, otherwise it captures again. Capture starts over up to three times when the source changes under it.
   `symlinkDirectories` from `goat.json` are not linked in a snapshot, also after a restore: a write through such a
   link lands in the source checkout, unseen by `git status` (plan audit P1).
3. No fallback to the shared folder: a source that cannot be captured (not a repository, no commit, submodules, sparse
   checkout, unmerged index) fails the launch or its preparation, and the launcher is told.
4. Refused combinations: `scratch: true` (`invalid_params`), a folder outside a repository (`target_required`), a
   caller in Plan mode (as for `worktree`), remote `task.create` with `isolation: "shared"`, remote `task.create`
   without `cwd` (`remote_target_folder_required`), local `task.create` (points to `thread.launch`), a forwarded
   `send_input` (the peer may not know the type, and a send has no capability answer to check).
5. Pen 2: new capability `remote_dispatch.workspace_snapshot/1`. The origin refuses before sending to a peer without
   it: an agent launch or task with `remote_outdated`, a person's start with `not_available`.
6. Session text (`agent_rules.rs`, used by the existing `worktree_block`): a snapshot session is told its folder is a
   private copy and that it must not write to the source folder or another checkout of the repository. The card marks
   a snapshot, and names the folder it was copied from, through the existing `ThreadWorkspace.note`, written by
   `snapshot_note` and read by `snapshot_source` next to it, so there is no card schema change. The workspace `root`
   cannot name the source: for a checkout of a managed repository it is the bare mirror.
7. Reminder: a thread started by another local thread, in a mode that writes without asking, whose folder is in the
   same checkout as its starter's folder (or as the source of its starter's snapshot), gets a two-sentence reminder.
   It refuses nothing and changes no mode. Existing launches and local tasks in the starter's checkout get it too.
8. Limit stated in the guide: a `full-access` child can still write to the source by absolute path. The snapshot
   removes the accidental path (its own folder), and a narrower `runtimeMode` adds the provider's sandbox. Git
   branches, stashes and config are shared with the source repository, a repository setup script gets
   `GOAT_PROJECT_ROOT`, and a tracked symlink with an absolute target still points where it did. Untracked files that
   are not ignored enter the shared Git object store, as in a fork.
9. Catalog: `thread.launch` was close to its 7,500 byte `goat_describe` cap, so its guide, schema description and
   examples were tightened (text the schema already says) to make room. The cap is unchanged.

## Plan audit

Independent audit (`claude-opus-5-6`, high) of this plan at the baseline: 1 P1, 9 P2, no P0. All ten are taken above
or in the code: the symlink links (P1), the ref of an attempt against the saved launch, retryable capture races, a
planned branch the source left behind, resume order and Stop, `strategy_of` for a card without its saved launch, the
mark kept by "start in a new worktree", forwarded sends, `Snapshot {}` with braces (serde drops extra keys of a unit
variant unseen), and tighter reminder conditions.

## Files

- Contract: `crates/goat2-contracts/src/workspace.rs` (variant, wire decoder, `makes_worktree()`), generated
  `packages/contracts-rs/**`.
- Preparation: `crates/goat2-host-worktree/src/worktree/{prepare.rs,prepare/flow.rs,stored_launch.rs,agent_rules.rs}`.
- Validation and peers: `crates/goat2-host-ports/src/mcp/remote_dispatch.rs`, `.../repo_infer.rs`,
  `crates/goat2-host-peer/src/{peer.rs,client.rs,client/handshake.rs}`.
- Dispatch: `crates/goat2-host-mcp-dispatch/src/mcp/remote_dispatch/{thread_launch,task_create,remote_launch}.rs`.
- Core call sites only: `execute_0_1.rs`, `peer_launch.rs`, `ui_start.rs`, `actor/permit.rs`.
- Restore: `crates/goat2-host-worktree/src/worktree/restore_core/recreate.rs`,
  `crates/goat2-host-worktree-runtime/src/worktree/restore/`.
- Catalog: `crates/goat2-host-mcp-catalog/src/catalog/remote_dispatch.json` (schema, guide).
- Web demo host: `apps/web/src/host/fake-host/helpers.ts`.

## Tests (red first)

- Contract: `snapshot` round-trips and matches the schema. Extra fields are refused.
- Preparation with real Git: the child has the source's committed, staged, unstaged and untracked content; edits and
  `git apply` in the child leave the source's status, index and files as they were; no snapshot ref is left after
  success or failure; a Retry after a failed setup keeps the carried changes; submodule and unborn sources fail.
- Validation: each refused combination above, and the older peer.
- End to end through `thread.launch`: the engine starts in the snapshot folder.
- Session text: snapshot block, reminder shown only for a shared checkout, nothing for other threads.

## Verification Proofs

Code at `fbf7842763`, rebased on `origin/goat2` `f11179d7b3`, on a Linux runner.

- RED before the implementation: `c52d_workspace` 1 failed, `goat2-host-worktree` `snapshot_tests` 11 failed,
  `goat2-host-ports` 2 failed, all because `snapshot` was an unknown type. Each protection was also removed on its own
  afterwards: linking `symlinkDirectories` fails `configured_directories_are_not_linked_to_the_source`, passing
  `SnapshotConsumed` to the saved launch fails `a_saved_launch_records_the_attempt`.
- `cargo test --lib`: worktree 368, worktree-runtime 74, ports 649, peer 93, mcp 396, mcp-catalog 36, mcp-dispatch 746,
  forge 951, core 728 passed, 0 failed.
- `cargo test -p goat2-contracts`: 1,045 passed in 162 binaries, the generated file drift check included.
- `cargo test -p goat2-host` for `core_behaviour`, `worktree_threads`, `session_instructions`, `remote_dispatch_pen2`,
  `remote_ui_thread_start`, `plan_children`, `worktree_restore`, `fork_command`: 667 passed, 0 failed.
- `cargo clippy --all-targets -- -D warnings` on the ten changed crates and on `core_behaviour`, `cargo fmt --all
  --check`: clean.
- `pnpm check:ratchets` passes (`host-core-src-lines` 87200 of 88000), `pnpm check:parity` 0 findings,
  `pnpm -r typecheck` clean, `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Code review: independent (`claude-opus-5-6`, high) on the first commit, no P0 or P1, 2 P2, PASS. Both P2 are fixed
  (the source named in the session text, the reminder for helpers of a snapshot thread), as are aliased paths, the
  reminder that vanished with an archived starter, retries of permanent refusals, the note left after a workspace
  change and the test gaps for the capture loop and Stop. These fixes had no second review.
- NOT RUN: macOS and Windows. The checkout, capture and restore code is shared with worktree forks, which run there.
- NOT RUN: a real provider session. The end-to-end tests use the fake engine with real Git repositories.
- NOT RUN: the other `goat2-host` test binaries, the workspace-wide suite, and web, Electron and mobile tests.

## Open Gaps

- A second attempt that crashes between planning its branch and recording its checkout, after the first checkout was
  deleted by hand, leaves an unfinished worktree without the message an ordinary worktree gives (review P3).
- The guide names submodules, scratch and no commit as limits. Sparse checkouts, unresolved merges and nested
  untracked repositories are only named by the refusal, because the entry is at its byte cap (review P3).
- No test covers a snapshot of a checkout of a managed repository end to end, or the owning machine's refusal of a
  task snapshot without a folder (review P3).
- Local `task.create` has no snapshot. Next step: an `isolation: "snapshot"` value if coordinators ask for it.
