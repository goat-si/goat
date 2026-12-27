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
- Live work is merged into the running items the timeline already draws. A row stands in the turn that started it, where
  its finished item will stand, so it does not jump when the work ends. A stored end that is newer than the live row wins.
- An engine reports the end of its work before it writes the item, up to 45 s before (`REPORT_GRACE`,
  `crates/goat2-engine-claude/src/engine/workflows.rs:19`). The store keeps work that left the live list as
  `ThreadView.endingWork` (`packages/goat2-client/src/endingWork.ts`) until its item is stored, so a card never vanishes in between. It shows "Finishing" and no Stop.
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

The first independent review (gpt-6.1-terra, xhigh) of `ac5243dc61` found one P1, the vanishing card above, and six P2. All
are fixed on this branch: rows of a reused agent id, agents of a plain subagent, a selected agent that lost its place, a
Resume that said Sent when the words only reached the composer, a script without a path, and full compares of the sidebar's
cards while work runs.

## Open Gaps
- The host refuses `get_turn_item` for a workflow's agent until the fallback in `turn_item.rs` lands (separate Rust lane).
  Until then the drawer shows the snapshot's facts: state, current tool, tokens, tool calls, elapsed time, model and error.
- A thread this client has not opened shows no live work in the sidebar. The host's card would have to say it.
- The script is shown from the item's prompt, which the driver cuts at 4,000 characters.
- A thread of another machine gets no live work (see `2026-12-27-workflow-live-work.md`).
- The bot chat draws no workflow card. Its agents panel lists the work.
- NOT RUN: a live Claude workflow against a real host.
