# Side chat parity (P3-T wp5b)

This brief covers the side chat: a hidden thread beside a main thread that answers questions about it without adding to the main thread's history. It covers how a side chat starts (v1 client fork or create, GOAT 2 `start_thread {sideChatOf}`), what it inherits, the `/side` command and the mod+/ binding, how many starts a parent can have in flight, the archived-parent refusal and archive cascade, and the parent-context note every side prompt carries. It started as a source reading. side_chat_create_guards and side_chat_archive_cascade now run against a real goat2-host through the lane's goat2 target (status lines below); the other scenarios have not been executed.

Pinned v1 commit: `916b5ccc1b2b6d4ecd991ab1573172bab8fb1cc4` (read-only export of that commit). GOAT 2: origin/goat2 at 4a5f0e7269d (descendant of 1241eeef0a8). PRD: goat2-design main e2b1da1 (side chat lines unchanged since 77a8776). Lane rules: `goat2/docs/lanes/PART3.md:85-94`, `goat2/docs/lanes/PART5.md:159-161`.

The PRD changed on 2026-11-29: side chats become right-panel tabs named Side 1, Side 2, several per parent, with no header row and no fork display (`goat2-design/prd-src/decisions.md:115-117`, `goat2-design/prd-src/part3/side-chat.md:37-43`). That page replaces the earlier "one side chat per parent, parent status in the header" rule (`goat2-design/prd-src/part3/sidebar.md:184-188`). The GOAT 2 code on goat2 still implements the earlier v1-shaped rule; the mapping marks each affected row.

## Owner decisions (2026-11-29)

These settle the open questions below where they overlap; the mapping rows they touch are expectations for GOAT 2 after the owning lane's change, not its current behaviour.

- Side-chat note on steers: **keep GOAT 2** (the note goes on turn starts and steers).
- Parent block: **follow v1**. Include an answer still streaming, marked as still writing (P3-T to change).

## Rules

### R1. Relation and visibility

A side chat is an ordinary thread whose optional `sideChatOf` names its main thread; `isSideChatThread` is just `sideChatOf != null`. Side chats are kept out of the user's thread list, the default MCP thread list, agent awareness and the thread management list, like subagents. **OBSERVED** — `packages/contracts/src/orchestrationV2.ts:384-398`, `packages/contracts/src/orchestrationV2.ts:447`, `apps/server/src/orchestration-v2/ProjectionShellThreadRows.ts:370`, `apps/server/src/mcp/threadListView.ts:90-92`, `apps/server/src/orchestration-v2/ProjectionAwareness.ts:24-25`, `apps/server/src/orchestration-v2/ThreadManagementService.ts:935-940`, `apps/server/src/orchestration-v2/ProjectionAwareness.test.ts:62-88`.

### R2. A side chat is not a child

A side chat created empty has no lineage parent (`parentThreadId: null`); one made by fork has lineage `fork` to its source. Neither is a subagent, so no task or child event exists on the main thread. The relay's subagent-wait walk does follow `sideChatOf` up to the main thread. **OBSERVED** — `apps/server/src/orchestration-v2/Orchestrator.ts:2426-2435`, `apps/server/src/orchestration-v2/ThreadForkService.ts:123-128`, `apps/server/src/relay/SubagentWaits.ts:51-58`.

### R3. How v1 starts a side chat: fork first, else create with copied settings

The side chat tab picks the path on the client. If the main thread has a latest run, it forks the main thread's latest stable run as a side chat (`thread.fork` with `sideChat: true`). On success it is done; an interrupted command stops; any other fork failure falls through to an empty `thread.create` with `sideChatOf`, copying the main thread's model selection, runtime mode, branch and worktree path, with interaction mode `default`. Both paths use the title "Side chat: <main title>". **OBSERVED** — `apps/web/src/components/sideChat/SideChatSurface.tsx:76-114`, `packages/client-runtime/src/operations/commands.ts:1016-1030`, `packages/client-runtime/src/operations/commandInputs.ts:18-23`, `apps/server/src/orchestration-v2/Orchestrator.ts:3957-3973`.

### R4. Fork rules around side chats

A fork copies the source thread except its launcher and its own `sideChatOf`; it becomes a side chat only when asked. A side chat cannot get its own workspace, an ordinary fork of a side chat is not a side chat, a worktree fork of a side chat is refused (`side_chat`), and the web offers no fork for a side chat. A side chat used as a fork source contributes no inherited history. **OBSERVED** — `apps/server/src/orchestration-v2/ThreadForkService.ts:87-128`, `apps/server/src/orchestration-v2/ThreadForkService.test.ts:299-316`, `apps/server/src/orchestration-v2/ThreadForkService.test.ts:356-360`, `apps/server/src/orchestration-v2/goat/ThreadForkWorkspace.ts:213-215`, `packages/client-runtime/src/state/threadWorkflows.ts:296`, `apps/server/src/orchestration-v2/ForkHistoryReader.ts:129-130`.

### R5. The v1 server does not guard side chat creation

`thread.create` checks only that the thread id is unused; it copies `sideChatOf` without checking that the main thread exists, is not itself a side chat, or is not archived. Depth 1 is enforced only in the client: `canOpenSideChat` is false for a side chat, so its composer offers no `/side` and no tab. **OBSERVED** (client) — `apps/web/src/components/sideChat/sideChat.logic.ts:45-49`, `apps/web/src/components/ChatView.tsx:919-920`, `apps/web/src/components/sideChat/sideChat.logic.test.ts:82-86`. **OBSERVED** (server, v1 run of side_chat_create_guards on 2026-11-29 through the client command path): the server creates a side chat of a side chat, of a thread that never existed and of an archived main thread — `apps/server/src/orchestration-v2/Orchestrator.ts:2384-2445`.

### R6. One shown side chat and one start in flight per tab

The tab shows the main thread's newest live side chat (same environment, not archived, not deleted), preferring one explicitly selected. While a start runs, a ref blocks a second start, and a started thread id holds until its shell arrives; the tab starts only when it shows none, holds no start and shows no error. v1 keeps the right panel mounted through its close animation, so this state survives a quick close and reopen. The comment on `findSideChatThread` says older live side chats exist only when another client started one at the same moment. **OBSERVED** — `apps/web/src/components/sideChat/sideChat.logic.ts:10-32`, `apps/web/src/components/sideChat/SideChatSurface.tsx:71-74`, `apps/web/src/components/sideChat/SideChatSurface.tsx:115-127`, `apps/web/src/components/sideChat/sideChatStore.ts:4-23`, `apps/web/src/components/ChatView.tsx:996-1007`, `apps/web/src/components/sideChat/sideChat.logic.test.ts:48-80`. **INFERRED:** the guard is per mounted tab; nothing on the server stops two clients from creating two side chats for one parent (R5).

### R7. Start over deletes

"Start a new side chat" deletes the current side chat (`thread.delete`) and lets the tab start again; a failure shows "Could not clear the side chat." **OBSERVED** — `apps/web/src/components/sideChat/SideChatSurface.tsx:151-161`.

### R8. Parsing /side

`/side` matches case-insensitively at the start of the trimmed text, followed by whitespace and the question or nothing. A bare `/side` yields an empty prompt (open the tab without asking); `/sidebar` and prose that mentions `/side` do not match. The composer's command menu inserts "/side " and leaves the cursor for the question. **OBSERVED** — `packages/client-runtime/src/state/unsentQuestionAnswers.ts:6-11`, `apps/web/src/components/sideChat/sideChat.logic.test.ts:17-35`, `apps/web/src/components/chat/ChatComposer.tsx:1894-1900`.

### R9. /side from the composer, an open question and the inbox

In a thread that offers a side chat and with no images, files, terminal contexts, annotations, review comments or thread contexts, a `/side` message never reaches the provider: the prompt is stored per main thread, the side chat tab opens, and the draft is cleared. Typed as the answer to an open question, `/side` opens the side chat, clears the answer and leaves the question pending; with attachments or context, or where no side chat is available, the text stays a literal answer. The Decisions inbox follows the same rule and navigates to the thread. **OBSERVED** — `apps/web/src/components/chat/useComposerSend.ts:345-355`, `apps/web/src/components/chat/useComposerSend.ts:800-819`, `apps/web/src/components/sideChat/sideChatFromComposer.ts:7-67`, `packages/client-runtime/src/state/unsentQuestionAnswers.ts:13-25`, `apps/web/src/components/chat/composerSubmission.test.ts:243-260`, `apps/web/src/components/decisions/DecisionUserInputForm.sideChat.browser.test.tsx:53-80`, `apps/web/src/components/decisions/DecisionInbox.tsx:292-298`.

### R10. The pending question is asked once

When the side chat exists, the tab takes the stored prompt once and starts a turn on the side chat with the main thread's runtime mode and interaction mode `default`; a failure shows in the tab. **OBSERVED** — `apps/web/src/components/sideChat/SideChatSurface.tsx:129-149`.

### R11. Send, not Stop, for a local /side draft

While the thread runs, the composer shows Send instead of Stop when its text is a local `/side` command, because sending it opens the side chat and never touches the running turn. **OBSERVED** — `apps/web/src/components/chat/ChatComposer.tsx:3776-3785`, `apps/web/src/components/chat/composerSideChatPresentation.ts:13-46`.

### R12. mod+/ toggles the side chat

The default binding `mod+/` runs `sideChat.toggle` when no terminal has focus; the handler ignores key repeat and does nothing in a thread without a side chat (a side chat itself). The side chat is one singleton right-panel surface per thread, rendered only for a thread that can open one. **OBSERVED** — `packages/shared/src/keybindings.ts:180`, `packages/contracts/src/keybindings.ts:75`, `apps/web/src/components/ChatView.tsx:919-929`, `apps/web/src/components/ChatView.tsx:2789-2792`, `apps/web/src/rightPanelStore.ts:88-89`, `apps/web/src/rightPanelStore.ts:230-231`, `apps/web/src/components/ChatView.tsx:3235-3243`.

### R13. The side-chat note on every side turn

Each side-chat turn start is prefixed with a fixed `<side_chat>` boundary (reference only, answer briefly, no workspace changes unless asked, no threads or delegation) followed by a `<parent_thread>` block read live from the main thread. Text starting with `/` after leading whitespace gets no note, so provider slash commands stay first. A failed parent read still sends the boundary with a block saying the state could not be read. **OBSERVED** — `apps/server/src/orchestration-v2/SideChatNote.ts:19-77`, `apps/server/src/orchestration-v2/ProviderTurnStartService.ts:793-805`, `apps/server/src/orchestration-v2/SideChatNote.test.ts:16-34`. **INFERRED** (from absence: the note is built only in the turn-start service) — a steer into a running side-chat turn carries no note, and the stored message keeps the typed text.

### R14. What the parent block contains

Title; a status line (pending question or approval first, then run status, stop requested, failure reason); goal; branch and checkout; the latest active or draft plan (proposed plan text, or a task list of at most 20 steps); and up to the 12 newest user and assistant messages, newest kept first within a 9,000-character budget and 1,200 per message, system and blank messages dropped. A message still streaming is included and marked "(still writing)". **OBSERVED** — `apps/server/src/orchestration-v2/SideChatParentContext.ts:8-136`, `apps/server/src/orchestration-v2/SideChatParentContext.test.ts:42-117`.

### R15. Fork-only context plumbing

Because a v1 side chat is usually a fork, v1 carries manual-context handoffs for it: a handoff deferred by a slash-command turn reaches the next turn, a fresh-context turn retires old handoffs only when unscheduled, and a side chat resume without native resume continues as a prompted turn. **OBSERVED** — `apps/server/src/orchestration-v2/SideChatHandoffSelection.ts:25-52`, `apps/server/src/orchestration-v2/SideChatDeferredCommand.test.ts:8-56`, `apps/server/src/orchestration-v2/SideChatFreshHandoff.test.ts:14-40`, `apps/server/src/orchestration-v2/goat/ResumePendingContext.ts:8-12`, `apps/server/src/orchestration-v2/ProviderTurnStartService.resume.test.ts:120-140`.

### R16. Archive touches one thread

`thread.archive` sets `archivedAt` on the target thread only and cancels that thread's queued and preparing runs; archiving an already archived thread is refused ("is already archived"). Nothing archives a main thread's side chats with it. **OBSERVED** — `apps/server/src/orchestration-v2/Orchestrator.ts:2690-2696`, `apps/server/src/orchestration-v2/Orchestrator.ts:3050-3062`, `apps/server/src/orchestration-v2/Orchestrator.ts:3607-3642`. **OBSERVED** (v1 runs of side_chat_archive_cascade and side_chat_create_guards on 2026-11-29): archiving the main thread leaves its side chats as they were, unarchiving a side chat that was never archived is refused ("is not archived", `apps/server/src/orchestration-v2/Orchestrator.ts:2702-2708`), and a new side chat starts under an archived main thread.

### R17. No generated title

Title generation and regeneration skip side chats. **OBSERVED** — `apps/server/src/orchestration-v2/threadTitleGenerationEffect.ts:24-34`, `apps/server/src/orchestration-v2/ThreadTitleRegenerationService.ts:128-132`.

### R18. Header and parent status

The tab header reads "Side chat of <main title>" with a tooltip, a main-thread status (Needs approval, Needs input, Starting, Working, Goal paused, Interrupted, Failed, Idle), "Start a new side chat" and "Open as a full thread". **OBSERVED** — `apps/web/src/components/sideChat/sideChat.logic.ts:51-80`, `apps/web/src/components/sideChat/SideChatSurface.tsx:163-226`, `apps/web/src/components/sideChat/sideChat.logic.test.ts:89-142`.

## Existing v1 tests and fixtures

- Server unit tests: `apps/server/src/orchestration-v2/SideChatNote.test.ts:16-34` (note and slash rule), `apps/server/src/orchestration-v2/SideChatParentContext.test.ts:42-117` (parent block), `apps/server/src/orchestration-v2/ThreadForkService.test.ts:299-316` (fork as side chat), `apps/server/src/orchestration-v2/ProjectionAwareness.test.ts:62-88` (hidden from awareness), `apps/server/src/orchestration-v2/SideChatDeferredCommand.test.ts:8-56` and `apps/server/src/orchestration-v2/SideChatFreshHandoff.test.ts:14-40` (fork handoffs).
- Integration: `apps/server/src/orchestration-v2/ThreadFork.execution.test.ts:436-449` dispatches a real `thread.fork` with `sideChat: true` and continues it.
- Web: `apps/web/src/components/sideChat/sideChat.logic.test.ts:17-142`, `apps/web/src/components/chat/composerSubmission.test.ts:243-260`, `apps/web/src/components/decisions/DecisionUserInputForm.sideChat.browser.test.tsx:53-80`.
- No recorded provider fixture: no transcript under the orchestrator testkit fixtures exercises a side chat, so a replay scenario needs a new recording or a transformed one (see scenarios).

## GOAT 2 mapping

GOAT 2 starts a side chat with one host command, `start_thread {kind: user, sideChatOf}` (`goat2/crates/goat2-contracts/src/subscribe.rs:414-437`); the relation is stored on `thread.created` and the card (`goat2/crates/goat2-contracts/src/log.rs:163-177`, `goat2/crates/goat2-contracts/src/card.rs:232-235`). "Host inheritance" below means the host filling in the side chat's engine settings from the main thread's card.

| v1 rule | GOAT 2 behaviour | Status |
|---|---|---|
| R1 relation, hidden from lists | Card field `sideChatOf`; the web sidebar maps it into v1's shell so v1's filter hides side chats (`goat2/apps/web/src/v1/seam/goat2/sidebar/cardShell.ts:13`, `goat2/apps/web/src/v1/seam/goat2/sidebar/cardShell.ts:87`, `goat2/apps/web/src/v1/seam/goat2/sidebar/cardShell.test.ts:38`). MCP `thread_list` lists only the caller's children, so a side chat never appears there (`goat2/crates/goat2-host/src/core/mcp_ops.rs:568-582`). | same outcome; MCP by a different rule (GOAT 2 MCP has no user-wide list) |
| R2 not a child | `parent` stays empty, no `child.started` on the main thread, child count 0 (`goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:59-71`). No relay subagent-wait walk exists. | same for create; relay walk not applicable |
| R3 fork first, else create with copied settings | Never forks. The host validates the main thread, then copies its whole engine config (provider instance, model selection with options, runtime mode, cwd); a supplied model, runtime mode or cwd overrides; a parent runtime mode the host does not know becomes approval-required; default title "Side chat: <main title>" (`goat2/crates/goat2-host/src/core/commands.rs:399-448`, `goat2/crates/goat2-host/src/core/commands.rs:114-124`, `goat2/crates/goat2-host/src/core/commands.rs:486-499`, `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:38-91`). The web sends no model (`goat2/apps/web/src/v1/seam/goat2/sideChat/V1SideChatSurface.tsx:83-93`). | deliberate difference: no fork, no inherited rows (`goat2-design/prd-src/decisions.md:117`, `goat2-design/prd-src/part3/side-chat.md:91`). Consequence: the side agent sees the parent only through R13's block (12 messages), never the parent's native history. Title: PRD wants "Side N" (`goat2-design/prd-src/part3/side-chat.md:68-78`), **not yet implemented** |
| R4 fork rules | No thread fork in GOAT 2 yet (Part 5 P5-K). | not yet implemented (Part 5); revisit when fork lands |
| R5 no server guards | Host refuses: side chat with another kind, a parent or a bot (`not_allowed`), missing main thread (`thread_not_found`), main thread that is itself a side chat (`not_allowed`, depth 1), archived main thread (`not_allowed`, "unarchive the main thread before opening a new side chat") (`goat2/crates/goat2-host/src/core/commands.rs:399-425`, `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:92-113`, `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:241-267`). The web also hides the toggle and `/side` in a side chat (`goat2/apps/web/src/threads/ThreadMode.tsx:125-128`). | deliberate difference: host enforces depth 1 and the archived-parent refusal (`goat2-design/prd-src/part3/side-chat.md:88-90`) |
| R6 one shown, one start in flight | Side chats are now tabs of the right panel ("Side 1", "Side 2", P3-T 55792e7). The web keeps the start state per main thread in a store outside the tab: at most one `start_thread` per main thread in flight, a started side chat holds the next one until its card arrives (the next "Side N" is numbered from the live cards), and a refusal is kept until the person dismisses it (`goat2/apps/web/src/v1/seam/goat2/sideChat/sideChatStarts.ts:1-49`, `goat2/apps/web/src/v1/seam/goat2/sideChat/sideChatStarts.test.ts:13-45`). The host has no per-parent guard: two starts make two side chats (`goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:127-141`). | client guard same as v1, no server guard in either; v1's one-side-chat model is replaced by the PRD's multi-tab model (`goat2-design/prd-src/part3/side-chat.md:42`), now implemented |
| R7 start over deletes | "Start a new side chat" archives the side chat (no thread delete in GOAT 2) (`goat2/apps/web/src/v1/seam/goat2/sideChat/V1SideChatSurface.tsx:112-122`). | deliberate difference (no delete); PRD replaces the button with "New side chat" in the + menu and tab close (`goat2-design/prd-src/part3/side-chat.md:55-56`), **not yet implemented** |
| R8 parsing | v1's parser lifted verbatim, called through the port (`goat2/apps/web/src/v1/seam/goat2/sideChat/sideChatPort.ts:30-33`). | same |
| R9 composer, question, inbox | Composer: `/side` in a main thread opens the tab with the prompt and clears the draft (`goat2/apps/web/src/threads/ThreadMode.tsx:288-295`). GOAT 2's composer holds no attachments and asks no question itself (the dock answers), so the attachment and open-question branches do not arise there (`goat2/apps/web/src/v1/seam/goat2/sideChat/sideChatPort.ts:35-43`). | same where reachable; PRD: `/side <q>` makes a new Side tab and bare `/side` goes to the last one (`goat2-design/prd-src/part3/side-chat.md:85`), **not yet implemented** |
| R10 pending question asked once | Taken once and sent through the client outbox under the side thread's follow-up rule (`goat2/apps/web/src/v1/seam/goat2/sideChat/V1SideChatSurface.tsx:101-110`, `goat2/apps/web/e2e/side-chat.spec.ts:137-154`). The side chat's own runtime mode applies (inherited at creation), where v1 passes the main thread's current one. | deliberate difference in delivery rule (GOAT 2 composer rule); runtime-mode source differs only after the main thread's mode changes (INFERRED, no PRD ref) |
| R11 Send not Stop | `composerTextIsLocal` over the lifted presentation (`goat2/apps/web/src/v1/seam/goat2/sideChat/sideChatPort.ts:54-62`, `goat2/apps/web/src/threads/ThreadMode.tsx:342`, `goat2/apps/web/e2e/side-chat.spec.ts:191-218`). | same |
| R12 mod+/ | Same binding through the lifted resolver, ignoring repeat and composition, only where a side chat is available (`goat2/apps/web/src/v1/seam/goat2/sideChat/sideChatPort.ts:64-79`, `goat2/apps/web/src/threads/ThreadMode.tsx:129-137`). | same; PRD adds ⌘⌥S new side chat, ⇧Esc focus main, ⌘W close (`goat2-design/prd-src/part3/side-chat.md:93-101`), **not yet implemented** |
| R13 note on every side turn | Same note text verbatim; prefixed to the first non-slash input of each engine turn **and each steer**, from any source; persisted inputs keep the typed text; unreadable parent handled the same (`goat2/crates/goat2-host/src/core/side_chat.rs:18-89`, `goat2/crates/goat2-host/src/core/actor.rs:656-658`, `goat2/crates/goat2-host/src/core/actor.rs:1300-1301`, `goat2/crates/goat2-host/src/core/side_chat/tests.rs:82-104`, `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:356-437`). | same for turns; steers differ (v1 INFERRED no note on steer). keep GOAT 2's note on steers (owner decision 2026-11-29) |
| R14 parent block | Same limits and layout; reads only accepted deliveries (with queued edits applied) and completed items from at most four newest log pages of 64 lines, marks a limited scan; a streaming answer and an undelivered queued message are left out (`goat2/crates/goat2-host/src/core/side_chat.rs:99-230`, `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:356-366`). | difference: v1 includes streaming text marked "(still writing)" and reads whatever conversation messages exist; GOAT 2 to follow v1 and include the streaming answer marked still writing (owner decision 2026-11-29; P3-T to change) |
| R15 fork handoffs | Not needed: no fork, the note carries the parent state. | not applicable (follows R3's deliberate difference) |
| R16 archive one thread | Archiving a main thread archives its live side chats first, then itself, with one nanosecond stamp; side chats archived on their own (millisecond stamp) are left alone; unarchive releases only side chats carrying the main thread's stamp; a retry after a partial failure finishes the cascade; repeating an archive is an idempotent success; a side chat archives alone (`goat2/crates/goat2-host/src/core/commands.rs:1032-1082`, `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:127-239`, `goat2/apps/web/src/host/fakeHost.ts:378-386`, `goat2/apps/web/e2e/side-chat.spec.ts:113-136`). | deliberate difference: cascade and archived-parent refusal (`goat2-design/prd-src/part3/side-chat.md:90`). Repeat archive: v1 refuses, GOAT 2 succeeds (general archive difference, outside side chat) |
| R17 no generated title | The host generates no titles; PRD stores "Side N" through `start_thread`'s title (`goat2-design/prd-src/part3/side-chat.md:74`). | same outcome |
| R18 header and parent status | No header row: the tab row is the head, and the parent status shows under the empty-state line "Ask on the side. The main thread keeps going." before the first message (`goat2/apps/web/src/v1/seam/goat2/sideChat/V1SideChatSurface.tsx:1-12`). | deliberate difference per the PRD (`goat2-design/prd-src/part3/side-chat.md:45-57`), now implemented by P3-T; v1's parent status logic and tones are kept |
| (GOAT 2 only) Send to main thread | The side composer sends its text to the main thread prefixed "From side chat:" through the main composer's rules (`goat2/apps/web/src/threads/ThreadMode.tsx:370-377`, `goat2/apps/web/e2e/side-chat.spec.ts:155-190`). | addition (`goat2-design/prd-src/part3/side-chat.md:57`, `goat2-design/prd-src/part3/side-chat.md:87`) |

## Parity scenarios

**Update 2026-11-29:** H1 (a `start` step with `sideChatOf`, threads declared `absent`, an `archive` step), H2 (`thread.created`, `thread.archived` with stamp aliases shared across threads, `command.refused`) and H3 (several threads per scenario, threads without a recording) landed in the parity crate (`goat2/crates/goat2-parity/README.md`, "Threads, side chats and requests"). H4 landed the same day for scenarios without engine turns: the v1 thread driver (`goat2/crates/goat2-parity/v1-runner/ParityThreadScenarios.integration.test.ts`) sends the side chat tab's `thread.create` and `thread.archive`/`thread.unarchive` through v1's client command path and maps the stored events to H2; side chat steps in recorded scenarios (MCP driver) are still open. The paragraph below describes the harness before that change.

Harness facts that shape every scenario. The GOAT 2 runner drives single-thread, single-stream scenarios without MCP steps (`goat2/crates/goat2-parity/src/goat2_runner.rs:551-568`) and always sends `start_thread` with no `sideChatOf` (`goat2/crates/goat2-parity/src/goat2_runner.rs:81-98`). The scenario format has no step that starts a thread without input, no archive step, and no way to declare a thread as a side chat (`goat2/crates/goat2-parity/src/scenario.rs:97-165`). The trace vocabulary has no thread-creation, archive or command-refusal event (`goat2/docs/parity/README.md:44-58`). The fake Codex already supports one process per thread claiming the next recorded thread, and can check that a host-written request text contains given strings (`goat2/crates/goat2-parity/src/fake_codex.rs:134-200`). The v1 MCP runner creates threads with `thread.create` and could pass `sideChatOf` (`goat2/crates/goat2-parity/v1-runner/ParityMcpScenarios.integration.test.ts:351-356`), and multi-thread scenarios already route there (`goat2/crates/goat2-parity/v1-runner/run-v1.sh:47-50`).

Shared harness work (H) referenced below:

- **H1 scenario schema:** `threads.<name>.sideChatOf: <alias>`, a `start` step that creates a declared thread without input, and an `archive {thread, archived}` step.
- **H2 trace kinds:** `thread.created {thread, sideChatOf?, engine?}`, `thread.archived {thread, archived, stamp: cascade|direct|none}`, `command.result {call, status, code?}` for UI commands (GOAT 2 evidence: `command_result`, `goat2/docs/structure/30_wire.md:25`; v1 evidence: dispatch exit).
- **H3 GOAT 2 runner:** several threads per scenario, thread aliases resolved from `thread.created`, and either engine-less scenarios or side chats that never claim a fake Codex process.
- **H4 v1 runner:** `thread.create` with `sideChatOf` and the copied settings of R3, `thread.archive` and `thread.unarchive`, and those events projected into H2.

### side_chat_create_guards

- Source: GOAT 2 host tests `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:92-113` and `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:241-267`; v1 client rule `apps/web/src/components/sideChat/sideChat.logic.test.ts:82-86`; v1 server create path `apps/server/src/orchestration-v2/Orchestrator.ts:2384-2445`.
- Drives: main thread M; `start_thread {sideChatOf: M}` → S; then `sideChatOf: S`, `sideChatOf: missing`, worker with parent and `sideChatOf`; archive M; `sideChatOf: M`; unarchive M; `sideChatOf: M`. No engine turns.
- Expect GOAT 2: S created with `sideChatOf: M`; refusals `not_allowed`, `thread_not_found`, `not_allowed`, `not_allowed` with no card created; after unarchive a new side chat starts. Expect v1: every `thread.create` succeeds (R5); the target-specific expectation records the deliberate difference, and the v1 run turns R5's INFERRED server behaviour into an observation.
- Headless: both (no Codex needed).
- Status: GOAT 2 **runs and passes** (5 of 5 fresh runs, 2026-11-29, goat2 1241eeef0a8). The committed scenario also refuses a bot-kind side chat, checks that no refused start leaves a thread (the runner fails on any card it cannot name), and has the valid side chats inherit the main thread's provider instance, model, runtime mode and cwd (`thread.created` carries `provider` and `cwd`, the run's workspace written `<workspace>`). The main thread starts in auto-accept-edits, neither the default full-access nor the host's approval-required fallback for a parent mode it does not know, so a host that gives side chats the fallback mode or another folder fails (both checked by mutating `goat2-host` `core/commands.rs`, 2026-11-29). v1 **runs and passes** (3 of 3 fresh runs, 2026-11-29, v1 916b5ccc): the server creates all four side chats (of main, of the side chat, of the missing thread, of the archived main) and the one after unarchive, each with provider codex, gpt-6-luna, auto-accept-edits and the main thread's folder; archiving main touches main only. The worker and bot starts are `targets.v1.unsupportedSteps`: v1 has no command that starts a delegated child or a bot thread as a side chat.

### side_chat_archive_cascade

- Source: `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:127-239`, `goat2/apps/web/src/host/fakeHost.sideChat.test.ts:38-55`; v1 `apps/server/src/orchestration-v2/Orchestrator.ts:3050-3062`, `apps/server/src/orchestration-v2/Orchestrator.ts:3607-3642`.
- Drives: M with side chats S1, S2; archive S2 directly; archive M; unarchive M; reopen S1 after a second archive of M and archive M again.
- Expect GOAT 2: S1 archived with M's stamp (cascade), S2 keeps its own stamp; unarchive releases S1 only; the repeated archive leaves a manually reopened S1 open and writes no second `thread.changed` on M. Expect v1: archiving M leaves S1 and S2 unchanged; a second archive of M is refused (deliberate difference, `goat2-design/prd-src/part3/side-chat.md:90`).
- Headless: both. The partial-failure retry (`goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:202-239`) needs a store fault and stays a host test.
- Status: GOAT 2 **runs and passes** (5 of 5 fresh runs, 2026-11-29, goat2 1241eeef0a8): side2 archived alone keeps stamp a1; archiving main stamps side1 and main a2, side1 first (card order); unarchive releases side1 before main and leaves side2; after main is archived again (a3) and side1 is reopened by hand, a repeat archive of main writes nothing. Both side chats are expected with the main thread's provider, model, auto-accept-edits mode and `<workspace>` cwd. v1 **runs and passes** (3 of 3 fresh runs, 2026-11-29, v1 916b5ccc): side2 archived alone gets a1; archiving main stamps main alone (a2) and side1 stays open; unarchive and the second archive (a3) touch main only; reopening side1 is refused ("is not archived") and the repeat archive of main is refused ("is already archived"), both `OrchestratorDispatchError` with only a message (v1 has no stable reason codes), so the v1 runner records them as `command.refused` with `not_archived` and `already_archived`.

### side_chat_note_on_turn_and_steer

- Source: v1 `apps/server/src/orchestration-v2/SideChatNote.test.ts:16-34` and `apps/server/src/orchestration-v2/SideChatParentContext.test.ts:42-117`; GOAT 2 `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:269-439`. Recording: no v1 side chat transcript exists; build one by transform from the existing simple_turn and live_steer_applied recordings (two app-server sessions, main thread then side thread), with `hostTextContains` marks on the side thread's `turn/start` and `turn/steer`.
- Drives: M runs one turn to completion; `start_thread {sideChatOf: M}`; side follow-up "What is it doing?"; side steer while the side turn runs; side `/compact` steer.
- Expect: the side `turn/start` text starts with the `<side_chat>` boundary, contains "Status: idle, its latest turn completed" and M's prompt, and ends with the typed question; the `/compact` text is unprefixed; `input.accepted` on S carries the typed text only. GOAT 2 also prefixes the steer; v1 is expected not to (R13 INFERRED), which the run would settle.
- Headless: GOAT 2 after H1 and H3 (the fake Codex text check exists). v1: the v1 replay harness compares outbound requests with the recording, so the transformed recording must carry v1's note text, or the harness needs a containment check like GOAT 2's; a fresh real recording would need a paid model call and owner approval.
- Status: **needs-harness-work** (H1, H3, recording transform; v1 text matching).

### side_chat_parent_block_shows_unfinished

- Source: `goat2/crates/goat2-host/tests/core_behaviour/side_chat.rs:290-366`; v1 `apps/server/src/orchestration-v2/SideChatParentContext.ts:88-102`.
- Drives: M mid-turn with a completed plan item, a streaming assistant delta and a queued undelivered follow-up; side question.
- Expect (both, owner decision 2026-11-29: follow v1 for the parent block): the block shows the turn is running, the task list, M's delivered prompt, and the streaming answer marked "(still writing)". Whether the undelivered queued message appears is INFERRED from v1 and still to be checked. Today GOAT 2 leaves the streaming text out; that changes with P3-T.
- Headless: GOAT 2 needs a recording whose main turn stays open with a partial delta while the side turn runs (two processes interleaved); v1 likewise.
- Status: **needs-harness-work** (H1, H3, interleaved recording); the GOAT 2 side passes only after P3-T's change.

### side_chat_concurrent_starts

- Source: v1 `apps/web/src/components/sideChat/sideChat.logic.ts:10-13` and `apps/web/src/components/sideChat/sideChat.logic.test.ts:68-75`; GOAT 2 `goat2/apps/web/src/v1/seam/goat2/sideChat/sideChatStarts.test.ts:13-27`, `goat2/apps/web/e2e/side-chat.spec.ts:95-112`.
- Drives: two `start_thread {sideChatOf: M}` sent back to back without awaiting.
- Expect, both targets: two side chats, both related to M; neither server deduplicates. The one-start-per-parent guarantee is a client property and stays with the web tests.
- Headless: GOAT 2 after H1–H3 plus a non-awaited command step; v1 once the thread driver has a non-awaited start step.
- Status: **needs-harness-work** (H1–H4, concurrent step).

### side_chat_hidden_from_mcp_list

- Source: v1 `apps/server/src/mcp/threadListView.ts:90-92`, `apps/server/src/orchestration-v2/ProjectionAwareness.test.ts:62-88`; GOAT 2 `goat2/crates/goat2-host/src/core/mcp_ops.rs:568-582`.
- Drives: M with side chat S; the agent in M calls the thread list tool.
- Expect: S absent on both. v1 by the side chat filter; GOAT 2 because the list holds only M's children.
- Headless: v1 after H4 (its MCP driver exists); GOAT 2 needs MCP steps in the GOAT 2 runner (`goat2/crates/goat2-parity/src/goat2_runner.rs:559-562`).
- Status: **needs-harness-work** (H4; GOAT 2 MCP driving).

### side_command_and_toggle_ui

- Source: v1 `apps/web/src/components/sideChat/sideChat.logic.test.ts:17-35`, `apps/web/src/components/chat/composerSubmission.test.ts:243-260`, `apps/web/src/components/decisions/DecisionUserInputForm.sideChat.browser.test.tsx:53-80`; GOAT 2 `goat2/apps/web/e2e/side-chat.spec.ts:35-94`, `goat2/apps/web/e2e/side-chat.spec.ts:191-218`.
- Drives: `/side <q>` in a main composer, bare `/side`, mod+/ with and without terminal focus, a `/side` draft while the main thread runs.
- Expect: no main-thread input; the side chat opens and runs the question; mod+/ toggles; Send stays Send.
- Headless: these are screen behaviours; a host process alone cannot observe them. GOAT 2's Playwright spec runs against the demo fake host; a side-by-side run against v1 needs a Playwright driver for both apps, of the kind lane D uses for its side-by-side Dev recordings (`goat2/docs/lanes/PART3.md:128`).
- Status: **needs-harness-work** (Playwright side-by-side driver; not the goat2 runner).

### side_tabs_numbered

- Source: PRD only (`goat2-design/prd-src/part3/side-chat.md:68-78`, `goat2-design/prd-src/part3/side-chat.md:118-126`); no v1 counterpart (v1 shows one side chat).
- Drives: two "New side chat" starts, close Side 1, a third start, restart the app.
- Expect GOAT 2: titles Side 1, Side 2, then Side 3; restored in creation order. v1: not applicable.
- Status: **blocked** on implementation of the 2026-11-29 PRD in P3-T and P3-W.

## Open questions

1. **Settled 2026-11-29, see Owner decisions.** Steers into a running side chat: GOAT 2 prefixes the note on steers (`goat2/crates/goat2-host/src/core/actor.rs:656-658`); v1 appears to prefix only turn starts. Keep GOAT 2's rule as a written difference, or match v1?
2. **Settled 2026-11-29, see Owner decisions.** Parent block: GOAT 2 leaves out streaming text and undelivered queued messages; v1 includes streaming text marked "(still writing)". Which is the intended rule?
3. With several side chats per parent (PRD), should the per-parent "one start in flight" guard become per new tab, and should `/side <q>` always create a new tab even when one is still starting?
4. Does archiving a main thread stop a running side-chat turn? GOAT 2's cascade only sets `archivedAt` (`goat2/crates/goat2-host/src/core/commands.rs:1038-1047`); v1 archive cancels only the target's queued and preparing runs and never touches side chats.
5. Part 4 hosts: a side chat inherits the main thread's engine settings on the same host. If the main thread lives on another machine, must the side chat be created on that host? The PRD does not say.
6. Should the parity trace vocabulary gain `thread.created`, `thread.archived` and `command.result` (H2), or should side chat scenarios compare card snapshots instead?

