# Forge L6: PR worktree on a remote machine

Status: 2026-12-07, built (lane L6, branch `goat2_forge_remote_pr_worktree`). Benchmark row: [forge-benchmark.md](./forge-benchmark.md)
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
- The web hides the button with `!machine` (apps/web/src/forge/V1PullRequestDetailSurface.tsx:396) and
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

## Design

1. **Owner capability.** Mesh capability `ui_remote_panels.pr_worktree/1` (`MESH_CAP_UI_REMOTE_PR_WORKTREE`,
   crates/goat2-host-peer/src/peer.rs) in `MESH_CAPABILITIES`.
2. **Owner accepts worktree mode.** The refusal in `execute_peer_panel_frame` is gone. The frame runs the same durable
   command as a local request: receipt, workspace check (`WorkspaceAccess::Write`), Git boundary, live-thread worktree
   exclusion, allocation in the owner's own data folder. Peer authority is unchanged: `UiThreadPanel` already needs
   `PeerCapability::ControlThreads`, the right that lets a peer start a thread with a `worktree` strategy today.
3. **Peer-scoped receipt key (review round 1, P1).** The owner replaces a peer's PR checkout `clientRequestId` with
   `peer-panel-<sha256(peer node, id)>` before the command runs, so two machines, or a machine and the owner's own UI,
   that pick the same id never replay or conflict with each other; a retry from the same machine maps to the same key
   and replays (also across an owner restart, since the receipt is durable). This applies to local and worktree mode.
4. **Origin refuses before sending to an older owner.** In `ui_remote_panel` (beside the `supports_ui_remote_skills`
   check) a worktree-mode prepare to an owner without the capability answers `remote_outdated` ("Update GOAT 2 on
   <machine> to check out pull requests into a worktree there") and sends nothing.
5. **UI learns the capability per machine.** `MachineNewThreadOptions` gains `prWorktreeCheckout` (omitted when false).
   The origin sets it in `ui_new_thread_options` from the owner's hello in the same handshake and always overwrites the
   owner's reply. Owners never emit it, so an older origin (`deny_unknown_fields`) keeps parsing a newer owner's reply;
   an older origin never sends it, so the UI keeps Worktree off there. `get_machine_new_thread_options` has no
   local-machine shortcut (it always dials a peer), so the field is never computed for the local host.
6. **Disk before fetch (round 1, P2).** `checkout_worktree` refuses a new PR worktree at the critical free-space level
   (`goat2_host_worktree::worktree::space`, v1 15 GiB / 5%) before staging any ref or object; reuse is never refused,
   as in `create_worktree`.
7. **Web.** `useMachinePrWorktree` (apps/web/src/forge/useMachinePrWorktree.ts) reads
   `get_machine_new_thread_options` only while the Check out dialog is open and answers yes / no / unknown. Worktree is
   enabled for a machine only on yes; the "Worktree checkout is unavailable on <machine>" note shows only on no (or after a
   refusal), never while loading or after a failed read. `usePrCheckout.prepare` accepts worktree mode on such a machine;
   a prepared checkout starts its thread only in the mode it was prepared in, and the dialog's Start thread button uses the
   permission of that mode (round 1, P2). A `remote_outdated` refusal of worktree mode sets `worktreeUnavailable` in the
   checkout snapshot and leaves Local usable. After a prepare the hook starts the thread with `machine` and
   `workspaceStrategy: existing_worktree`; the thread is created on the owner.
8. **Start on the owner.** The owner records the `existing_worktree` workspace as `Preparing`; with the thread's first
   message its actor checks the path against the project's repository and managed roots (`check_worktree_path`) and
   marks it `Ready`, `managed: true`, so the owner's worktree retention and cleanup cover it. Same as a local PR worktree.

### Safety

- No dirty checkout: worktree mode never changes the main checkout (proven over two hosts with an uncommitted edit).
  Reusing an existing PR worktree that has tracked changes skips the fast-forward and returns
  `isOnPullRequestHead: false` (pr_checkout.rs:942); the dialog then warns "not confirmed on the latest commit". Same as local.
- Unique branch: `choose_branch` + `unrelated_branch_alternative`; a fork PR gets `goat2/pr-<N>/<branch>` and a local branch
  with the same head name is left alone (proven over two hosts). A PR checked out by an earlier build keeps its
  `t3code/pr-<N>/<branch>`.
- Allocation: only `<owner data dir>/worktrees/<repo>/<name>[-N]`, leased, symlink-refusing, critical disk refused first.
- Cleanup/retention: the attached worktree is `managed: true`; a failed checkout removes what it created (existing
  transaction undo). A prepared worktree whose thread never starts stays a managed worktree on the owner, listed by
  `worktree.inventory` and removable with the owner's cleanup, as for a local prepare.
- Idempotency: durable receipt under the peer-scoped key; a lost reply is `unknown_outcome` and the UI says to inspect.

### WSL stopped-distro guard (Orca pr-start-point-wsl-gate.ts:14): does not apply

Orca's gate (`resolvePrStartPointUnlessWslStopped`, `guardWslUncPathAccess` in src/main/wsl/filesystem/wsl-unc-access-gate.ts)
refuses only **background** touches of a repo inside a stopped WSL distro (its push-target ensure). A user act passes
`wake: true` and may start the distro. GOAT 2's remote PR worktree is always a person's explicit act, and GOAT 2 has no
background PR start-point resolution and no WSL-distro project model. The gate would be a no-op here. If GOAT 2 later
resolves PR start points in the background (for example a PR watch that pre-fetches heads), that code must adopt it.

### Orca start point: what is ported and what is not

Orca resolves the PR start point on the machine that owns the repository (`withGitHubRepoExecution(repoPath,
connectionId, ...)`, pr-start-point.ts:38) and reads fork heads through `refs/pull/<N>/head` without a fork remote
(pr-start-point.ts:180). GOAT 2 adopts the first by routing the prepare to the owner; the second is already in
`stage_heads`. Not adopted: Orca's reuse of an older local head after a transient fetch failure (pr-start-point.ts:159-170).
GOAT 2 checks the fetched head against the provider's head SHA; silently using an older head would undo that check.
Possible follow-up: start on the older head and report `isOnPullRequestHead: false`, which the UI already warns about.
No Orca code is copied (docs/PROVENANCE.md rows).

## Tests

- Two-host, crates/goat2-host/tests/remote_panels.rs:
  - `remote_pr_worktree_checkout_runs_on_owner_and_starts_thread_there`: fork PR #7 (head in a fork bare repo,
    `refs/pull/7/head` in origin's) prepared from A in worktree mode on B's thread. The worktree is under B's data dir on
    the PR head, on `t3code/pr-7/fix` (B's local `fix` untouched); B's main checkout keeps branch, HEAD and an
    uncommitted edit; the same key from A replays without a second checkout; B's own request with the same id runs (no
    `idempotency_conflict`; red without the peer-scoped key); `get_machine_new_thread_options` reports
    `prWorktreeCheckout: true`; `start_thread` + first `send_input` from A give a thread on B whose workspace is that
    worktree, `Ready`, `managed`.
  - `older_owner_never_receives_a_pr_worktree_checkout`: a fake owner without the capability receives no panel request,
    A answers `remote_outdated`, and its forged `prWorktreeCheckout: true` is overwritten to false.
  - `remote_git_status_actions_branches_refs_diff_and_role_authorization`: the old refusal assertion now expects the
    owner's `forge_disabled` (that host has no forge) and an unchanged repository.
- Browser (apps/web/src/forge/PrCheckout.browser.test.tsx): enabled for a capable owner (sends
  `mode: worktree` + `machine`, starts with `existing_worktree` + `machine`); off with the note for an owner without it;
  a `remote_outdated` worktree refusal leaves Local working; a refused remote worktree start retries in worktree mode.
  Screenshots of both dialog states go in the PR description.

## Review

Plan: terra (gpt-6.1-terra, xhigh) round 1 PASS WITH FIXES: P1 peer-scoped receipt key (fixed, design 3); P2 owner
must not emit the options flag (design 5, tested); P2 dirty reuse wording (Safety, corrected); P2 disk before fetch
(design 6); P2 mode-bound retry and loading vs unsupported (design 7, tested).

Implementation: terra round 2 (same reviewer, continued) PASS WITH FIXES, no P0/P1. Fixed now: an empty peer
`clientRequestId` is refused before hashing; only an explicit `remote_outdated` turns Worktree off (a transient
`not_available` takes the general path). Fix forward (P2/P3): reserve the `peer-panel-` prefix against local
clientRequestIds (a local client could only collide with a key it computes from a peer's node id and id); receipt tests
for a second peer, owner restart and lost reply; a test that an older origin decodes a newer owner's options reply
(owners never emit the field, by construction); a forced critical-disk case in `checkout_worktree`.

## Out of scope

- Running the project's setup script in the PR worktree (also not done locally; docs/lanes/pr_host_methods.md:50).
- Phone UI (worktree create stays desktop-only, right_panel_git_pr.md row 25).
- A test that forces the critical disk level inside `checkout_worktree` (the shared `space::level` thresholds have their
  own tests; no injection point exists in the forge crate).
