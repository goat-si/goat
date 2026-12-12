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
  Its one copy of the draft's project (desktop `matchCarriedProject` rule: unique repository, else unique folder,
  never title) takes the draft there. Without one, the draft stays where it is and the project picker opens with that
  machine's projects (route param `machine`); only a pick moves the draft (C-Gate round 1, Grok P1/P2).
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
2. "No project" on a fleet machine: the relay already starts a thread with no project and no folder (the desktop
   does: `apps/web/src/NewThreadHero.tsx`, `newThreadDraft.ts` `newThreadCwd`). Mobile does not offer it yet: a
   draft without a project lists no fleet machines, and a fleet machine with zero projects is refused with a reason.
   The owner's repro was a project draft ("What should we build in goat-si/goat?"). Next step: list fleet machines
   for no-project drafts and start them with no project and no cwd.
3. Attachments in a fleet start: `execute_remote_start` refuses them, so the phone asks to remove them first.
4. Opus P3s, deferred:
   - Thread context chips on the fleet machine read as "on another machine".
   - `worktreeProjectIds` is not used to gate New worktree.
   - Returning to a paired machine does not restore the project the draft had before.
   - The options cache outlives New Thread.
   - After an unknown-outcome failure, the creation id is reused for the same screen. This is deliberate: a fresh
     id there could create a duplicate thread.

## PABCD receipts

- **P (plan), recorded at C per the owner directive of 2026-12-12; the plan held from the start of B.** Class C3:
  client-runtime plus mobile, with shared client types and a mesh-adjacent client path. There is no wire contract,
  host or policy change. Scope: the New Thread machine picker, fleet machine options, branches and start, and Add
  Project behavior on a fleet machine. Acceptance:
  1. The picker lists the paired machine and every fleet machine with its status.
  2. Picking one loads its projects through the paired host, keeps the repository or lets the person choose, and
     starts there with `start_thread` and `machine`.
  3. `fleet-perf.test.tsx` stays green, with no idle fleet traffic.

  Invariants: zero new allowlist edges, ratchets at or below ceiling, no React Compiler bailouts, 9-locale parity,
  and paired-machine behavior unchanged. Verification commands are the ones listed under Verification Proofs.
- **A (pre-build audit), quick A-check against the plan, run at C because A was not a separate gate:** host
  assumptions re-read on `origin/goat2`.
  - `phone_policy.rs:197` (GetMachineNewThreadOptions, read), `:208` (ListRefs, read) and `:254` (StartThread,
    operate) allow these frames.
  - `:437` and `:444` keep BrowseDirectory and CreateProject with a machine LocalUiOnly.
  - `execute_0_1.rs:157` refuses attachments on a relayed start.

  The branch diff touches nothing under `packages/contracts`, `packages/contracts-rs` or `crates/`, and does not
  change the outbox schema (`thread-outbox-model.ts`). The security boundary stays with the host's policy.
- **B (build):**
  - `1b197b6858`: picker, options, remote start and tests.
  - `0dd5f4495e`: hook and lib split, plus the options read folded into `fleetFeed.ts` (ratchets).
  - `2ceefba8b6`: compiler-cache pin and the project picker test mock.

  Red before, green after, checked by running the new tests against base copies of the provider, picker and
  `commandMethod.ts`: the list was only `[home]`, and `start_thread` went out without `machine`.
- **C (check plus independent C-Gate):** fresh gates on `2ceefba8b6` are listed under Verification Proofs. The
  C-Gate dual review uses `task.create` with codex `xai/grok-4.7` at xhigh and codex `anthropic/claude-opus-5-5`
  at xhigh. The remote Opus run through aside on mbp-hub did not complete, so the local Opus review is the brief's
  fallback. Results are recorded below.
- **D (done):** a Ready PR against `goat2` (not merged), linked with `pull_request.link`, and Fast CI on the exact head.

### C-Gate round 1 (head 2ceefba8b6)

- Grok 4.7 at xhigh returned REQUEST_CHANGES.
  - **P1:** with no matching repository, the fleet switch moved the draft to that machine's first project.
    Keyboard cycling, or Back from the project picker, then left it there with Send enabled. Fixed: the draft
    stays, `chooseProject` opens the picker for that machine's projects, and `switchEnvironment` reports false.
  - **P2:** the repository match was the first of several and could match on title. Fixed with
    `matchCarriedFleetProject`, which applies the desktop rule.
  - **P3:** the fleet start builder could build a start that drops attachments. Fixed: it returns null when any
    attachment is present.
  - **P3, deferred:** the options cache outlives the flow, so a stale project list is possible. If that machine no
    longer has the project, the host refuses the start with its own message.
- Opus 5.5: the remote run through aside on mbp-hub did not complete. The local fallback review at xhigh is running.
- Opus 5.5 at xhigh, local fallback, on 2ceefba returned APPROVE with 0 P0/P1. Its P2s, fixed on this branch:
  - A late answer from a fleet machine could override a later manual pick. `setProject` and `selectEnvironment`
    now cancel the pending switch.
  - Editing a queued task, then picking a fleet machine, stranded the queued task. Fleet machines are neither listed
    nor switchable while a queued task is edited.
  - A single shared options cache could blank a stacked draft. The cache now keeps up to 8 machines and is not
    cleared on return to a paired machine. Re-picking a machine whose project is missing reloads it.
  - A PR draft moved to a fleet machine could start on a stale branch. The move now drops the PR checkout.
  - Corrected: P2 "No project" drafts never list fleet machines. This is in Open Gaps; the devlog's earlier wording
    was wrong.

### C-Gate round 2 (head a4b47e5329)

- Grok 4.7 (`continueFrom` of round 1) returned APPROVE. The round-1 P1, P2 and P3 are closed. Two P2s, fixed:
  - The "Projects on {machine}" picker still offered the paired machine's Add project and folder for threads without
    a project. Now Add project explains where to add it on that machine, and that folder is hidden.
  - `cycleHost` stayed on a fleet machine that only asked for a project choice. The next press now moves past it.
- C-Gate result: both reviewers APPROVE with 0 open P0/P1. The P2 fixes above came after both verdicts and get no
  further review round (repo rule: at most two rounds, only P0/P1 block).

