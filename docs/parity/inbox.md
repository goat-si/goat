# Needs-you inbox parity

This brief covers what GOAT v1 counts as needing the person, how the decision feed is built and listed, the inbox rows, the thread sidebar row, the rail count, the bell and the app badge. The GOAT 2 counterpart is lane F gap G6 and the code-structure SSOT `goat2/docs/structure/71_inbox.md:1-8`. Notification rules (which events alert, default `needs_you`) belong to P5-N (`goat2/docs/lanes/PART5.md:148-157`) and are cited here only where they touch a count.

Pinned v1 commit: `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4`. GOAT 2: `origin/goat2` at `4a5f0e7269d` (contains `1241eeef0a8`). Unprefixed refs resolve in the v1 export; GOAT 2 refs carry `goat2/`, PRD refs `goat2-design/`.

## Owner decisions (2026-11-29)

These settle the open questions below where they overlap; the mapping rows they touch are expectations for GOAT 2 after the owning lane's change, not its current behaviour.

- Archived threads: **keep GOAT 2**. An archived thread's open asks stay in the feed and in the count, because an open ask must never disappear when its thread is archived; docs/structure/71 stays as written. v1 drops them (`apps/server/src/goatclaw/DecisionInbox.ts:597-607`); this is a deliberate difference.

## Rules

1. **R1 — What is listed.** A v1 inbox item is an open `DecisionItem` of source `decision` (a durable agent decision) or `pending_request` (a provider request projected from a thread), plus open approval handoffs. Projected requests are runtime requests of kind `user_input` or one of the five approval kinds (command, file-read, file-change, mcp-elicitation, permission) on a thread that is not deleted; their id is `pending:<threadId>:<requestId>`. The client lists only open items that are a projected request carrying its pending data, or a durable decision from a thread: a threadless decision is never listed. **OBSERVED** — `packages/contracts/src/decisions.ts:9-60`, `packages/contracts/src/decisions.ts:93-102`, `packages/contracts/src/decisions.ts:133-134`, `apps/server/src/goatclaw/DecisionInbox.ts:407-426`, `packages/client-runtime/src/state/decisionInbox.ts:202-211`.

2. **R2 — Who must answer.** Every provider approval is `humanRequired` with profile `owner`; an agent can never approve it for the person. A question is `humanRequired` only when answering it would exceed the caller's dispatch-mode limits, and the feed projects with no limits, so feed questions read `false`. A durable decision is `humanRequired: false` and gated by its `requiredProfile`. **OBSERVED** — `apps/server/src/goatclaw/DecisionInbox.ts:198-218`, `apps/server/src/goatclaw/DecisionInbox.ts:326-363`, `apps/server/src/goatclaw/DecisionInbox.ts:606-607`, `apps/server/src/goatclaw/DecisionInbox.test.ts:385-399`. **INFERRED:** `humanRequired` does not enter the count; the count uses routing (R6, R7).

3. **R3 — How items close.** A pending request reads `open`. Once resolved, an approval reads `answered` even when the person chose Cancel; a question closed with `cancel` reads `withdrawn`; an expired request reads `expired`; anything else reads `withdrawn`. A durable decision expires at its `expiresAt` on the shared scheduler (the recommendation is never chosen), and only the asking thread or the owner may withdraw it; withdrawal is terminal. **OBSERVED** — `apps/server/src/goatclaw/DecisionInbox.ts:365-373`, `apps/server/src/goatclaw/DecisionInbox.ts:220-234`, `apps/server/src/goatclaw/DecisionInbox.ts:857-890`, `apps/server/src/goatclaw/DecisionInboxClosedQuestion.test.ts:16-45`, `apps/server/src/goatclaw/DecisionInbox.test.ts:279-325`.

4. **R4 — Deleted and archived threads drop out.** The feed lists a durable decision only when its thread exists and is neither deleted nor archived; projected requests of archived threads are skipped (the request query already joins only non-deleted threads); an archived thread's approval handoff is not sent either ("has nowhere to go"). On the client, a thread whose detail reads `deleted` contributes nothing. **OBSERVED** — `apps/server/src/goatclaw/DecisionInbox.ts:597-607`, `apps/server/src/goatclaw/DecisionInbox.ts:414`, `apps/server/src/goatclaw/DecisionFeedHandoffs.test.ts:116-130`, `packages/client-runtime/src/state/decisionInbox.ts:480-484`.

5. **R5 — The feed.** There is one feed per environment, for GOAT clients only (an agent caller gets `capability_denied`). It is complete for items on purpose, so counts are never capped; approval handoffs are capped to the newest with `handoffsTotal` saying how many are open. A single worker recomputes it after domain events that can change an open item, its routing or its names, and only while at least one client is subscribed; the last subscriber leaving drops the snapshot. The server sorts newest first. **OBSERVED** — `apps/server/src/goatclaw/DecisionFeed.ts:23-50`, `apps/server/src/goatclaw/DecisionFeed.ts:120-141`, `apps/server/src/goatclaw/DecisionFeed.ts:148-184`, `apps/server/src/goatclaw/DecisionInbox.ts:604-619`, `apps/server/src/goatclaw/decisionOrder.ts:6-14`, `apps/server/src/goatclaw/DecisionFeedHandoffs.test.ts:149-168`.

6. **R6 — Parent-first routing.** An open child item is `routedTo: parent` only while it is not an approval, the parent exists and is neither archived nor deleted, the wake sent to the parent for this item is still queued or running, and the parent may answer (dispatch limits for a question, profile for a decision). Every other open item is the person's. A parent can escalate once; the escalation is recorded on the item. Silence never approves. **OBSERVED** — `apps/server/src/goatclaw/DecisionRouting.ts:83-87`, `apps/server/src/goatclaw/DecisionRouting.ts:211-242`, `packages/contracts/src/decisions.ts:41-49`, `apps/server/src/goatclaw/DecisionRouting.test.ts:92-178`, `apps/server/src/goatclaw/DecisionRouting.test.ts:179-203`.

7. **R7 — Count and total.** The summary has `count` (items the person should act on now) and `total` (everything listed). Only enabled, connected environments count. With a loaded feed, the feed alone decides: each listed item adds to `total`, and to `count` when routed to the person. Open approval handoffs always add to both, even while their environment is away. An environment without a feed (older server) falls back to one per flagged thread shell, skipping approval-only threads already counted by a known handoff. **OBSERVED** — `packages/client-runtime/src/state/decisionInbox.ts:309-315`, `packages/client-runtime/src/state/decisionInbox.ts:330-339`, `packages/client-runtime/src/state/decisionInbox.ts:366-433`, `packages/client-runtime/src/state/decisionInbox.test.ts:90-125`, `packages/client-runtime/src/state/decisionInbox.test.ts:580-667`.

8. **R8 — Thread flags and native subagents.** A thread shell is flagged for approval when its pending runtime request is an approval, and for input only when the question is blocking or the runtime is not working. A Codex-native subagent's approval is the parent shell's pending request; the child shell has none and the child projection has no runtime request. **OBSERVED** — `packages/client-runtime/src/state/models.ts:359-362`, `apps/server/src/orchestration-v2/testkit/fixtures/subagent_v2_approval/codex_output.ts:76-87`.

9. **R9 — Order and skip.** The inbox shows the person's items before parent-routed ones, then oldest first with an id tie-break; items the person skipped move to the end in skip order and are pruned once gone. **OBSERVED** — `packages/client-runtime/src/state/decisionInbox.ts:273-307`, `packages/client-runtime/src/state/decisionInbox.test.ts:43-61`.

10. **R10 — The inbox screen.** v1's Decisions page shows one card at a time and answers in place. The card header has the thread title, "Asked by an agent in <parent>", the environment, the age, and "<n> decisions waiting" (or "<n> loaded so far" while loading); parent-routed items say "<parent> is handling this first. You can still answer.", escalated ones name who handed them over. Skip is disabled under two items; "Go to thread" opens the thread. Loading or load errors never read "All caught up"; the empty state is "All caught up. No pending thread requests on connected environments." **OBSERVED** — `apps/web/src/components/decisions/DecisionInbox.tsx:80-147`, `apps/web/src/components/decisions/DecisionInbox.tsx:211-247`, `apps/web/src/components/decisions/DecisionInbox.tsx:303-317`, `apps/web/src/components/decisions/DecisionInbox.browser.test.tsx:308-332`.

11. **R11 — Sidebar row.** The thread list's first row is hidden when `total` is 0, reads "N decision(s) waiting" when `count` > 0, otherwise "N with agents", and links to the inbox. **OBSERVED** — `apps/web/src/components/decisions/DecisionInboxSidebarRow.tsx:8-36`, `apps/web/src/components/Sidebar.tsx:3131`.

12. **R12 — Rail count.** The rail's Decisions item shows `count` as a badge (hidden at 0, "99+" above 99) and is labelled "Decisions, {count} waiting". **OBSERVED** — `apps/web/src/components/sidebar/DestinationRail.tsx:141-151`, `apps/web/src/components/sidebar/DestinationRail.tsx:359-378`.

13. **R13 — The bell.** v1's sidebar bell is the Activity view toggle. Its number is the Priority section's row count (threads, with a launcher's folded threads counted once), not the decision count. **OBSERVED** — `apps/web/src/components/sidebar/SidebarViewToggles.tsx:43-52`, `apps/web/src/components/sidebar/SidebarViewToggles.tsx:101-135`, `apps/web/src/components/Sidebar.logic.ts:1040-1071`, `apps/web/src/components/Sidebar.logic.ts:1109-1114`.

14. **R14 — App badge.** The dock badge counts delivered desktop notifications not yet cleared ("threads with new notifications"); it is cleared when a window gains focus and forced to 0 while one is focused. It is not the decision count. **OBSERVED** — `apps/web/src/components/ThreadNotificationCoordinator.tsx:95-133`, `apps/desktop/src/ipc/methods/notificationBadge.ts:20-42`, `apps/desktop/src/ipc/methods/notificationBadge.ts:44-70`.

15. **R15 — Bot needs-you is a separate list.** A bot task's needs-you kinds are question, approval, sign_in and usage_limit, carried on the task observation rather than the decision feed; the bot's rail item has its own waiting count. **OBSERVED** — `packages/contracts/src/channelWorkerObservation.ts:44-75`, `apps/web/src/components/sidebar/DestinationRail.tsx:276`. Sign-in and usage-limit rows are not decision items in v1 (`goat2/docs/structure/71_inbox.md:20-22`).

16. **R16 — Restart.** Codex and Claude requests do not survive a restart; startup recovery marks each pending request `expired` and not resumable, so it leaves the inbox as `expired`. **OBSERVED** — `apps/server/src/orchestration-v2/ProviderRuntimeRecoveryService.ts:361-377`, `apps/server/src/orchestration-v2/Adapters/CodexCapabilities.ts:9`, `apps/server/src/goatclaw/DecisionInbox.ts:371-372`.

## Existing v1 tests and fixtures

- Counting, routing and order: `packages/client-runtime/src/state/decisionInbox.test.ts:43-61`, `packages/client-runtime/src/state/decisionInbox.test.ts:90-125`, `packages/client-runtime/src/state/decisionInbox.test.ts:580-667`; server routing `apps/server/src/goatclaw/DecisionRouting.test.ts:92-203`.
- Projection and status: `apps/server/src/goatclaw/DecisionInbox.test.ts:175-207` (create, get, answer once), `apps/server/src/goatclaw/DecisionInbox.test.ts:385-399` (approvals human-only), `apps/server/src/goatclaw/DecisionInboxClosedQuestion.test.ts:16-45`; feed and handoffs `apps/server/src/goatclaw/DecisionFeedHandoffs.test.ts:105-168`.
- Screen: `apps/web/src/components/decisions/DecisionInbox.browser.test.tsx:308-332`.
- Recorded Codex sessions with a human step, registered in the orchestrator fixtures: command approval `apps/server/src/orchestration-v2/testkit/fixtures/tool_call_read_only_on_request/input.ts:3-10` with `apps/server/src/orchestration-v2/testkit/fixtures/tool_call_read_only_on_request/codex_transcript.ndjson:49-51` (registered at `apps/server/src/orchestration-v2/testkit/fixtures/index.ts:727-741`, model gpt-6-sol, read-only on-request policy); plan question `apps/server/src/orchestration-v2/testkit/fixtures/plan_questions/input.ts:3-17` with `apps/server/src/orchestration-v2/testkit/fixtures/plan_questions/codex_transcript.ndjson:27-28` (`apps/server/src/orchestration-v2/testkit/fixtures/index.ts:1459`); native subagent approval `apps/server/src/orchestration-v2/testkit/fixtures/subagent_v2_approval/input.ts:10-20` (`apps/server/src/orchestration-v2/testkit/fixtures/index.ts:896`). The fixture steps `approve_next_runtime_request` and `answer_next_user_input_request` (with an optional shell snapshot while pending) are defined at `apps/server/src/orchestration-v2/testkit/fixtures/shared.ts:240-252` and expanded at `apps/server/src/orchestration-v2/testkit/fixtures/shared.ts:700-723`.

## GOAT 2 mapping

**OBSERVED** GOAT 2 shape: the store folds each thread's open requests into the card as `openAsks` (every open request except `resend` and `usage_limit`) and `openResends` (open `resend` holds, absent when 0), and sets status `needs_you` while any request is open (`goat2/crates/goat2-contracts/src/card.rs:342-346`, `goat2/crates/goat2-contracts/src/card.rs:361-366`, `goat2/crates/goat2-thread-store/src/fold.rs:433-457`, `goat2/crates/goat2-thread-store/src/fold.rs:459-496`, `goat2/crates/goat2-thread-store/tests/inbox.rs:58-75`). The host has no inbox feed yet (`goat2/docs/structure/71_inbox.md:104`). The web client rebuilds v1's feed itself: it watches every waiting thread (oldest first, up to 200), turns their open requests into v1 feed items and runs v1's lifted `createDecisionInboxAtoms` over them (`goat2/apps/web/src/inbox/InboxBridge.tsx:15-33`, `goat2/apps/web/src/v1/seam/goat2/inbox/feed.ts:74-96`, `goat2/apps/web/src/v1/seam/state/decisionInbox.ts:87-101`).

| v1 rule | GOAT 2 behaviour | status |
|---|---|---|
| R1 sources | Request kinds approval, question, signin, resend, decision, secret, usage_limit (`goat2/crates/goat2-contracts/src/card.rs:103-123`); engine approvals and questions open as `request.opened` with the waiting item first (`goat2/crates/goat2-host/src/core/actor.rs:1548-1613`); agent questions and decisions through `goat_ask` (`goat2/crates/goat2-host/src/mcp/registry.json:453-470`). The client lists every open request of a waiting thread except usage limits (`goat2/apps/web/src/v1/seam/goat2/inbox/feed.ts:15-19`). | same for approvals, questions and decisions. Deliberate difference: sign-in, secret and resend are listed and counted (`goat2-design/prd-src/decisions.md:89`, `goat2/docs/structure/71_inbox.md:136-141`). Approval handoffs: no GOAT 2 kind, not applicable. |
| R2 who must answer | Every client feed item is marked `humanRequired`, profile `person`, routed to the person (`goat2/apps/web/src/v1/seam/goat2/inbox/feed.ts:24-44`); `resolve_request` checks only that the outcome fits the kind (`goat2/crates/goat2-host/src/core/actor.rs:2303-2345`). | not yet implemented: the dispatch-limit rule for questions (`goat2/docs/structure/71_inbox.md:110`). No count effect today. |
| R3 closing | Only open items are kept. Engine-closed and run-ended requests are written `cancel` with a reason text (`goat2/crates/goat2-host/src/core/actor.rs:1649-1659`, `goat2/crates/goat2-host/src/core/actor.rs:2099-2109`); nothing writes `expired` yet. | same for the open list (the item leaves). Not yet implemented: history (`goat2/docs/structure/71_inbox.md:109`) and expiry (`goat2/docs/structure/71_inbox.md:108`). When history lands, these `cancel` closes must read `withdrawn` / `expired` as in v1. |
| R4 archived / deleted | Archived threads stay listed and counted (`goat2/apps/web/src/inbox/InboxBridge.tsx:1-3`, `goat2/apps/web/e2e/boards.spec.ts:991-1002`); a deleted card reads `deleted` and contributes nothing (`goat2/apps/web/src/v1/seam/state/decisionInbox.ts:72-80`). | deleted: same. Archived: deliberate difference in the PRD (`goat2-design/prd-src/ux.md:146`) and structure (`goat2/docs/structure/71_inbox.md:91`), both written as if v1 kept them; v1 drops them (R4). Open question 1. |
| R5 feed | Client-built from cards and watched thread logs; a waiting thread not yet loaded counts `openAsks + openResends` (at least one) as placeholders (`goat2/apps/web/src/v1/seam/goat2/inbox/feed.ts:83-92`). | not yet implemented on the host (I-1). **INFERRED:** past 200 waiting threads the client feed, and so the rail count, misses the rest. |
| R6 parent-first | Not carried: every item is routed to the person (`goat2/apps/web/src/v1/seam/goat2/inbox/feed.ts:41`, `goat2/apps/web/src/requests/needsYouCount.ts:7-9`). | not yet implemented; owner kept v1 (`goat2/docs/structure/71_inbox.md:132-135`, I-9). |
| R7 count / total | Rail and sidebar row use v1's summary over the client feed (`goat2/apps/web/src/App.tsx:72`, `goat2/apps/web/src/App.tsx:156-160`). The bell sums `openAsks + openResends` over all cards, one for a waiting card without counts, none for a usage limit (`goat2/apps/web/src/threads/ThreadMode.tsx:80`, `goat2/apps/web/src/requests/needsYouCount.ts:13-23`). | same rule, per request and person-only. **INFERRED:** two sources can disagree: the bell counts threads past the watch limit and cards with no loaded request line (the demo case at `goat2/apps/web/e2e/boards.spec.ts:955-956`); the rail counts only while connected. |
| R8 thread flags | A card is `needs_you` with any open request, summarised by the newest one (`goat2/crates/goat2-thread-store/src/fold.rs:436-446`). `RequestOpened` has no blocking field (`goat2/crates/goat2-contracts/src/log.rs:477-546`). Codex declares that approvals can come from subagents (`goat2/crates/goat2-engine-codex/src/capabilities.rs:90`). | partly same. Not yet decided: v1's exemption for a non-blocking question while the run works (open question 4); native subagent approval placement unverified. |
| R9 order | v1 `orderDecisionQueue` with no skips (`goat2/apps/web/src/v1/seam/goat2/inbox/InboxScreen.tsx:85-87`). | same order; skip not applicable (deliberate, see R10). |
| R10 screen | A list of rows (title, age, "Asked by an agent in", kind and summary, parent and escalation notes); a row opens its thread with the needs-you dock; no answer controls; v1 loading and empty copy (`goat2/apps/web/src/v1/seam/goat2/inbox/InboxScreen.tsx:54-112`, `goat2/apps/web/e2e/boards.spec.ts:952-989`). | deliberate difference: list only, answers in the composer dock (`goat2-design/prd-src/decisions.md:88`, `goat2/docs/structure/71_inbox.md:7-8`). The v1 load-error block has no GOAT 2 source (error atom always null). |
| R11 sidebar row | v1's component is lifted (`goat2/apps/web/src/v1/components/decisions/DecisionInboxSidebarRow.tsx:8-36`) but not mounted: GOAT 2 lists decisions only in the rail Inbox (`goat2/apps/web/src/v1/seam/goat2/inbox/InboxScreen.tsx:9-10`). | deliberate difference (owner 2026-11-29, recorded in the lane F source comment); the rail count is v1's summary count. |
| R12 rail | "Inbox, N waiting on you" with a black badge showing the raw number (`goat2/apps/web/src/App.tsx:156-160`, `goat2/apps/web/src/paper/parts/2R-1.tsx:210-218`). | same count; label and look follow the Paper rail. No "99+" cap (open question 3). |
| R13 bell | The thread sidebar bell shows the needs-you count, labelled "N waiting on you" (`goat2/apps/web/src/v1/seam/goat2/ThreadSidebarTopBar.tsx:135-154`); the bot-mode bell is planned with no count (`goat2/apps/web/src/App.tsx:121`). | deliberate difference recorded only in provenance (owner 2026-11-29, `goat2/docs/PROVENANCE.md:625`): v1's bell counts Priority rows. Open question 2. |
| R14 app badge | No badge outside lifted v1 code. | not yet implemented (P5-N). |
| R15 bot needs-you | `usage_limit` is a request kind kept out of every count (`goat2/crates/goat2-contracts/src/card.rs:116-121`, `goat2/crates/goat2-thread-store/src/fold.rs:484-488`); bot faces count with the same card rule (`goat2/apps/web/src/App.tsx:43`). | same for usage limits; sign-in is a counted inbox row (deliberate, O-3). |
| R16 restart | Run-bound requests close as `cancel` with a restart reason before the run settles; runless asks survive (`goat2/crates/goat2-thread-store/src/store.rs:620-641`, `goat2/docs/structure/70_needs_you_dock.md:66-67`). | same for the open list; the outcome name differs (`cancel` against v1 `expired`), which matters only once history exists. |

GOAT 2 has one count with no v1 counterpart: `openResends`, a run settled `unknown` that waits for the person's resend or drop. It is listed and counted in the bell, rail and inbox but kept out of `openAsks` (`goat2/docs/structure/71_inbox.md:136-138`, `goat2/apps/web/src/requests/needsYouCount.ts:13-16`, `goat2/apps/web/src/v1/seam/goat2/inbox/feed.ts:87-91`).

## Parity scenarios

**Update 2026-11-29:** H1, H2 (a `resolve` step that waits for its request, and a per-thread runtime mode through the `start` step) and H3 (the three kinds below, with a card subscription) landed in the parity crate; inbox_approval_counted_then_answered then ran against a real goat2-host and hit a host defect (its status line). H4 is open. Otherwise the traces are **INFERRED** projections, not executed replays. They need three trace kinds the vocabulary (`goat2/docs/parity/README.md:50-60`) does not have yet:

| Kind | Fields | v1 evidence | GOAT 2 evidence |
|---|---|---|---|
| request.opened | thread, request, kind | `runtime-request.updated` pending after its waiting turn item | log `request.opened` |
| request.resolved | thread, request, outcome | `runtime-request.updated` resolved / expired / cancelled, mapped as R3 | log `request.resolved` |
| needs.count | thread, asks, resends | shell snapshot flags while pending (R8); `feedSnapshot` items for the thread | card `openAsks` / `openResends` from `subscribe_cards` |

Harness work shared by several scenarios:

- **H1** The fake Codex must match a recorded reply to a server request (an `expect_outbound` with an id and no method) against the host's reply with the same id, compare its `result`, then emit the frames recorded after it. Today the host's reply is dropped (`goat2/crates/goat2-parity/src/fake_codex.rs:374-378`) and the frames after it stay attached to an exchange that never matches, so the turn never finishes.
- **H2** Scenario steps `resolve {thread, request, outcome, answers?}` and an await `request_open {request}`, mapped to `ClientFrame::ResolveRequest` (`goat2/crates/goat2-parity/src/scenario.rs:90-160`, `goat2/crates/goat2-parity/src/goat2_runner.rs:59-130`, `goat2/crates/goat2-contracts/src/subscribe.rs:469-483`), plus a per-scenario runtime mode: the runner always starts threads `FullAccess` (`goat2/crates/goat2-parity/src/goat2_runner.rs:94`).
- **H3** The three trace kinds in the GOAT 2 mapping, with a card subscription (the raw `subscribe_cards` frame is at `goat2/crates/goat2-parity/src/part1_demo.rs:334`).
- **H4** The v1 runner maps `resolve` to the fixture's approve / answer steps with a shell snapshot while pending, and emits `request.*` from `runtime-request.updated` in its trace builder (`goat2/crates/goat2-parity/v1-runner/traceFromV1.ts:46-70`).

### inbox_approval_counted_then_answered
- Source: v1 recording `apps/server/src/orchestration-v2/testkit/fixtures/tool_call_read_only_on_request/codex_transcript.ndjson:49-51` with `apps/server/src/orchestration-v2/testkit/fixtures/tool_call_read_only_on_request/input.ts:3-10`; GOAT 2's own engine test on a Codex 0.167.0 recording `goat2/crates/goat2-engine-codex/tests/engine.rs:373-435`.
- Drives: a user turn asks Codex to write a file; Codex asks a command approval; the person accepts; the turn completes.
- Expectation: `run.started {thread:T, run:r1}` → `request.opened {thread:T, request:q1, kind:approval}` → `needs.count {thread:T, asks:1, resends:0}` → `request.resolved {thread:T, request:q1, outcome:accept}` → `needs.count {thread:T, asks:0, resends:0}` → `run.finished {thread:T, run:r1, status:done}`. v1 also: the feed item is routed to the person and human-only (R2, R6).
- GOAT 2 headless: **blocked on a goat2-host defect** (observed 2026-11-29 on goat2 1241eeef0a8, every fresh run): when Codex asks the approval, the host appends the engine's waiting approval item as `item.completed` before `request.opened` (`goat2/crates/goat2-host/src/core/actor.rs:1580-1594`), the Codex engine builds that item with status `waiting` (`goat2/crates/goat2-engine-codex/src/approvals.rs:599`), and the store refuses an unfinished item in `item.completed` (`goat2/crates/goat2-thread-store/src/store.rs:394-409`, `goat2/crates/goat2-thread-store/src/store.rs:2020`). The append fails, the host fences the thread and stops the engine, and no `request.opened` is written. The same path builds a question's waiting item, so engine questions are expected to fail the same way (INFERRED). The scenario is committed with targets.goat2 pending and that reason.
- v1: **needs-harness-work** (H4); the fixture already runs in v1's orchestrator suite.

### inbox_question_counted_then_answered
- Source: `apps/server/src/orchestration-v2/testkit/fixtures/plan_questions/input.ts:3-17` with `apps/server/src/orchestration-v2/testkit/fixtures/plan_questions/codex_transcript.ndjson:27-28`.
- Drives: a plan-mode turn; Codex asks one question; the person answers "Strict schemas (Recommended)".
- Expectation: `request.opened {kind:question}` → `needs.count {asks:1}` → `request.resolved {outcome:answered}` → `needs.count {asks:0}` → `run.finished {status:done}`; the fake checks the answers payload against the recording.
- GOAT 2 headless: **blocked** on a plan interaction mode: GOAT 2 always sends collaboration mode `default` (`goat2/crates/goat2-engine-codex/src/runtime.rs:105-111`) and `start_thread` has no field for it. A non-plan alternative is an agent `goat_ask` question (see inbox_agent_decision_listed).
- v1: **needs-harness-work** (H4).

### inbox_restart_expires_engine_request
- Source: the approval recording cut after the approval request (line 49) plus a `runtime_exit`; v1 recovery `apps/server/src/orchestration-v2/ProviderRuntimeRecoveryService.ts:361-377`; GOAT 2 settlement `goat2/crates/goat2-thread-store/src/store.rs:620-641`.
- Drives: the approval opens; the host crashes and restarts.
- Expectation: `request.opened {kind:approval}` → `needs.count {asks:1}` → `host.restarted` → `request.resolved` → `needs.count {asks:0}`. v1 outcome `expired` and run `cancelled` with `server_restart`; GOAT 2 outcome `cancel` and run `interrupted` (the restart difference already accepted, `goat2/docs/parity/README.md:68`). Compare "left the inbox", not the outcome name.
- GOAT 2 headless: **needs-harness-work** (H2 await, H3; H1 not needed). The crash-and-restart driver exists (`goat2/crates/goat2-parity/src/goat2_runner.rs:648-666`).
- v1: **needs-harness-work** (H4 plus the fixture's restart step).

### inbox_resend_listed_and_counted
- Source: GOAT 2 only. `goat2/crates/goat2-thread-store/tests/inbox.rs:58-75`, `goat2/crates/goat2-thread-store/tests/start_failure.rs:47`, `goat2/crates/goat2-host/tests/core_behaviour.rs:5761`.
- Drives: a turn whose engine start is declined before Codex accepts it, so the run settles `unknown`; then the person resends (and, in a variant, drops).
- Expectation: `request.opened {kind:resend}` → `needs.count {asks:0, resends:1}` → `request.resolved {outcome:resend}` → `run.started` carrying the same input → `needs.count {resends:0}`; the drop variant ends with `resends:0` and no new run.
- GOAT 2 headless: **needs-harness-work**: a recorded error reply to `turn/start` for the fake, plus H2 and H3.
- v1: not applicable (deliberate difference O-2, `goat2-design/prd-src/decisions.md:89`).

### inbox_agent_decision_listed
- Source: v1 `apps/server/src/goatclaw/DecisionInbox.test.ts:175-207` and `apps/server/src/goatclaw/DecisionRouting.test.ts:162-178`; GOAT 2 `goat_ask` (`goat2/crates/goat2-host/src/mcp/registry.json:453-470`, `goat2/crates/goat2-host/src/api.rs:218`).
- Drives: a thread's agent asks a two-option decision; the person picks one.
- Expectation: `request.opened {kind:decision}` → `needs.count {asks:1}` → `request.resolved {outcome:decided}` → `needs.count {asks:0}`. v1 reads `answered`, routed to the person because no parent was told.
- GOAT 2 headless: **needs-harness-work**: a `goat_mcp_call` record for the agent's call (demo-only today, `goat2/crates/goat2-parity/src/transcript.rs:34-37`), plus H2 and H3.
- v1: **needs-harness-work**: the decision inbox is outside the orchestrator scenario driver, so the runner needs the decision test fixture used by the test above.

### inbox_parent_first_child_question
- Source: `packages/client-runtime/src/state/decisionInbox.test.ts:580-667`, `apps/server/src/goatclaw/DecisionRouting.test.ts:179-203`.
- Drives: a child asks a question while the parent's wake for it runs; then the parent's run ends without answering.
- Expectation: listed with "<parent> is handling this first", `count` 1 of `total` 2; after the parent's run ends, routed to the person and counted.
- GOAT 2 headless: **blocked** on per-item routing from the host (I-9).
- v1: **needs-harness-work** (multi-thread MCP driver plus the decision feed).

### inbox_archived_thread_request
- Source: v1 `apps/server/src/goatclaw/DecisionFeedHandoffs.test.ts:105-147` and `apps/server/src/goatclaw/DecisionInbox.ts:597-607`; GOAT 2 `goat2/apps/web/e2e/boards.spec.ts:991-1002`.
- Drives: a thread with an open question is archived.
- Expectation: v1 drops the item and the count; GOAT 2 keeps both (owner decision 2026-11-29: keep GOAT 2, a deliberate difference, so the GOAT 2 target carries its own expectation).
- Status: **needs-harness-work**: the archive step exists now (side-chat scenarios); the GOAT 2 side still needs H3 and the engine-request fix that blocks `inbox_approval_counted_then_answered`.

### inbox_closed_question_withdrawn
- Source: `apps/server/src/goatclaw/DecisionInboxClosedQuestion.test.ts:16-45`.
- Expectation: a question closed with Cancel reads `withdrawn`; an approval cancelled by the person reads `answered`.
- GOAT 2 headless: **blocked** on inbox history (I-6); the open list part is covered by the first two scenarios.
- v1: source-only unit test on seeded rows.

### inbox_subagent_approval_on_parent
- Source: `apps/server/src/orchestration-v2/testkit/fixtures/subagent_v2_approval/input.ts:10-20`, `apps/server/src/orchestration-v2/testkit/fixtures/subagent_v2_approval/codex_output.ts:76-87`.
- Expectation: one inbox item, on the parent thread; the child thread has no request.
- GOAT 2 headless: **needs-harness-work** (H1–H3) and a check of where GOAT 2 files a native subagent's approval (Part 3 agents lane).
- v1: **needs-harness-work** (H4).

### inbox_counts_ui
- Source: v1 `apps/web/src/components/decisions/DecisionInbox.browser.test.tsx:308-332`; GOAT 2 `goat2/apps/web/e2e/boards.spec.ts:952-989`.
- Expectation: one count per request across rail, sidebar row and list; a row opens its thread, and answering there lowers every count.
- Status: outside the goat2-parity runner (browser level); covered by lane F's Playwright suite.

## Open questions

1. **Settled 2026-11-29, see Owner decisions.** **Archived threads.** v1 drops an archived thread's items from the feed and the count (R4). The PRD inbox rules and docs/structure/71 keep them and present that as v1 behaviour. Is keeping them a deliberate difference, or should GOAT 2 follow v1?
2. **Bell number.** v1's bell counts Priority rows (R13). GOAT 2's bell shows the needs-you count, recorded only in provenance. Should this go into the decisions table?
3. **Rail cap.** v1 shows "99+" above 99; GOAT 2 shows the raw number. Follow v1?
4. **Non-blocking questions.** v1 does not flag a non-blocking question while the run works (R8). GOAT 2 requests have no such field. Is the difference intended?
5. **Plan mode** for the question scenario: is a plan interaction mode planned for `start_thread`, or should the question scenario use `goat_ask`?
6. **Count sources.** Until a host feed exists, the bell (cards) and the rail (client feed) can disagree past 200 waiting threads or while disconnected. Accept as interim?
7. `docs/parity/README.md` does not list this file yet; the brief allowed one file, so that index entry is left for the lane.


