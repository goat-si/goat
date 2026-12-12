# P15-6: cross-machine ThreadGroup, Live Orchestration Board, spawnGroup rollback, thread.force_stop

Base: `origin/goat2` `41e5670357` (2026-12-12). Work class C4 (new MCP and wire contracts, a store on disk,
process teardown). Also delivers the desktop and web half of issue #5498 (named, collapsible thread sections); the mobile half stays
tracked there.

## Status

- P: this file. A: an independent A-gate (task, 2026-12-12) answered CHANGES; its findings and what closed them are
  below. B: done. C: both C-gate reviews PASS (round 3), local gates below. D: the Ready PR.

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

## A-gate findings and how they closed

- P1 force stop had no run fence and stopped whatever ran: `Msg::ForceStop` carries the run the caller named, and the
  actor checks it with `stop_fence_matches` when it takes the stop (`crates/goat2-host-core/src/core/actor/handle.rs`),
  as the fenced Stop does; a run that ended meanwhile is left alone (`already_stopped`). The host also checks before it
  sends, so a stale request never reaches the actor.
- P1 the hard teardown ran only after `finish_run`, so a wedged engine never got TERM/KILL: the actor calls
  `EngineSession::force_shutdown` first, then ends the run and stops the engine. An actor that has not taken the stop
  after 2 s is busy; the host then runs the same teardown from outside, only while the card still shows the named run
  on the same session (`crates/goat2-host-mcp-dispatch/src/mcp/thread_groups.rs` `still_targeted`).
- P1 a pending answer was the end of the audit: a stop still unanswered after 15 s answers `pending` and writes a
  second audit line with the same `auditId` when the actor takes it (contract doc on `ThreadForceStopAudit`).
- P1 remote force stop: `thread.force_stop` runs on the machine that runs the thread and refuses a thread it does not
  have. The board offers Force stop for this machine's members and the ordinary Stop, relayed over Pen 2, for another
  machine's: that ends the run and holds the queue there but leaves its engine process up. A hard teardown of a remote
  engine (as GOAT 1 could release or kill one) is a follow-up, not in this slice.
- P1 `clientRequestId` was dropped: the person's frame replays by its key, and a keyed MCP repeat (same caller, same key)
  answers what the first call did. A `pending` answer is not kept, so a repeat asks the thread again.
- `EngineSession::force_shutdown` defaults to nothing: the actor's bounded stop (shutdown budget, then the process group
  killed) is the teardown for drivers without a hard one; ACP caps its own wait at 2 s.
- host-core: 119809 / 119810 production lines after the fence (two lines of the stop arm were tidied to pay for it).

## C-gate round 1 (head 4fb6a4d58e, two independent reviews) and the fixes

- P1 (review 1): the outside teardown trusted the card, which still shows a run the actor has begun to end; the next
  queued run could take that session. It now asks the thread's runtime: the named run must still be active and not
  ending (`still_targeted`). Test `a_run_already_ending_is_never_torn_down_from_outside`: RED with the card check
  (1 teardown), GREEN with the runtime check (0). Engine events reach the actor through its one FIFO mailbox, so an exit
  the teardown causes is taken after the force stop sent before it.
- P1 (review 2): a folded section hid its running, needs-you and open threads, which had already left the project's
  list. A folded section now keeps those rows in sight, as a folded project does (`ThreadSidebarProjectsView` test and
  the e2e).
- Fixed forward (P2): a keyed `thread_group.spawn` repeat finds the group the first made; a spawn whose children could
  not be added rolls an empty group back; `hadSession` records the thread's live session, not the stop's result; the
  store wakes the groups feed only when a group changes (a remembered answer sends nothing); "Move to section" leaves
  the person's section the thread was in (never an agent's group); a new section from a local thread belongs to its
  project; Move up and down move past this project's neighbouring section; the row menu waits at most 400 ms for its
  chunk; the board says when a stop is pending and names each member's buttons.
- Open (P2, follow-ups): the groups snapshot is not paged (at the store caps it could pass the host frame limit); no
  hard teardown of a remote member's engine; no mobile sections or board (#5498).
- Layout: the L3 feature `apps/web/src/features/orchestration/` holds the groups feed hook, the section logic, the
  board model and the open-board state; the shell `apps/web/src/orchestration/` renders the sections, their row menu
  and the board with the shell's i18n, icons and dialogs (L3 may not import the shell), as lazy chunks.

## C-gate round 2 (head ca02d501ef)

- Review 2: PASS. Fixed forward: a section's fold reads what this device remembers fresh (another project's sections
  keep theirs); a pending stop shows as an info toast; a force stop after an ordinary Stop that is stuck on the engine
  waits for the actor (`pending`), which then tears the engine down itself (doc on `still_targeted`).
- Review 1: its P1 closed; a new P1 in the keyed spawn: a repeat replayed the remembered group even after it was
  rolled back, and could roll back a group the first call was still filling. Now a repeat finds the group only while
  it is kept, is told it is a replay, and never rolls the group back or clears its spawn mark. The repeat test then
  found the group with 5 members (the same two children under `local` and under this host's node id, which became
  known in between): the store resolves a member named without a machine against the group's `ownerMachine` (review
  2's P2), and a spawn records its children on the group's owner machine. Now 3 members.

## C-gate round 3 (head e4dd58b836, the round-2 fixes merged with origin/goat2 e4d2a513d2)

- Review 1 (round 3): PASS. Review 2 (round 3): PASS, no P0/P1; the merge with P15-10's feature slots and the
  `@goat2/client` Zone B move needs nothing from this slice (the slot ratchets and the feature index cover only
  `apps/web/src/slot-features/`).
- Fixed forward (P2): a parent's right to change its group and the check that a member on this machine exists now
  take both the group's `ownerMachine` and this machine's id now, so a group made before Pen gave this machine a node
  id (or a new one) keeps its parent and its local members (dispatch test
  `a_group_made_under_an_earlier_machine_id_still_knows_its_local_members`, RED before). A section folds or opens by
  what the sidebar shows, so on a device whose storage is blocked a folded section opens again
  (`ThreadSidebarProjectsView` test, RED before). `apps/web/entryIsolation.ts` names this slice's lazy modules
  itself: the `src/features/` pattern it relied on is meant for P15-10's slot features (follow-up for P15-10: point
  that pattern at `src/slot-features/`).
- After the merge `host-core-src-lines` read 119823 / 119810: origin/goat2 e4d2a513d2 had left 6 lines and this slice
  needs 19 (the `ForceStop` message, two frame partitions, seven catalog paths). The stop arm a sign-out, an account
  change and a force stop share now carries one `Option<AuthStopMode>` instead of three flags, and four
  single-statement actor match arms became one-line arms (no behavior change): 119808 / 119810.
- `cargo test -p goat2-contracts` found no canonical fixtures for the 12 new schema roots and the three new frames
  (`roundtrip` `canonical_and_derived_round_trip_and_validate`, `inventory_covers_all_tags`); they are under
  `crates/goat2-contracts/tests/fixtures/` (a spawn batch, a person's empty section, a rolled-back spawn, a stopped and
  an already-stopped force stop) and `packages/contracts-rs/test/fixtures.gen.ts` is regenerated.

## Second merge (origin/goat2 bacee9f1e0)

- Conflicts only in two lists both sides added to (`apps/web/entryIsolation.ts`, Stage Mode beside this slice's
  entries; `apps/web/src/i18n/coreCatalog.ts`, the lazy `stage`/`stageMode` and `orchestration` groups): both kept.
- `host-core-src-lines` read 119811 / 119810 (upstream added 3); the three clamp arms of
  `truncate_log_line_text` became one-line arms: 119805 / 119810.
- Every gate below was run again on the merged code (ace628b4f4); the PR description has those results.

## Verification (local, code at b353fde6b1, before the second merge)

Everything below ran on b353fde6b1 (origin/goat2 e4d2a513d2 merged).

- `cargo fmt --all --check`: clean. `cargo clippy --locked --all-targets -- -D warnings` on the 14 touched crates
  (contracts, engine-acp, engine-api, engine-claude, engine-sdk, goat2-host, host-core, host-engines, host-mcp,
  host-mcp-catalog, host-mcp-dispatch, host-ports, host-store, host-ws): clean.
- `cargo test --no-fail-fast` on goat2-contracts, -host-store, -host-mcp-dispatch, -host-mcp-catalog, -host-core and
  -host-ws: 158 test targets pass; goat2-host `remote_dispatch_pen2` (125, with the three-machine spawn and the
  failed batch that leaves no group) and `admission` pass. Two goat2-host-mcp-dispatch tests fail on this Linux box,
  `screen::headless_browser_host_tests` (`headless_host_screen_run_routes_tabs_through_the_headless_browser`,
  `disabled_browser_skill_refuses_tab_calls_and_leaves_other_surfaces_alone`): they drive the Chromium the machine
  has, which refuses the CDP tab (`unavailable`); this slice does not touch `screen/` or tab routing.
- RED before the fix, GREEN after: `a_group_made_under_an_earlier_machine_id_still_knows_its_local_members`
  (`not_authorized` for the group's own parent) and the `ThreadSidebarProjectsView` blocked-storage fold test.
- `pnpm -r typecheck`, `pnpm check:i18n` (0 problems, 9 locales), `pnpm check:ratchets` (`host-core-src-lines`
  119808 / 119810, `host-core-internal-deps` 35 / 35), `pnpm check:frontend --changed origin/goat2`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` (0), `node scripts/check-surface-parity.ts` (0),
  `node scripts/audit-unwired-seams.ts`: pass.
- `pnpm report:wire`: 31 scenarios, 0 violations; #31 `thread-groups-progress-60s-panel-closed` 656 B of 3,000 B (one
  snapshot frame, nothing for 24 member progress cards).
- `pnpm --filter @goat2/client test` and `pnpm --filter @goat2/web test` (1170 files, 7927 passed, 1 skipped);
  `pnpm --filter @goat2/web build`; `node apps/web/scripts/check-entry-bundle.mjs`: entry 8,054,232 B raw /
  2,440,403 B gzip, check passed (the orchestration chunks and their strings stay out of the entry).
- `e2e/orchestration-board.spec.ts` in light and dark: 2 passed (sections fold, the board force-stops the lead fenced
  to its run, opening the board subscribes to nothing new); the screenshots go to the PR, not the branch.
- Limits: see Open above.

