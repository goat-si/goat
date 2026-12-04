# Lane goat2_pr_host_methods: PR host methods (GOAT 1 / T3 Code parity)

Backlog rows: P1 "PR detail parity: host methods the detail panel still needs", P1 "Phone PR screens on a GOAT 2
host", P1 "PR commits and PR single-commit diffs have no host or helper backend". v1 method list:
`packages/contracts/src/pullRequestMethods.ts:2-36`; v1 service `apps/server/src/pullRequest/PullRequestService.ts`;
v1 ws handlers `apps/server/src/ws.ts:2564-2600`; v1 scopes `apps/server/src/auth/RpcAuthorization.ts:223-230`.

## Constraint while W2 is in flight

W2-ports / W2-ws / W2-mcp / W2-cli / W2-core move `crates/goat2-host/src/**` and `crates/goat2-host-ports/`.
Until the lane owner says they have landed, nothing under those paths changes, and
`cargo check -p goat2-host --all-targets` must pass with zero edits there. Consequences:

- No new `ClientFrame` / `HostFrame` variant or field (`ws/phone.rs` `phone_frame_policy` is exhaustive;
  `HostFrame::HostStatus` is built literally in `ws/mod.rs`).
- No new `ForgeHostError` variant (matched exhaustively in `core/commands.rs:6618`, `mcp/extra_dispatch.rs:1307`,
  `forge/ws.rs`), no new field on `forge::protocol::PullRequestDetail` (built literally in `mcp/extra_dispatch.rs`,
  `core/pr_watch.rs`), no signature change of a `ForgeHost` method goat2-host calls.
- Allowed: new helper methods, new `ForgeOperation` / `ForgeRead` variants and `ForgeHost` methods, new contract
  modules, appended optional fields on contract structs that goat2-host does not build literally, new TS adapter
  files that are not registered yet.

## Slices (each one READY to Desk A; Rust is not self-landed during W2)

| Slice | Branch | Content |
|---|---|---|
| R reads | `goat2_pr_host_methods` | helper `pr.timeline` (v1 `PullRequestActivity`: comments, review threads with tails, overview threads, commits, reactions, reviewer verdicts), `pr.diff` (paged patch slices; `commit` = PR commit diff; `path` = one file), `pr.diff_file_contents`, change breakdown / files viewed if the v1 Code tab needs them; host-forge `ForgeOperation`s + `ForgeHost` methods with parameters in the flight/cache key; reverse read PR -> linked threads; `pull_request_list` refresh entry point; contracts module `forge_pr.rs`; TS adapter `prMethods.reads.ts` (unregistered) |
| W writes | `goat2_pr_host_methods_writes` (on R) | helper write methods over the vendored v1 provider (runAction incl. merge method / ready / draft / close / reopen / update-branch / auto-merge, submitReview incl. inline drafts + expected head, comment, updateComment, replyToThread, setThreadResolution, setReaction, reviewer candidates + request, label candidates + set, title/body update); detail `capabilities` + `viewerPermissions`; per-method capability, idempotency by clientRequestId, cache invalidation after a write; contracts `forge_pr_write.rs`; TS adapter `prMethods.writes.ts` (unregistered) |
| C checkout | `goat2_pr_host_methods_checkout` (on W) | v1 `git.preparePullRequestThread` git half (fetch PR head incl. forks into this folder or a new worktree, `GitManager.ts:2420-2744`) in a new host-forge file (`git_actions.rs` belongs to lane goat2_git_sync) |
| Wire | after W2-ws + W2-mcp land | `ClientFrame` variants + `CommandValue` fields, ws dispatch, phone policy (reads `orchestration:read`, writes `source-control:write` as v1 `clientRpcPermissions.ts:138-142`), remote-panel forwarding, host-status `pullRequestMethods` capability, `ForgeHostError` forge_disabled vs credential_unavailable, list `refresh` field, session registration of the TS adapters, web/mobile turn-on, prMethods.actionMap.test.ts update; thread creation half of checkout in core |

Gate per slice: `scripts/disk-preflight.sh`; `cargo fmt --check`; `cargo check --workspace --all-targets --locked`;
clippy `-D warnings` on touched crates; `cargo test -p goat2-host-forge -p goat2-contracts`; forge-helper tests +
typecheck; client-runtime tests; `pnpm -r typecheck`; `pnpm check:ratchets`; red-first evidence per behaviour.
Review: independent terra xhigh per slice (forge writes and contracts are C4).

The forge-enabled host advertises `host_status.pullRequestMethods`: `pull_request_list`,
`pull_request_get`, `thread_pull_request`, `link_thread_pull_request`, `unlink_thread_pull_request`,
`subscribe_pull_request`, `pull_request_timeline`, `pull_request_diff`,
`pull_request_diff_file_contents`, `pull_request_linked_threads`, and `git_prepare_pull_request_thread`. It omits the list when the
forge service is not configured. Clients enable each new read only when its command is listed.

`git_prepare_pull_request_thread` prepares a checkout and returns its branch and worktree path;
it does not start or move a thread. A client opening a new worktree thread can follow it with
`start_thread` using `workspaceStrategy: { type: "existing_worktree", worktreePath: result.worktreePath }`.
For local mode on an existing thread, its workspace metadata still needs the change-workspace
operation tracked in P1 “Branch switching, worktree handoff and checkpoint revert”; this checkout
does not claim to update that metadata. This follows v1's prepare-then-open flow in
`apps/web/src/state/sourceControlActions.ts:307-352`.
GOAT 1 also runs the project's setup for a worktree checkout with a `threadId`
(`apps/server/src/git/pullRequestSetup.ts:5-23`). GOAT 2's `existing_worktree` start currently
attaches without that setup step; the thread-workspace lane needs to decide how to run approved
setup for this handoff. This command does not run a setup script under the phone's Git-write scope.
