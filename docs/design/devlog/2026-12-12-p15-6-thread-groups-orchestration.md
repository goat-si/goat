# P15-6: cross-machine ThreadGroup, Live Orchestration Board, spawnGroup rollback, thread.force_stop

Base: `origin/goat2` `41e5670357` (2026-12-12). Work class C4 (new MCP and wire contracts, a store on disk,
process teardown). Also closes the sidebar half of issue #5498 (named, collapsible thread sections).

## Status

- P: this file. A: plan audited against the ratchets below. B: in progress.

## Constraints read at baseline

- `host-core-src-lines` 119776 / 119810 (34 lines free) and `host-core-internal-deps` 35 / 35: nothing that can live
  outside `crates/goat2-host-core` goes there, and host-core gets no new dependency.
- `prompt-budget` 15105 / 15129: the new MCP paths are found through `goat_describe`, never listed resident.
- `host-client-lines` 91 / 91 and `client-runtime-nonshim-prod-files` 464 / 464: new client code goes into
  `@goat2/client` and the web feature, not `apps/web/src/host/client*` or `packages/client-runtime`.
- Web layers (`scripts/frontend-layers.json`): `apps/web/src/features/<name>/` is one L3 unit, imported only through
  its `index.ts`.

## Plan

1. Contracts (`crates/goat2-contracts/src/thread_group.rs`): `ThreadGroup` `{ groupId, title?, ownerMachine,
   projectId?, members: [{ machineId, threadId, role }], createdBy, rollbackOnEmpty, position, revision, createdAt,
   updatedAt }`, the MCP inputs and results, `ThreadForceStopInput` / `ThreadForceStopResult`, three client frames
   (`subscribe_thread_groups`, `thread_group`, `force_stop_thread`), one host frame (`thread_groups`) and the
   `thread_groups/1` capability. TypeScript and JSON Schema regenerated into `packages/contracts-rs`.
2. Store (`crates/goat2-host-store/src/thread_groups.rs`): one JSON file per host data dir
   (`thread-groups/groups.json`, written with a temp file and rename), a revision per group for compare-and-swap,
   a change counter clients wait on, and the force-stop audit (`thread-groups/force-stop-audit.jsonl`). The owner
   machine holds the group; nothing is replicated, so no consensus protocol.
3. `spawnGroup` (`thread_group.spawn`): creates the group with the caller as parent, runs every `task.create` in
   parallel (local or `target.host`), adds each started child, and when none started (or the group is left with no
   child under `rollbackOnEmpty`) deletes it with a compare-and-swap on the revision it wrote, so a failed batch
   leaves no group behind and a group someone changed meanwhile is kept.
4. `thread.force_stop`: a new actor message that ends the active run, holds the queue and tears the engine down
   through `EngineSession::force_shutdown` (ACP: `shared_teardown.rs` `force_stop`, TERM then KILL in 300 ms;
   other drivers: their idempotent `shutdown`, then the process group is killed after the shutdown budget). A
   thread with nothing running answers `already_stopped`. Every call appends one audit line.
5. Host-ws: the three frames are answered in `goat2-host-ws` through one new `WsHost::mcp_tools` accessor; the
   subscription sends a snapshot, then one frame per structural change (never on member progress).
6. Web: `apps/web/src/features/orchestration/` (lazy chunk): the Live Orchestration Board (members by machine,
   live status from the cards the client already holds, including remote cards from the fleet subscription,
   tokens, needs-you reason, open PR links, focus and force stop) and collapsible ThreadGroup sections in the
   sidebar (#5498), 9 locales.
7. Wire budget: scenario 31 `thread-groups-progress-60s-panel-closed` holds a sidebar's thread group feed to
   <= 3,000 B over 60 s of member progress.

## Verification

Filled in as the work lands.

