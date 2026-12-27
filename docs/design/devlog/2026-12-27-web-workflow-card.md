# Running workflows and subagents in the web client

## Goal
A workflow or native subagent that goes on after its turn is visible in the web client while it runs: in the timeline, the
sidebar, the agents panel and the composer. A person can see its phases and agents, open an agent, stop it, and continue a
run that a restart cut short.

## Baseline & Audit Evidence
Baseline `b647ab1ddfa6c9874a49f7ed94cda13d7e3e19c9`, 2026-12-27. Read from code:

- `packages/goat2-client/src/hostStore.ts:878-882` keeps `thread_live_work` as `ThreadView.liveWork`, and nothing in
  `apps/web/src` read it.
- `apps/web/src/timeline/projectThread.ts:946-957` drew running items only, which the store drops when their run ends.
- `apps/web/src/timeline/projectThreadDecode.ts` decodes with the v1 item schema, which drops `workflow` and `trigger`.
- `crates/goat2-host-core/src/core/commands/turn_item.rs:45-60` finds an item in the log or among the running ones. A
  workflow's agent is neither, so `get_turn_item` refuses its id.

## Decisions
- The rules of a workflow's view live in `packages/goat2-client/runtime/state/` (`workflowRun.ts`, `workflowFailure.ts`,
  `liveWork.ts`) and follow the Rust client core's `domains/workflows`. A web test reads the
  contract's own `thread_live_work` fixture.
- The card and its parts are in `apps/web/src/timeline/workflow/`. The number of files under `apps/web/src/components` may
  only go down.
- Live work is merged into the running items the timeline already draws. A row stands in the turn that started it, where
  its finished item will stand, so it does not jump when the work ends. A stored end that is newer than the live row wins.
- An engine reports the end of its work before it writes the item, up to 45 s before (`REPORT_GRACE`,
  `crates/goat2-engine-claude/src/engine/workflows.rs:19`). The store keeps work that left the live list as
  `ThreadView.endingWork` (`packages/goat2-client/src/endingWork.ts`) until its item is stored, so a card never vanishes
  in between. It shows "Finishing" and no Stop. The stored item removes it from the store, so it cannot come back when that
  line leaves the window of held lines.
- A turn that is cut short takes only the work with it that had reported nothing (`end_turn`,
  `crates/goat2-engine-api/src/native_work/state.rs`). Such a row still has `updatedAt` equal to `startedAt`. Other work
  goes on and waits for its stored end like any other.
- An engine may use an agent's id again, also in one run. A stored item, a task text or a script is of a live row only when
  the item is the same, or the run where the item is not known. The host stores an end for each started item.
- A workflow's agents have no rows of their own in the timeline. The card shows them. In the agents list each has a key
  made of the workflow and its start position, so an open drawer stays on an agent that gets an id or is started again.
- A running agent's time counts from the start in its live row. The snapshot says only how long it had run by then, and the
  card and the agents list must not show two times.
- A stopped agent is in the total and never among the failures. Red is for failures only.
- Stop is sent with the task, driver and run of the live row. Stopping a workflow sends no request for its agents.
- Resume and Run again send a message to the thread. There is no host command for it.
- The live list does not carry the script and the client drops the call's item when its turn ends, so the card asks
  `get_turn_item` for it when a person opens the script.
- The sidebar takes the live tasks from threads this client has open (`apps/web/src/threads/liveWorkCards.ts`). The host's
  card does not carry them.
- What is open in a card is kept outside the row and mirrored in state as a new map. A mutable set alone was not redrawn
  under React Compiler (found by the browser test).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/web-live-workflow-subagent-ui` | web workflow lane | `packages/goat2-client`, `apps/web` | see the pull request |

## Verification Proofs
The pull request lists commands and results for its head commit.

Independent reviews (gpt-6.1-terra, xhigh, read-only). All findings are fixed on this branch, but for the first
gap below:

- Round 1, `ac5243dc61`: one P1, the vanishing card above, and six P2. Rows of a reused agent id, agents of a plain
  subagent, a selected agent that lost its place, a Resume that said Sent when the words only reached the composer, a
  script without a path, and full compares of the sidebar's cards while work runs.
- Round 2, `4bcf3bdb26`: two P1, ended work that came back after its line left the window, and work that vanished when its
  turn had been cut short. Three P2, all about a reused agent id: a late end of the earlier call, its task text, its script.
  Each of these fixes has a test that fails without it, but for the script, which has none.

The reviewer then checked the round 2 fixes at `3e9dfda028`. The returning work and the script were closed. The late end and
the task text were not, for two calls of one run, and are fixed after that check, which no reviewer has read. The first gap
below stays open as a P1 for the reviewer. The lane takes it as P2, since it needs a rare order of events, lasts seconds and
loses nothing that is stored.

## Open Gaps
- Work whose turn was cut short can still leave its card for the seconds until its item is stored. That takes a report that
  changed nothing in the live row, or one that came less than 250 ms (`LIVE_WORK_EVERY`) before the end, so that the client
  never saw it. The host would have to say in `thread_live_work` why a task left the list.
- The host refuses `get_turn_item` for a workflow's agent until the fallback in `turn_item.rs` lands (separate Rust lane).
  Until then the drawer shows the snapshot's facts: state, current tool, tokens, tool calls, elapsed time, model and error.
- A thread this client has not opened shows no live work in the sidebar. The host's card would have to say it.
- The script is shown from the item's prompt, which the driver cuts at 4,000 characters.
- A thread of another machine gets no live work (see `2026-12-27-workflow-live-work.md`).
- The bot chat draws no workflow card. Its agents panel lists the work.
- NOT RUN: a live Claude workflow against a real host.
