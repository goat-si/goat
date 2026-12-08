# Remote project scripts feed and MCP app view relay (Remote 9-Surface P1)

## Goal
The host and Pen 2 protocol let a client on machine A (1) read machine B's live project list, including each project's
scripts, through `subscribe_projects` with `machine`, and (2) send a remote thread's `mcp_app_request` to the thread's
owning machine. Client opt-in is a follow-up (see Audit A1). An older peer is refused in place with `remote_outdated` before anything is sent. Local callers that omit
`machine` behave exactly as before.

## Baseline & Audit Evidence
Baseline `origin/goat2` @ 7fc45fb11c. Inferred from reading code:
- `subscribe_projects` has no `machine` (`crates/goat2-contracts/src/subscribe/client_frame_settings_projects.rs:144-150`,
  `closed_frames.rs:742`), so a remote thread's project scripts stay hidden
  (`docs/design/devlog/2026-12-09-remote-panel-surfaces-audit.md` row 1).
- `mcp_app_request` has no `machine` (`client_frame_providers_bots.rs:843-855`); clients refuse it on remote threads
  (`packages/contracts-rs/src/remoteThreadOps.ts:112`).
- The production host has no local `mcp_app_request` backend: the frame reaches the `execute_10_16.rs:517` fallthrough
  and is answered `invalid_request` "not a command frame" (also recorded as the open P3-R item in
  `docs/lanes/goat2_remote_actions_parity.md:125`).

## Plan
Contracts (additive, optional, closed deserializers updated): `machine?: MachineRef` on `subscribe_projects` and
`mcp_app_request`; TS regenerated.

Projects feed (`ui_remote_panels.projects/1`, `PeerRpcBody::UiProjects`, `ControlThreads` trust like Add project):
- goat2-host-peer `remote_projects.rs`: allowlist `subscribe_projects`; `projects_machine`/`clear_projects_machine`
  cover it; it is not mutating.
- Sender (goat2-host-ws `remote_projects.rs`): a `subscribe_projects` naming another machine starts a per-sub feed task
  that reads the owner's list through `remote_projects_rpc` and emits `projects` on change (snapshot polling like
  `remote_storage::forward_memory_status`); transient `remote_unreachable` retries a bounded number of times, any
  other refusal ends the feed with an `error` frame carrying the reason. Naming this machine is the local feed.
- Sender capability check (`ui_panel.rs ui_remote_projects`): `subscribe_projects` needs the new capability, else
  `remote_outdated` before the frame is sent.
- Owner (goat2-host-core `ws/remote_projects.rs`): answers `{projects}` from its own `watch_projects`, with script
  commands passed through the owner's peer secret filter.

MCP app relay (`ui_thread_control.mcp_apps/1`, `PeerRpcBody::UiThreadControl`):
- goat2-host-peer: `ThreadCommandKind::McpApp` in `thread_commands.rs`; closed field list for `mcp_app_request` in
  `rpc.rs deserialize_ui_thread_control` (`type reqId clientRequestId threadId itemId request`).
- Sender: routed before dedupe like approve_worktree_script; a run never forwards; `ui_control.rs` refuses an owner
  without the capability as `remote_outdated` before sending.
- Owner: existing `UiThreadControl` checks (ControlThreads, no phone origin) then its own local command path.
- Local backend honesty: a dedicated arm answers `thread_not_found` for an unknown thread and otherwise
  `not_available` (superseded by Audit A1 below).
  The real tool/resource backend stays the P3-R open item; the relay forwards whatever the owner answers.

Client gate: `remoteThreadOps.ts` keeps `mcp_app_request: no(...)` (non-visual scope; enabling it is a client change
once the owner backend lands).

## Verification plan
Red first: contracts tests for both optional fields; peer unit tests (allowlists, kinds); two-host Pen 2 integration
tests in a new `crates/goat2-host/tests/remote_projects_mcp_apps.rs`: remote feed round trip and live update, older
peer refused with nothing sent, remote `mcp_app_request` answered by the owner (distinguishable from a local answer),
older owner refused with nothing sent. Then fmt, clippy -D warnings on touched crates, the touched test suites,
`pnpm check:ratchets`, `node scripts/check-discipline.ts`.

## Audit A1 (Grok xai/grok-4.7): FAIL, fixes adopted
- P0 phone pivot: `phone.rs` classifies `subscribe_projects` / `mcp_app_request` with `..`; with `machine: Some(_)` both
  become `LocalUiOnly` (the phone talks to each machine itself). Tested for every phone scope. The MCP forward never
  sets `from_phone`.
- Local answer: a dedicated `Command::McpAppRequest` arm (the shared `_` fallthrough stays). Unknown thread ->
  `thread_not_found`; otherwise `not_available` "MCP app requests are not served on this host yet" (no
  `McpAppRequestErrorReason`, which the UI would show as a provider fault).
- Idempotency: the owner scopes `clientRequestId` of a forwarded `mcp_app_request` to the Pen-proved peer (as
  `peer_entry.rs` does for workspace commands); `call_tool` / `update_model_context` lost mid-flight answer
  `unknown_outcome` on the sender; a run never forwards; deserialize errors never quote `request.arguments`.
- Two-hop: owner still refuses a projects frame carrying `machine`; peer field list for `mcp_app_request` omits it.
- Secrets: owner passes each project's `workspaceRoot`, script `name` and `command` through `PeerSecretFilter`.
- Feed: per-sub task in `subs` (unsubscribe aborts), bounded per connection, send only on change.
- Goal narrowed: this PR is the host/protocol relay. Client opt-in (a `host_status` flag, `watchProjects(machine)`, the
  remote script hook, the `owner` op in `remoteThreadOps.ts`) is a follow-up; the client refusal for MCP apps stays
  until a real backend exists (P3-R).
