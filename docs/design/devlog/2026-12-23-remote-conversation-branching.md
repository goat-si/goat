# Conversation branching on remote machines and paired phones

## Summary

Editing an earlier message and moving between `< 1 / 2 >` versions works only for threads on the connected computer. This change
forwards those commands, and the file restore that can go with them, to the computer that owns the thread, and lets an
owner-paired phone send them. An older host or peer refuses before anything is sent.

## Loop spec

- Archetype: satisfy a fixed specification (class C4: peer control, phone authorization, file writes).
- Trigger: owner decision on 2026-12-22 to enable branching for threads on other computers and on desktop.
- Goal: `rewind_branch`, `switch_branch`, the restore preview, apply and undo run on the thread's own machine.
- Non-goals: native iOS and Android screens, merging the PR, the local subscription fix in `fix/web-edit-user-message-host-status-sub`.
- Verifier: the commands under Verification.
- Stop condition: PR open (or a verified bundle on a 403), independent review with 0 P0/P1, origin report sent. No merge.
- Memory artifact: this file.
- Outcomes: DONE, or BLOCKED with the failing gate named.
- Escalation: a security finding that needs a product decision. Resource bounds: none stated, host limits apply.

## Evidence at 0d6a765007

- `crates/goat2-host-core/src/core/commands/execute_8_9_14.rs` refuses both commands when `machine` is set.
- `resolve_target_machine` (`mcp/remote_dispatch/peer_rpc.rs`) treats every machine except this one as remote, so an unknown
  machine never falls back to a local thread with the same id.
- A file-bearing rewind needs `expectedPlanHash`. The hash only comes from `checkpoint_restore` with `dryRun: true`, which has no
  `machine` field and is `LocalUiOnly` for phones. Opening the rewind alone would leave the file toggle unusable remotely.
- The actor retires the session before it checks that the hash is present. A request without a hash is refused too late.
- The phone write scope is `orchestration:operate`. `orchestration:write` does not exist.
- Peer RPC deadline is 30 s. The web client allows 120 s for a checkpoint restore.

## Decisions

- D1 Peer capability `ui_thread_control.branch/1` covers rewind, switch, checkpoint restore and redo. Missing: `remote_outdated`
  before any frame is sent.
- D2 Host status `remoteConversationBranching` says the connected host forwards all four. Clients refuse without it.
- D3 Rewind and switch use `UiThreadControl` with a new `ThreadCommandKind::Branch`. They are forwarded before the sending host's
  reply cache, as `clear_session` is. The owner keeps the receipt under a key scoped to the sending peer.
- D4 `checkpoint_restore` and `checkpoint_redo` gain an optional `machine` and use `UiThreadPanel`. The owner requires
  `ControlThreads`, checks the grant again right before a write, and runs the same `serve_checkpoint_*` functions as a local request.
- D5 Rewind attachments go through the existing upload transfer that `send_input` uses. Empty lists are omitted on the wire.
- D6 `restoreCheckpointTurn` without a well-formed `expectedPlanHash` is refused before forwarding and before the actor.
- D7 Phone policy:

  | Frame | Policy |
  |---|---|
  | rewind, local, no files | `Scope(orchestration:operate)` (unchanged) |
  | rewind, remote, no files | `OwnerScopes(orchestration:operate)` |
  | rewind with files, any machine | `OwnerScopes(orchestration:operate, filesystem:write)` |
  | switch, local / remote | `Scope` / `OwnerScopes` of `orchestration:operate` |
  | checkpoint_restore, dry run | `OwnerScopes(orchestration:operate, filesystem:read)` |
  | checkpoint_restore apply, checkpoint_redo | `LocalUiOnly` (unchanged) |

- D8 An agent run never rewinds or switches a thread on another machine. A frame naming this machine runs locally.
- D9 File-writing remote calls get four times the peer RPC deadline (120 s by default). A lost reply stays `unknown_outcome`.
- D10 The FFI gate flag has a UniFFI default of `false`, so existing native builds compile and stay closed.

## Audit amendments (independent audit, 2 P1 and 9 P2, all accepted)

- A1 (P1) The owner refuses a peer's rewind or switch of a bot thread while a Hub manages its bots, because the frame carries no
  `expectedPoolOwner`. The web hides the controls on remote bot threads.
- A2 (P1) The caller's live authority travels in `RewindBranchReq` and into the restore gate. It is read again before files are
  written and before the log line. A restore that already ran is undone without that check.
- A3 Rewind and switch are routed like `merge_back`: this machine's own id is cleared and runs locally, an agent run is refused,
  everything else is forwarded. The refusal in `execute_8_9_14.rs` stays as the last guard.
- A4 Checkpoint apply and redo count as mutating panel frames. A lost reply tells the person to check the files.
- A5 The owner runs the peer workspace and repository checks before a plan, apply, redo or file-bearing rewind.
- A6 Turn pairing, restore gate and plan hash are checked before the session is retired. The locked check stays the authority.
- A7 The web waits longer than the peer deadline and reuses the request key until the outcome is known.
- A8 Rewind and switch run off the global command lock.
- A9 Phone patterns are disjoint, so arm order cannot widen access.
- A10 The shared Rust client refuses the four frames when no host status flags were supplied. This replaces D10's wording.
- A11 The native screens ship in their own iOS and Android lanes. This PR delivers the contract, host and FFI for them.
- A12 A phone cannot undo a file restore. `checkpoint_redo` stays on the desktop, where the undo record is still available.

## File map

| Stage | Files |
|---|---|
| Contract | `goat2-contracts`: `host_frame_status.rs`, `client_frame_threads_git.rs`, `closed_git.rs`, `client_frame_impl.rs`, fixtures, generated TS and schema, test literals of `HostStatus` |
| Peer | `goat2-host-peer`: `peer.rs`, `thread_commands.rs`, `rpc/validation.rs`, `remote_panel.rs` |
| Ports | `goat2-host-ports`: `core/branch.rs` (D6), `ws/remote_panel.rs` |
| Core | `goat2-host-core`: `commands/routing.rs`, `execute_8_9_14.rs`, `remote_dispatch.rs`, `peer_handshake.rs`, `ui_control.rs`, `ui_panel.rs`, `peer_entry.rs` |
| WebSocket | `goat2-host-ws`: `feeds_status.rs`, `phone_policy.rs`, `connection/dispatch.rs`, `remote_panel/stream/unary.rs`, `ws_remote/remote_panel/mod.rs` |
| Shared Rust client | `goat2-client-core`: `rpc/remote_gates*.rs`, `contract_verify`; `goat2-client-ffi`: `rpc_ffi.rs` |
| TypeScript | `remoteThreadOps.ts`, `remoteCaps.ts`, `hostStatusFlags.ts`, `hostClient/threads.ts` |
| Web | `branchActions.ts`, `checkpointPlanRestore.ts`, fake host, tests, Playwright spec |

Field chain for `remoteConversationBranching`: created in `feeds_status.rs`, serialized by the contract, read by `remoteCaps.ts` and
`RemoteCommandGateFlags::from_host_status_object`, consumed by `remoteThreadOp`, `branchActions.ts` and the FFI gate.

## Build order

1. Contract and generated files. 2. Failing Rust tests. 3. Peer, ports, core and WebSocket. 4. Shared Rust client.
5. TypeScript client with failing tests first. 6. Web with failing tests first, then Playwright. 7. Full gates and review.

## Conditional paths and how each is triggered

| Path | Trigger | Observable result |
|---|---|---|
| Older peer | dialer whose hello lacks the capability | `remote_outdated`, zero frames sent |
| Older connected host | status without the flag | client refuses, nothing on the wire |
| Same id on both machines | thread created on A and B with one id | only B's log grows |
| Peer without control trust | role changed to worker | refused, B unchanged |
| File rewind without hash | frame sent with only the turn | `invalid_request`, session and log unchanged |
| Stale hash | file changed after the preview | `stalePlan`, no log line, files unchanged |
| Repeated key | same `clientRequestId` twice | one `branch.switched` on B |
| Temporary web session or non-owner | policy call with full scopes | denied |

## Bypass record

Client gates are an early warning only. A modified client can skip them. The final layer is the owner's `ControlThreads` check with the
closed frame parser, plus the phone policy on the connected host. Residual risk: a trusted peer that relays for a phone is trusted
as that peer, which is how `send_input` already works.

## Verification

- `cargo test -p goat2-contracts -p goat2-host-peer -p goat2-client-core -p goat2-client-ffi --locked`
- `cargo test -p goat2-host-ws --lib --locked`, `cargo test -p goat2-host --test conversation_branching --test remote_thread_view --test checkpoint_restore_plan --locked`
- Clippy with `-D warnings`, `cargo fmt --check`, `scripts/check-layers.py --manifests`, `scripts/check-ratchets.ts`, parity tests
- `@goat2/contracts-rs`, `@goat2/client`, `@goat2/client-runtime` and `@goat2/web` tests and typecheck, `pnpm check:i18n`, Playwright in light and dark

## Consultation

No separate architect pass was run. The brief fixes the design and names one independent audit for Phase A.

## Progress

- 2026-12-23: plan written, audited (GO-WITH-FIXES, 2 blockers) and amended.
- 2026-12-23: contract, host, peer, phone policy, shared Rust client, FFI, TypeScript client and web are written.
- The rewind call now carries a request key as its second argument. The same edit sent again after a lost answer uses the same key.
- The fake web host left the machine out of live thread lines, so a remote thread never showed new lines in a demo scene. The real
  host names it (`remote_thread_view.rs`), and the fake host now does too.
- Native clients stay closed after this change. iOS needs the new flag in `MobileWireRemoteCommandGateFlags` and must call
  `wireMethodSupportsRemoteMachineWithGates` where it calls `wireMethodSupportsRemoteMachine` today. Android needs the same.
- `apps/web/e2e/conversation-branching.spec.ts` looks for `data-rewind-branch-trigger`, which #6159 removed. It is not changed here.
  The remote flow has its own spec, `remote-conversation-branching.spec.ts`.
- Eight `cloud_auth_ffi` tests fail under `umask 0002` because their state folder is group-writable. They pass under `umask 022`.
- Independent C4 review, round 1: 2 P1, 3 P2. The access check moved to right before the branch line is written. `switch_branch` had the
  same gap and now carries the caller's access too. The second P1 (undo record lost when access ends during a restore) was withdrawn
  in round 2: the answer keeps its `redoId` and the owner's diff list still offers Undo. A test pins this.
- Round 2: 1 P1, a limit on remembered retry keys that was added after round 1. A dropped key could rewind twice, so the limit was
  removed again.
- Round 3, a short confirmation of that fix on 03575268b8: PASS with 0 P0/P1. `AGENTS.md` allows two rounds. The third was run because the
  task requires a passing review and round 2 had ended in FAIL.
- Open P2: a plan that goes stale between the first check and the locked check ends the engine session and may leave an unused native
  fork. Files and log stay unchanged. The shared phone validator cannot say "owner phone only", which the host enforces.
