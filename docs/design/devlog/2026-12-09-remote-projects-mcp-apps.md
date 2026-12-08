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

## Audit A2 (Grok): PASS-WITH-FIXES
P1: a remote `subscribe_projects` must be routed before the local `watch_projects` arm (done: `remote_projects::names_a_machine`
gate in `crates/goat2-host-ws/src/ws/mod.rs`). P2: stale Plan sentences struck; redaction in place, project always sent.

## Check C1 (Grok): PASS
No P0/P1. Fixed forward: P2 feed replacement at the 8-feed cap (slots keyed by `subId` and generation, so a resubscribe keeps
its slot); P3 project `title` also redacted. Open P3: the web fake host and `hostDouble.ts` ignore `machine` on
`subscribe_projects` (harmless until the client follow-up sends it); repository identity URLs are not redacted (the
existing `UiNewThreadOptions` sends them as well).

## Decisions
- New capabilities instead of reusing `ui_remote_panels.add_project/1`: an older owner's closed `UiProjects` deserializer
  refuses `subscribe_projects`, and a `ui_thread_control/1` owner refuses `mcp_app_request`.
- The project feed polls snapshots (3 s, change-only, 3 unreachable reads tolerated) over `/mesh/rpc`, like
  `remote_storage::forward_memory_status`; trust is `ControlThreads`, the same as Add project.
- The relay forwards the owner's own answer. Until P3-R gives hosts an MCP app backend that answer is `not_available`
  (or `thread_not_found`), so the web/mobile client gate (`remoteThreadOps.ts` `mcp_app_request: no(...)`) stays closed.

## Branches & Commits
Branch `goat2_remote_projects_mcp_app_p1` from `7fc45fb11c`. Head SHA: see the PR.

## Verification
Observed on the Linux lane machine (red first, then green):
- Red: `cargo test -p goat2-contracts --test remote_projects_mcp_apps_frames` failed (schema refused `machine`);
  `cargo test -p goat2-host --test remote_projects_mcp_apps` 0/4 (remote feed answered with this host's empty list,
  `mcp_app_request` answered "not a command frame", no `remote_outdated`); the phone test failed (remote frame allowed).
- Green: contracts 1/1, phone tests 2/2, integration 4/4, owner unit tests 2/2, goat2-host-peer lib 56/56.
- Regression: `cargo test -p goat2-contracts` all binaries ok; `-p goat2-host-ws --lib` 269 passed;
  `-p goat2-host-core --lib` 1476 passed (3 ignored); goat2-host `dev_import` 13, `inbox_frames` 7, `phone_ws` 22,
  `project_clone_ws` 8, `projects_frames` 1, `projects_lifecycle` 9, `remote_dispatch_pen2` 113, `remote_panels` 33,
  `remote_settings` 14, `remote_thread_view` 51, `remote_ui_thread_start` 23; `-p goat2-parity` all ok.
- `cargo fmt --check` ok; `cargo clippy -p goat2-contracts -p goat2-host-peer -p goat2-host-core -p goat2-host-ws -p goat2-host
  --all-targets -- -D warnings` exit 0; `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts` 0 findings;
  `pnpm --filter @goat2/contracts-rs typecheck` and `pnpm --filter ./apps/web typecheck` exit 0.

NOT RUN: `cargo test --workspace`; macOS/Windows runs; a live two-machine Pen 2 run against real peers (the integration
tests use two real hosts over an in-memory Pen 2 loopback); a load/flake proof (no new fake-child deadline tests).
