# ACP `session/list` host command and client wire (#4629 follow-up)

## Goal

#4629 (`92c85c561c`) landed `RegistryAgentEngine::list_sessions` and the per-instance
`SessionPageStore` (see [2026-12-09-domain1-tool-listing-acp-sessions.md](./2026-12-09-domain1-tool-listing-acp-sessions.md)),
but no frame reaches it. This slice adds the host command and the client sender so the app can list and page an
ACP registry instance's sessions. Branch `goat2_acp_session_list_host_client_wire` off `origin/goat2`
`542abc26aa`. Class C4 (new wire frame and peer frame).

## Plan

GOAT 1 reference: `server.listAcpRegistrySessions` (`packages/contracts/src/rpc.ts`, input
`AcpRegistryListSessionsInput {instanceId, projectId, cursor?, continuation?}`, result
`AcpRegistryListSessionsResult`), `probeManagement.ts:183-260`.

1. `crates/goat2-contracts`: `ClientFrame::ListAcpRegistrySessions {reqId, clientRequestId, instanceId,
   projectId, cursor?, machine?}` (cursor at most 2,048 chars, v1's bound; no `continuation`: GOAT 2's
   continuation tokens travel as `cursor`). `CommandValue.acpSessions: AcpRegistryListSessionsResult` with
   `AcpRegistrySession` (v1 shapes, `provider.rs`). Fixtures, regenerated TS and schema.
2. `crates/goat2-host-core`: `commands/providers.rs` `list_acp_sessions`: the instance must be a listed
   `acpRegistry` instance (`provider_not_found` / `invalid_request` otherwise), the project resolves to its
   `workspace_root` (`not_found`), `RegistrySource::factory_for_instance` + `target_of` give the engine and
   target, `RegistryAgentEngine::list_sessions` pages. `ListSessionsError::Unsupported` -> passing
   `not_available` "This ACP agent does not list its sessions."; `Page(ContinuationExpired)` ->
   `invalid_request`; `Agent`/`TimedOut` -> `driver_unavailable`. Dispatch group 7, outside the command
   lock (it can wait 25 s on an agent process), command-lock name.
3. Remote machines: the frame joins the provider flow frames (`goat2-host-peer` `remote_settings.rs`,
   read-only like `search_acp_registry`), so `machine` routes it over `UiProviderFlow` to the owning machine,
   which resolves its own project id. Phones: `LocalUiOnly` like the other provider frames (`phone.rs`).
4. TS: `apps/web/src/providers/wire.ts` + `hostProviderPort.ts` map `server.listAcpRegistrySessions` to the
   frame and `acpSessions` back; `surfaces.types.ts` `ProviderPortMethod`; seam `state/server.ts` command;
   `HostClient.REMOTE_PROVIDER_FLOW_COMMAND_TYPES`; `packages/v1/client-runtime` phone local-only list.
5. Mock agent `GOAT_ACP_SESSION_LIST=<n>`: advertise `sessionCapabilities.list`, answer `n` sessions then
   2 more behind `agent-2`.

## Tests (red first)

- `goat2-host` `tests/acp_registry.rs`: a registry instance with 300 sessions pages 256 + token, then 44
  from the store (no second `session/list` in the agent's request log), then the agent's `agent-2` page;
  without the capability the command refuses `not_available` and the agent sees no `session/list`; an
  unknown project is `not_found`.
- `goat2-host-peer` remote flow test lists the new frame as a read-only provider step.
- `apps/web` `hostProviderPort.test.ts`: `server.listAcpRegistrySessions` sends the frame with
  `cursor` and resolves `acpSessions`.

## Verification plan

`cargo fmt --check`; `cargo clippy -D warnings` and `cargo test` on goat2-contracts, goat2-host-peer,
goat2-host-core, goat2-host-ws, goat2-engine-acp (mock agent), goat2-host (`--test acp_registry`);
`pnpm -r --if-present typecheck`; vitest on the touched web/client-runtime files; `pnpm check:ratchets`;
`node scripts/check-discipline.ts`.

## Decisions

- A-gate (Grok `xai/grok-4.7`, task `thr_5ddd30d4dbd70134ccdf0694438d7b63`): FAIL with one P1, taken: the UI
  socket's forward match (`crates/goat2-host-ws/src/ws/remote_settings.rs`) must list the frame, or a frame with
  `machine` runs on the home host. It is listed beside `SearchAcpRegistry`, and all six peer sites
  (`ALLOWED_PROVIDER_FLOW_TYPES`, `is_provider_flow_frame`, `provider_flow_machine`, `clear_provider_flow_machine`,
  `provider_flow_request_id_mut`, `is_mutating_provider_flow_frame` read-only) name it. P2s taken: the fake host
  answers the frame (`fakeProviders.ts`, `commands-start.ts`); the agent's own page errors (`CursorTooLong`,
  `RepeatedCursor`) are `driver_unavailable`, only `ContinuationExpired` is `invalid_request`; a disabled instance
  is a passing `not_available` before any process starts; an empty `""` cursor is forwarded; the command is not in
  the read-only rerun list (a retry with the same request id replays the answer and starts no second agent) and runs outside the command lock; the seam command is in
  `apps/web/src/v1/seam/state/server.ts`. An unknown project is `invalid_request` "Project <id> was not found.",
  as `projects/scripts.rs` answers it (the host API has no `not_found` reason).
- Not in this PR: a Settings screen that calls `server.listAcpRegistrySessions`, and session import/delete
  (`server.importAcpRegistrySession`, `server.deleteAcpRegistrySession`).

## Verification Proofs

- `cargo test -p goat2-host --test acp_registry list_acp_registry_sessions` -> 2 passed. Mutation (the
  `execute_6_7.rs` arm made unreachable, reverted) -> both FAILED (`left: "invalid_request" right: "not_available"`).
- `npx vitest run src/providers/hostProviderPort.test.ts` (apps/web) -> 27 passed. Mutation (the `toCommand` case
  removed, reverted) -> the listing test FAILED.
