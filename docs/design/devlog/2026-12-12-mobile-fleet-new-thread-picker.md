# Mobile New Thread on the paired host's Pen 2 fleet machines

## Goal

On the phone's New Thread screen, tapping "on <machine> >" lists the machine the phone is paired with and every
machine of that host's linked Pen 2 fleet (online, connecting, offline). Picking a fleet machine names it in the hero
("on mac-studio >"), loads its projects, models and branches through the paired host, keeps the draft's repository
when that machine has it, and starts the thread there, then opens it.

## Baseline & Audit Evidence

Baseline: `origin/goat2` `41e5670357fa` (2026-12-12).

- Reported (owner, 2026-12-12, live iPhone): New Thread "on jun's MacBook Pro >" showed only that machine, none of
  the linked fleet (mac-studio, lidge, macbookpro2, macmini, macbookair, a Windows desktop).
- Inferred from code: `apps/mobile/src/features/threads/new-task-flow-provider.tsx` built `environments` only from
  projects whose environment is a saved (paired) connection, so fleet machines never appeared.
- Inferred from code (host): the phone socket already allows `get_machine_new_thread_options` (orchestration:read),
  `start_thread` with `machine` (orchestration:operate) and `list_refs` with `machine`
  (`crates/goat2-host-ws/src/ws/phone_policy.rs`). The relayed start (`execute_remote_start`,
  `crates/goat2-host-core/src/core/commands/execute_0_1.rs`) refuses attachments and carries no context records.
  Remote Git writes (checkout) are thread-scoped (`crates/goat2-host-core/src/ws/remote_panel/mod.rs`).
- Inferred from code (host): `browse_directory`, `create_project`, `create_directory` and `open_project_folder`
  with `machine` are desktop-only for phones by an explicit policy decision ("a phone reaches every machine itself
  (1-hop) and never pivots through a host to another"; also `2026-12-07-remote-add-project.md`).
- The desktop's Run on picker reads the same options (`apps/web/src/NewThreadMachinePicker.tsx`); PR #5528 (open,
  web only) keeps an online idle peer pickable and holds focus on the chosen one.

## Decisions

- Fleet machines come from the fleet snapshots each identified session already follows (FleetInterestSession);
  New Thread reads them only while it is the active flow and sends nothing to list them (PERF fleet unchanged).
  A machine also paired directly is listed once, as its paired row (GOAT 2 environment id = node id).
- A fleet machine is keyed `goat2-fleet-remote:<transport>:<node>` (moved to `apps/mobile/src/lib/fleetMachineKey.ts`
  so threads and fleet share it without a new layer edge). Its projects join the flow's project list under that key
  (one machine at a time), so draft stamps, the project picker and repository matching work unchanged.
- Picking a fleet machine holds focus interest with `open` on the relaying host (wakes an idle link) while New Thread
  shows it, then calls `goat2.machineNewThreadOptions` (new session method, `packages/client-runtime/src/goat2/fleetFeed.ts`).
  Same repository there: selected. None: its first project is selected and the project picker opens.
- The start goes straight through the relaying host (no outbox: the host answers only once that machine has the
  thread): `launchThread` with a `goat2-remote:<node>:<id>` thread id sends `start_thread` with `machine` and returns
  the created thread in remote form; the screen opens it. Attachments are refused with a reason before sending;
  context records go into the text. Local mode keeps the machine's checkout (as the desktop's Run on); branch
  checkout there is refused with a reason, worktree mode takes any base branch.
- Add Project on a fleet machine explains where to add it (desktop, or pair the phone with that machine) instead of
  opening a flow the host refuses. Wiring it needs a host policy change for phones (follow-up, owner decision).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mobile_fleet_new_thread_picker` | mobile fleet picker lane | client-runtime + mobile New Thread | see PR (2026-12-12) |

## Verification Proofs

On the branch (2026-12-12):

- `vp test run src/goat2/fleetFeed.machineOptions.test.ts` (client-runtime): options read and conversion,
  host refusal kept, `start_thread` with `machine` and remote thread id, context in text, attachments refused,
  `list_refs` with `machine`: 6 passed.
- `vp test run --project react new-task-flow-provider.fleet.test.tsx NewTaskEnvironmentPicker.fleet.test.tsx`
  (mobile): the picker lists the paired machine plus lidge, mac-studio and offline macmini (hidden and directly
  paired ones excluded), picking loads through the home host, keeps the repository, holds focus, lists refs with
  `machine`, builds the remote start; no repository -> project picker: 10 passed.
- `vp test run --project unit new-task-fleet-machines.test.ts` (status rules incl. #5528 idle, transport choice): 4 passed.
- `apps/mobile/src/connection/fleet-perf.test.tsx`: 3 passed, 1 skipped (as on the baseline).
- `pnpm --filter @goat/mobile typecheck`, `pnpm --filter @goat2/client-runtime typecheck`, `pnpm check:frontend
  --changed origin/goat2` (0 new), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings), mobile i18n
  catalog tests (9 locales).

NOT RUN: iOS Simulator Release Hermes boot and PR evidence screenshot (coordinator runs it on the exact head);
live run against a real fleet.

## Open Gaps

1. Add Project on a fleet machine from the phone: host phone policy keeps it desktop-only; needs an owner decision
   and a host change (`phone_policy.rs` BrowseDirectory/CreateProject/CreateDirectory/OpenProjectFolder with machine).
2. "No project" on a fleet machine and attachments in a fleet start: the relayed start carries neither yet.
