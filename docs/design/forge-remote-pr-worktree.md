# Forge L6: PR worktree on a remote machine

Status: 2026-12-07, plan (lane L6, branch `goat2_forge_remote_pr_worktree`). Benchmark row: [forge-benchmark.md](./forge-benchmark.md)
"PR worktree on a remote machine". Pins: GOAT 2 `origin/goat2` `ddb7dce38`; Orca `38a769c1fc4ad23ac1e36f54396d656cacf96b83`
(github.com/stablyai/orca, MIT, Copyright (c) 2026 Lovecast Inc.).

## Goal

A person viewing a pull request in a thread that runs on another machine can press **Worktree** in the
Check out dialog. The machine that owns the thread fetches the PR head (fork PRs included) into a new
GOAT-managed worktree in its own data folder, and a new thread starts there, on that machine. The option is
shown only when that machine advertises the capability; an older machine keeps today's behaviour (Local only).

## Why it was hidden (observed)

- Train 31b (`9d37699aa`, 2026-12-05) shipped PR checkout end to end and listed "remote worktree checkout" as a
  host gap (docs/lanes/right_panel_git_pr.md row 23).
- The owner fails closed: `execute_peer_panel_frame` refuses `git_prepare_pull_request_thread` with
  `mode: worktree` from any peer ("A remote peer can prepare a PR only in the thread's existing workspace",
  crates/goat2-host-core/src/ws/remote_panel/mod.rs:65-77 @ `ddb7dce38`), and the two-host test asserts that refusal
  (crates/goat2-host/tests/remote_panels.rs:1113).
- The web hides the button with `!machine` (apps/web/src/v1/seam/goat2/forge/V1PullRequestDetailSurface.tsx:396) and
  `prepare` returns early for `mode === "worktree" && machine` (usePrCheckout.ts:54).
- No security reason is recorded. Inferred reason: there was no capability for the UI to learn whether an owner
  could do it, and the follow-up `start_thread` on the owner had not been proven with `existing_worktree`.

What already works on the owner (read in source):

- `checkout_worktree` (crates/goat2-host-forge/src/forge/pr_checkout.rs:750) is the GOAT 1 port: it validates the head
  branch, picks a branch name that does not collide (`choose_branch`, `branch_name_conflicts`,
  `unrelated_branch_alternative`), fetches `refs/pull/<N>/head` (or the GitLab MR ref) and the fork's branch into
  temporary refs and requires both to agree with the provider's head SHA (`stage_heads`,
  pr_checkout_transaction.rs:211), allocates the worktree only under `<data dir>/worktrees/<repo>` with a lease,
  refuses a locked, prunable or foreign worktree, never touches the main checkout (so a dirty main checkout is safe),
  checks tracked changes before reusing an existing PR worktree, and undoes the branch and worktree on failure.
- The command handler (crates/goat2-host-core/src/core/commands.rs:9147) keeps a durable receipt per
  `clientRequestId`, checks the thread's workspace and Git boundary, and refuses a worktree another live thread uses.
- A remote `start_thread` forwards `workspaceStrategy` unchanged (`execute_remote_start` -> `ui_start_remote` ->
  owner `handle_ui_start`, remote_dispatch.rs:7111), and the owner validates `existing_worktree` against the
  project's repository and its managed roots (`check_worktree_path`, goat2-host-worktree prepare.rs:468). A worktree
  inside the managed root is recorded `managed: true`, so the owner's worktree retention and cleanup cover it.

## Design

1. **Owner capability.** New mesh capability `ui_remote_panels.pr_worktree/1` (`MESH_CAP_UI_REMOTE_PR_WORKTREE`,
   crates/goat2-host-peer/src/peer.rs) in `MESH_CAPABILITIES`. A host advertises it once its owner path accepts
   worktree mode.
2. **Owner accepts worktree mode.** Remove the refusal in `execute_peer_panel_frame`. The frame then runs the same
   durable command as a local request: same receipt, workspace check (`WorkspaceAccess::Write`), Git boundary,
   live-thread worktree exclusion, allocation in the owner's own data folder. Peer authority is unchanged:
   `UiThreadPanel` already needs `PeerCapability::ControlThreads`, the same right that lets a peer start a thread
   with a `worktree` strategy (remote new-thread picker) today.
3. **Origin refuses before sending to an older owner.** In `ui_remote_panel` (remote_dispatch.rs, beside the
   `supports_ui_remote_skills` check) a worktree-mode prepare to an owner without the capability answers
   `remote_outdated` ("Update GOAT 2 on <machine> to check out pull requests into a worktree there") and sends
   nothing. Without this an older owner still refuses (`failed_precondition`), with a worse message.
4. **UI learns the capability per machine.** `MachineNewThreadOptions` gains `prWorktreeCheckout: bool` (omitted
   when false). The origin sets it in `ui_new_thread_options` from the owner's hello in that same handshake and always
   overwrites whatever the owner's JSON said, so an owner cannot claim it and an older origin never sees an unknown
   field from a newer owner (the struct is `deny_unknown_fields`). An older origin never sends it, so the UI hides the
   option there too.
5. **Web.** `useMachineProviders` (which already reads `get_machine_new_thread_options` for a remote thread's
   models) also returns `prWorktreeCheckout`. The PR surface reads it only while the Check out dialog is open.
   `canWorktree` drops `!machine` and requires `prWorktreeCheckout === true` for a machine. `usePrCheckout.prepare`
   accepts worktree mode on a machine with the capability. A `remote_outdated` refusal of worktree mode (owner
   downgraded after the dialog opened) marks only the worktree option unavailable (new `worktreeUnavailable` in the
   checkout snapshot); Local stays usable. The dialog's existing "Worktree checkout is unavailable on <machine>" note
   shows only when the machine lacks the capability. After a successful prepare the hook already starts the thread
   with `machine` and `workspaceStrategy: existing_worktree`; the new thread opens on the owner.

### Safety (unchanged from local, now proven over two hosts)

- No dirty checkout: worktree mode never changes the main checkout; reuse of an existing PR worktree requires no
  tracked changes (pr_checkout.rs:942).
- Unique branch: `choose_branch` + `unrelated_branch_alternative`; fork PRs keep the contributor's branch name
  prefixed by the fork owner when it collides (pr_checkout_tests.rs:73).
- Allocation: only `<owner data dir>/worktrees/<repo>/<name>[-N]`, leased, symlink-refusing.
- Cleanup/retention: the worktree is managed (inside the managed root), so the owner's retention and
  `worktree.cleanup` apply; a failed checkout removes what it created.
- Idempotency: the owner's durable receipt is keyed by the peer-scoped `clientRequestId`; a lost reply is
  `unknown_outcome` and the UI says to inspect before retrying (existing path).

### WSL stopped-distro guard (Orca pr-start-point-wsl-gate.ts:10): does not apply

Orca's gate (`resolvePrStartPointUnlessWslStopped`, `guardWslUncPathAccess` in src/main/wsl/filesystem/wsl-unc-access-gate.ts)
refuses only **background** touches of a repo inside a stopped WSL distro (its push-target ensure). A user act passes
`wake: true` and may start the distro. GOAT 2's remote PR worktree is always a person's explicit act, and GOAT 2 has no
background PR start-point resolution and no WSL-distro project model (no `\\wsl$` handling in crates/). Adding the gate
here would be a no-op. If GOAT 2 later resolves PR start points in the background (for example a PR watch that
pre-fetches heads), that code must adopt the gate.

### Orca start point: what is ported and what is not

Orca resolves the PR start point on the machine that owns the repository (`withGitHubRepoExecution(repoPath,
connectionId, ...)`, pr-start-point.ts:37-41) and reads fork heads through `refs/pull/<N>/head` without a fork remote
(pr-start-point.ts:180). GOAT 2 adopts the first by routing the prepare to the owner (design 2-3); the second is
already in `stage_heads`. Not adopted: Orca's fallback to a previously fetched local head on a transient fetch
failure (pr-start-point.ts:150-166). GOAT 2 checks the fetched head against the provider's head SHA and fails the
checkout when they disagree; silently using an older head would undo that check. Recorded as a possible follow-up
(start on the older head and report `isOnPullRequestHead: false`, which the UI already warns about).

## Tests

- Two-host (crates/goat2-host/tests/remote_panels.rs, `Mesh::new_with_forge_b` with a mock forge on B):
  fork PR (`isCrossRepository`, head in a fork bare repo, `refs/pull/7/head` in the upstream bare) prepared from A in
  worktree mode on B's thread; asserts the worktree is under B's data dir, on the PR head, the main checkout's branch,
  HEAD and uncommitted change are unchanged; a retry with the same key replays the receipt; `start_thread` from A
  with `machine` + `existing_worktree` creates a thread on B whose workspace is that worktree, `managed: true`.
  `get_machine_new_thread_options` for B reports `prWorktreeCheckout: true`.
- Older owner: a fake peer advertising `ui_remote_panels/1` without the new capability gets no panel request and A
  answers `remote_outdated`.
- The existing refusal assertion at remote_panels.rs:1113 is replaced (it encoded the gap).
- Web unit: the surface shows Worktree enabled for a machine with the capability and disabled with the note without;
  `usePrCheckout` sends worktree mode with `machine`, starts the thread with `existing_worktree` + `machine`, and a
  worktree `remote_outdated` leaves Local enabled.
- Screen test: browser screenshot of the dialog for a remote thread, both states (PR evidence, not committed).

## Out of scope

- Running the project's setup script in the PR worktree (also not done locally; docs/lanes/pr_host_methods.md:50).
- Phone UI (worktree create stays desktop-only, right_panel_git_pr.md row 25).
