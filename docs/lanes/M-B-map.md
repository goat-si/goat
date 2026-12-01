# M-B mobile data map (research in progress)

This map contains recommendations and a mechanical module-reachability inventory; the latter is an over-approximation, not a proven symbol-level call graph or exhaustive no-frame list. Paths and line numbers refer to this checkout. A frame existing in the generated union does not establish that a host implements it or that its semantics match v1. The generated union is newer than some M-0 inventory notes: for example `get_turn_item` and `fork_thread` exist in `packages/contracts-rs/src/generated/ClientFrame.ts:150,199` even though `docs/lanes/PART9.md:101,128` says no frame. Check implementation and semantics before treating either as parity.

## A. RPC seams investigated

`U` means unary, `S` stream. These are verified seams, **not all reachable tags**. In particular a full transitive pass over mobile imports of `@goat/client-runtime` remains outstanding; the stream tag list in `packages/v1/client-runtime/src/rpc/client.ts:77` is a transport classification, not proof every tag is reachable from mobile.

| v1 tag / caller | Shape | GOAT 2 candidate | Lane |
|---|---|---|---|
| `ORCHESTRATION_V2_WS_METHODS.subscribeShell`, `packages/v1/client-runtime/src/state/shell.ts:635` | S | `subscribe_cards` → cards frames; separately `subscribe_projects` → `projects` (`docs/structure/30_wire.md:8`, `packages/contracts-rs/src/generated/HostFrame.ts:62`) | M-B |
| `subscribeThread`, `packages/v1/client-runtime/src/state/threads.ts:889`, `rpc/client.ts:760` | S | `subscribe_thread` → `thread_reset`, `thread_event`, `thread_caught_up`, plus ephemeral `item_started`, `text_append`, `thread_usage`; `resync_item` | M-B |
| `dispatchCommand`, `packages/v1/client-runtime/src/operations/dispatch.ts:21`; `operations/commands.ts:357` | U | command frames → `command_result`; see D | M-B |
| `getThreadProjection`, `packages/v1/client-runtime/src/operations/commands.ts:235` | U | no direct projection frame; `subscribe_thread` replay/fold, `read_page` for older lines; shape and boundaries need adapter | M-B |
| `getTurnItem`, `packages/v1/client-runtime/src/state/decisionRpc.ts:81` | U | `get_turn_item` command exists (`ClientFrame.ts:150`); verify its result and request-detail semantics | M-B/M-D |
| `forkThread`, `packages/v1/client-runtime/src/operations/forkThread.ts:31` | U | `fork_thread` (`ClientFrame.ts:199`); verify source point parity | M-B/M-C |
| `decisionList`, `decisionSubscribe`, `decisionGet`, `decisionAnswer`, `packages/v1/client-runtime/src/state/decisionRpc.ts:26,51,69,92` | U/S/U/U | `subscribe_inbox` / `inbox`, `resolve_request` are candidates; exact list/detail semantics need verification | M-D |
| `subscribeResourceTelemetry`, `subscribeVcsStatus`, `apps/mobile/src/connection/background-activity-scopes.ts:40,43` | S | host status and VCS frames exist, but equivalence is unverified | M-H |
| `serverReportClientActivity`, `apps/mobile/src/connection/background-activity.ts:73` | U | no equivalent identified | M-H / lane C |
| `filesystemGetMetadata`, `filesystemBrowse`, `packages/v1/client-runtime/src/state/filesystem.ts:214,218` | U | workspace listing/file commands are candidates; roots and metadata semantics need verification | M-H |
| server probe/config and config subscription, `packages/v1/client-runtime/src/rpc/session.ts:330,493` | U/S | settings/providers exist; no v1 descriptor/config equivalence established | M-A/M-H / lane C |

The inventory's broader seams for bots, previews, terminal, memory and account are in `docs/lanes/PART9.md:110`; they still require tag-by-tag caller tracing. Do not infer a no-frame list from that inventory. `docs/structure/30_wire.md:76` names workspace and VCS frames; consult `ClientFrame.ts` for the full current union.

## B. Card and project to shell

Sources: `packages/contracts-rs/src/generated/ThreadCard.ts:32`, `ThreadStatus.ts:3`, `NeedsYou.ts:8`, `Project.ts:16`; `packages/v1/contracts/src/orchestrationV2.ts:1982`, `orchestrationProject.ts:9`.

| v1 shell fields | Source / gap |
|---|---|
| `id`, `title`, `latestAnswerExcerpt`, `updatedAt`, `archivedAt` | Same-named card fields; decode RFC3339 as v1 DateTime where required. |
| `providerInstanceId`, `modelSelection`, `runtimeMode` | `card.engine` fields (`EngineConfig.ts:10`); check model schema parity. |
| `branch`, `worktreePath` | `workspace?.branch` / `workspace?.worktreePath`; null if no workspace. |
| `sideChatOf`, `forkedFrom` | Corresponding optional card fields, subject to type conversion; absent to null only where schema requires. |
| `activeRunId`, `activityRunStartedAt` | `activeRunId ?? null`, `activeRunStartedAt` respectively. Remote missing activeRunId can mean unknown, not definitely inactive (`ThreadCard.ts:83`). |
| `latestRunCompletedAt` | Card same name; absent is unknown. |
| `status` | Candidate `idle→idle`, `queued→queued`, `running→running`, `needs_you→waiting`, `failed→failed`; **inferred**, validate against run/ask semantics. v1 statuses also include preparing, starting, completed, interrupted, cancelled, rolled_back (`orchestrationV2RunStatus.ts:3`); card alone cannot recover all of them. |
| `pendingRuntimeRequest` | `needsYou` has kind and summary only, no request id or createdAt (`NeedsYou.ts:8`); v1 requires both (`orchestrationV2.ts:1948`). Do not invent an actionable id. `needsYouAt` can itself be unknown. Read request from thread or inbox, or change consumer contract. `isLiveSubagentShell` depends on this field (`orchestrationV2.ts:2091`). |
| `projectId` | Card nullable, v1 required. No justified fixed ProjectId for projectless cards: project scoping uses it (`apps/mobile/src/features/threads/useThreadListV2.ts:211`). Requires an explicit projectless design, not a fabricated project. |
| `pinnedAt`, `pinOrderKey`, `snoozedUntil`, `snoozedAt`, `settledAt`, `unsettledAt`, `settledOverride`, `autoSettleDisabledAt` | Card equivalents; preserve absence vs null and validate date decoding. |
| `latestRunId`, `latestRunRequestedAt`, `latestRunStartedAt`, `latestVisibleMessage`, `latestUserMessageAt`, counts, `createdAt`, `interactionMode`, `lineage`, creation attribution, other required shell fields | No direct card equivalent established. In particular `latestUserMessageAt` drives thread list timing (`apps/mobile/src/features/threads/threadListV2.ts:154`), and `createdAt` is required; do not silently substitute `updatedAt` or zero counts as authoritative. Derive from a proven source, change the boundary, or document a deliberate display fallback. Remaining optional fields may be omitted only after reader audit. |
| `unread`, `fenced`, `machine`, `cardSeq`, `epoch`, `appliedSeq`, `openAsks`, `openResends`, `contextUsage` | No same-named required shell fields in this mapping; preserve separately. `unread` is host UI state and `fenced` can refresh at unchanged cardSeq (`ThreadCard.ts:38,161`). |

Projects: `subscribe_projects` returns full `Project[]` (`HostFrame.ts:62`). Fields in `OrchestrationProjectShell` are matching names on `Project`, including custom title, repository, icon, scripts, defaults, pin/archive and timestamps; decode and drop `deletedAt` from the shell only after applying deletion semantics. Project changes have their own stream, not the card cursor.

| GOAT 2 frame | Proposed v1 boundary behavior |
|---|---|
| `cards_reset` | Invalidate affected snapshot and replay into a new one; machine-scoped reset removes only that machine (`docs/structure/30_wire.md:51`). `snapshot-required` alone cannot encode machine scope. |
| `card_changed`, `card_removed` | Update/remove corresponding thread in a draft, then emit `thread.updated` / `thread.removed` with correct active/archive location. Same-seq refresh must replace. |
| `cards_caught_up` | Commit authoritative draft and full cursor, then `synchronized`; for cursorless subscription replace stale cached cards even without reset (`apps/web/src/host/client.ts:173,627`). Preserve `remotesTruncated` separately. |

V1 shell uses one numeric `snapshotSequence`, identity and `afterSequence` (`packages/v1/client-runtime/src/state/shell.ts:560,635,740`), while `CardCursor` has epoch, local cardSeq and remote positions (`CardCursor.ts:10`). Neither a remote position nor a project update is representable by the local cardSeq. Do not claim `snapshotSequence = cardSeq` is a complete resume token. Persist the exact host-provided cursor with its matching authoritative snapshot, scoped to environment/host identity, and resume only when both agree. `saveShell` and `saveShellMeta` are called at `state/shell.ts:239,254`; mobile decoding is `apps/mobile/src/connection/shell-cache-decoding.ts:1`. Their current schema does not establish storage of the compound cursor: extend persistence transactionally or add a separate durable record with invalidation. Reference batching/order handling: `apps/web/src/host/client.ts:204,466,591,608`; reducer: `apps/web/src/host/store.ts:265`.

## C. Log to thread projection

`LogLine` has version, per-thread seq, timestamp and discriminated event (`packages/contracts-rs/src/generated/LogLine.ts:25`). The v1 projection requires thread, runs, attempts, nodes, subagents, provider sessions/threads/turns, runtime requests, messages, plans, turn items, checkpoint scopes/checkpoints, handoffs/transfers and visible turn items (`packages/v1/contracts/src/orchestrationV2.ts:1908`). This is **not** a one-event-to-one-event wire conversion: the payloads and required v1 entities differ. The following are candidates to implement and validate against the actual schemas, not a completed field-level mapping.

| GOAT 2 event | Candidate projection effect / v1 event family |
|---|---|
| `thread.created`, `thread.changed` | create/update thread; v1 `thread.created` and thread update events. Fill only fields proven by log/card. |
| `input.accepted`, `input.changed`, `input.delivered`, `input.steering` | Fold accepted user messages and queue state; use `message.updated` where a valid v1 message exists. Web reference folds starting/queued inputs and dedupes request ids (`apps/web/src/host/store.ts:562,656`). |
| `run.started`, `run.accepted`, `run.finished` | Update run lifecycle and outcomes; v1 `run.created` / `run.updated`, possibly other projection entities only if fields can be constructed. |
| `item.completed` | Update `turnItems` / `visibleTurnItems`, and messages where item represents one; v1 `turn-item.updated` / `message.updated`. Preserve run and item identity; completion supersedes ephemeral text (`apps/web/src/host/store.ts:349,792`). |
| `request.opened`, `request.resolved` | Fold open requests / outcomes into `runtimeRequests` and `runtime-request.updated`; source kinds/outcomes need a schema-by-schema conversion. |
| `child.started`, `child.reported` | Fold child linkage and outcome; v1 nodes/subagents are not automatically identical to GOAT child threads (`apps/web/src/host/store.ts:836`). |
| `checkpoint` | Replace fold state at its sequence before subsequent events; it is not necessarily a v1 `checkpoint.captured` (`apps/web/src/host/store.ts:625`). `provider.switched`, `user.notified` also need explicit mappings. |

`text_append` is live only, offsets are UTF-16 (`docs/structure/30_wire.md:27`), and v1's `text-append` embeds a domain event plus sequence (`orchestrationV2.ts:3934`); GOAT frame has neither sequence nor full v1 event. Handle offset gaps with `resync_item`, and honor `replace` and streamKind (`HostFrame.ts:128`, `apps/web/src/host/store.ts:82,385`); avoid manufacturing a durable log sequence. `thread_reset` clears the affected thread; rebuild from replay and only consider live on `thread_caught_up`. `read_page` uses numeric `before` and returns log lines / `hasMore` (`ClientFrame.ts:173`, `HostFrame.ts:140`); v1 history uses opaque cursor, projected items and a snapshot sequence (`orchestrationV2.ts:3860`, `state/threads.ts:618`; `boundedThreadSnapshotHttp.ts`). The adapter must fold/order/dedupe pages and preserve stable boundaries. Its precise paging/cursor design remains open.

The body comparison and projection-reader analysis are below. Full nested schema compatibility and required domain-event payload construction remain to be checked.

## D. Commands and outbox

Command references: `packages/v1/client-runtime/src/operations/commands.ts:357,375,421,461,515,526,548,580,702,836,884,895,1051`; contract union `packages/v1/contracts/src/orchestrationV2.ts:2874`; generated union `packages/contracts-rs/src/generated/ClientFrame.ts:199`. Candidates below are semantic mappings, not proof every v1 argument is supported.

| v1 command | Candidate GOAT 2 frame |
|---|---|
| `thread.create` / launch | `start_thread`; reconcile launch response and project/workspace identity |
| `message.dispatch` | `send_input`; map queue/steer modes explicitly, preserve attachments |
| `thread.stop`, `run.interrupt` | `stop_thread`; verify target and interruption semantics separately |
| `runtime-request.respond` | `resolve_request`; translate request kind, outcome and answer/option payload |
| `thread.archive`, `thread.unarchive`, `thread.delete` | `archive_thread` with boolean; `delete_thread` |
| `thread.metadata.update` (title) | `rename_thread`; other metadata requires separate mapping |
| `thread.pin`, `thread.unpin`, `thread.pin.reorder` | `pin_thread`, `unpin_thread`, `reorder_pinned_thread` |
| `thread.settle`, `thread.unsettle`, `thread.auto-settle.set` | `settle_thread`, `unsettle_thread`, `set_auto_settle` |
| `thread.snooze`, `thread.unsnooze` | `snooze_thread`, `unsnooze_thread` |
| `thread.visit` | candidate `mark_read` with **actual thread log seq**; not a timestamp. Verify visit versus read semantics. |
| `thread.mark-unread`, `thread.active.reorder`, `thread.interaction-mode.set` | No matching frame identified in generated union; verify with lane C before declaring missing. |
| queued edit/cancel/reorder/promote, queue resume | `edit_queued`, `cancel_queued`, `reorder_queued`, `promote_to_steer`, `resume_queue`; v1 run ids may not be GOAT input ids. |
| model/runtime mode changes | `change_thread`; field semantics and provider switching require separate validation. |

Use stable v1 `commandId` as `clientRequestId` only after verifying its validity and persistence; use a fresh transport `reqId` per attempt. Host requires same id and same arguments, else `idempotency_conflict` (`docs/structure/30_wire.md:22`). Existing v1 outbox retries typed transport failures (`apps/mobile/src/state/thread-outbox-model.ts:266`, `threadOutboxDelivery.ts:100`); this must not cause automatic re-send after a sent command has an unknown outcome. Persist before sending, show pending immediately, mark unconfirmed on lost result and require explicit resend/delete (`docs/structure/30_wire.md:53`). Web reference: `apps/web/src/host/outbox.ts:73,91,95,104,117`; `client.ts:445,700`. An `input.accepted` carrying the id can reconcile a durable send. Never treat a timeout or disconnect as rejection.

## E. Persistence

Mobile SQLite today has `client_cache` keyed by environment/kind/cache_key, `note_outbox`, and `client_preferences` (`apps/mobile/src/persistence/mobile-database.ts:286`); thread outbox is file-backed (`apps/mobile/src/state/thread-outbox-storage.ts:11`), not that note table. Shell snapshots/meta are persisted via the runtime (`state/shell.ts:239`); thread snapshot lifecycle is in `state/threads.ts:128,196,232`. SQLite transaction and cache infrastructure can be reused, subject to migration and decoder compatibility; do not describe its current tables as the proposed schema.

PRD `prd-src/part9/screens.md` §10 (`git show origin/main:prd-src/part9/screens.md` in `~/Developer/goat2-design`) proposes `cards`, `messages`, `cursors`, `outbox`; 200 MiB or 500 threads LRU, evict messages first, protect pinned bot conversations, open needs-you cards, and threads with outbox entries. These are explicitly **recommended defaults**, not all fixed decisions. New work: atomic snapshot/cursor persistence, exact epoch and remote cursor support, message sequence storage, durable send state and idempotency key, access tracking, bounded eviction/protection, and conflict UX. Preserve privacy rules including stripping engine resume cursors. Whether file outbox is migrated and how old drafts survive is unresolved.

## F. Questions for lane C / R-D and M-B

1. How should projectless cards appear in v1 consumers whose `projectId` is required? Is there a supported projectless shell contract?
2. Can card/inbox expose a stable request id and opening time for actionable `needsYou`, or must mobile subscribe to each thread before displaying actions?
3. What is the supported representation of missing creation time, item counts, last user time and v1-only status in the shell? Which fallbacks are allowed by list readers?
4. How will compound local/remote card cursors, machine-scoped reset, project changes and cache snapshot be atomically persisted and resumed alongside v1 numeric sequences?
5. How do phone routing and results support `get_turn_item`, `fork_thread`, inbox, read/unread, decision outcomes and remote targets? A generated frame alone is not implementation proof.
6. What are the exact paging and text resync boundaries when adapting `read_page` and ephemeral UTF-16 appends to v1 projection/sequence APIs?
7. Which remaining reachable mobile RPC tags lack frames, and which belong to M-D/E/F/G/H? Complete the transitive symbol audit before handing lane C an exhaustive list.
8. Is `commandId` always a UUIDv7 accepted as `clientRequestId`, and what is the deduplication durability for each non-input command? How are pending v1 drafts migrated without replaying unknown outcomes?
9. How should the proposed LRU and protection rules interact with existing file-backed outbox, old caches and protected cards when the bounds cannot be met?

## G. Reader evidence and recommendations for S2

**Projectless recommendation:** preserve `projectId: null` at the GOAT 2 boundary and add explicit projectless support to the adapter and its v1 consumers; do not create a synthetic real project. GOAT 2's header uses the matching non-deleted project or the last component of `engine.cwd` (`apps/web/src/threads/threadProject.ts:9`); its sidebar explicitly keeps a folder fallback and never matches a null project (`apps/web/src/v1/seam/goat2/sidebar/sidebarProjects.ts:91`). V1 scratch is a project recognized by `isScratch` or a configured workspace-root match (`packages/v1/client-runtime/src/state/projects.ts:138`), not a representation for arbitrary no-project cards. A project filter compares actual ids (`apps/mobile/src/features/threads/useThreadListV2.ts:211`); include projectless rows only in unscoped lists, not in a selected project. A nullable type change and UI fallback span the seam: do not cast null to ProjectId and rely on accidental runtime behavior.

**Needs-you recommendation:** use the card's kind/summary for non-actionable list presentation, retaining an explicit unknown request state, and hydrate a real request id before any dock/answer. `request.opened` has `requestId`, `runId`, `itemId`, `kind`, and the line timestamp (`packages/contracts-rs/src/generated/RequestOpened.ts:14`; `LogLine.ts:25`). The inbox item's `dock` has `threadId` and `requestId` (`DecisionDock.ts:9`), but may be absent and a truncated inbox item must be answered from its thread (`DecisionItem.ts:39`); validate the currently open request before answering. This can avoid subscribing every thread just to draw the list, but existing v1 selectors need a separate presentation flag instead of fabricating a `pendingRuntimeRequest` with an invented id.

Direct mobile references found by `rg pendingRuntimeRequest apps/mobile/src --glob '!*.test.*'`: `features/threads/draft-thread-shell.ts:45` and `state/pending-thread-creation.ts:193` initialize null; `state/thread-detail-shell.ts:33,56` derives the request from the projection; `features/threads/useOpenThreadStatusAnnouncements.ts:36` uses the actual id for announcements. `apps/mobile/src/test-fixtures.ts:37` is fixture data. Shared readers include `packages/v1/client-runtime/src/state/models.ts:359` (kind, blocking and createdAt → approval/input/timing), `threadShell.ts:64` (kind and userOnly), `threadSettled.ts:82,95,147` (triage), `threadTriageOutbox.ts:47,60` (id), `threadCommands.ts:177,201` (presence/kind), `goatBot/face.ts:141` and `goatBot/activity.ts:259` (waiting face/activity). Thus kind alone can draw a row, but is insufficient to satisfy all existing shell behavior.

| Missing field | Reader evidence and conservative recommendation |
|---|---|
| `createdAt` | List ordering falls back to it (`apps/mobile/src/features/threads/threadListV2ListItems.ts:237`, `threadOrder.ts:80`); side chats choose newest by it (`sideChatCommand.ts:24`). `thread.created`'s `LogLine.at` is authoritative if retained (`ThreadCreated.ts:14`). Until fetched, use a separately marked approximate `updatedAt` only for display/order, never for age-sensitive logic; do not persist it as actual creation time. |
| `latestUserMessageAt` | Snooze gate uses it (`threadListV2.ts:162`, `thread-list-v2-items.tsx:552`); provider switching and detail checks use presence (`state/thread-provider-switching.ts:13`, `ThreadDetailScreen.tsx:672`). Derive from actual user messages when available (`state/thread-detail-shell.ts:12`); null for unknown avoids inventing activity but can change gating, so keep an explicit unknown and avoid unsafe action until hydrated. |
| `itemCount`, `visibleItemCount`, `latestVisibleMessage` | Detail shell derives counts from actual arrays and sets latestVisibleMessage null (`state/thread-detail-shell.ts:60`); itemCount influences workspace refresh (`features/threads/useThreadWorkspaceStatusRefresh.ts:21`). Zero/null before loading are placeholders only, not evidence of no history. Hold unknown separately and replace from the loaded projection. |
| `lineage` | Subagent/fork placement and side-chat routing depend on it (`threadListV2.ts:241,423`, `threadListV2LaunchFold.ts:50,200`, `state/answer-side-chat.ts:15`, `McpAppFullscreenScreen.tsx:50`, `ThreadDetailScreen.tsx:1523`). Card has parent and forkedFrom, but a parent link is not itself proof of v1 relationship kind (`ParentRef.ts:8`). Derive only when semantics are established, otherwise keep unknown and avoid classifying child as root. |
| `interactionMode` | Composer/outbox and resume compare/send it (`state/use-thread-composer-state.ts:324,759`, `state/threadOutboxDelivery.ts:273`, `features/threads/resume-thread.ts:58`, `ThreadRouteScreen.tsx:408`). GOAT 2 `EngineConfig` has runtimeMode but no interactionMode (`EngineConfig.ts:10`); do not silently select one and issue a v1 mode-change command. Gate or adapt that control until the supported GOAT 2 semantics are agreed. |

These searches cover direct mobile expressions and named shared readers, not a proof that aliases or computed property access have no other readers.

## H. Turn-item body comparison

Field names below compare `packages/contracts-rs/src/generated/TurnItemBody.ts:45` and `packages/v1/contracts/src/orchestrationV2.ts:1455`; “same” means name-level correspondence, **not** proof nested types, nullability, allowed enum values or redaction rules decode identically. GOAT 2's flattened base (`TurnItem.ts:48`) lacks v1 required `nodeId` and optional `deferredWork`, `toolNonExecutionKind`, `toolSurface`, `toolIcon`, `toolSource` (`orchestrationV2.ts:1388`); a missing node needs a deliberate `null`, and dates/IDs require conversion.

| Variant | Same-named body fields | Difference |
|---|---|---|
| `user_message` | createdBy, creationSource, messageId, senderThreadId, inputIntent, text, attachments | v1 additionally scheduledTaskId, senderRunId, channel, idleCompaction, workflowScript, freshContext, textOmitted, context, modelSwitch; validate defaults and nested shapes. |
| `assistant_message` | phase, delivery, messageId, text, attachments, streaming | v1 additionally channel, textOmitted. |
| `reasoning` | text, streaming | No extra top-level body field in v1. |
| `proposed_plan` | planId, markdown, streaming | No extra top-level body field in v1. |
| `todo_list` | planId, steps, explanation | Validate nested step schemas. |
| `user_input_request` | requestId, questions | v1 additionally questionAnswer and responseMode. |
| `approval_request` | requestId, requestKind, prompt, reason, options | v1 additionally fullAccessOverride, appName. |
| `file_change` | fileName, additions, deletions, diffStr, patch, patchOmitted, changes | v1 additionally oldStr and newStr. |
| `command_execution` | input, commandActions, output, outputOmitted, outputIndicatesFailure, exitCode | v1 additionally monitor and completionWake. |
| `file_search` | pattern, results | Validate result fields. |
| `web_search` | patterns, results | Validate result fields. |
| `checkpoint` | checkpointId, scopeId, files, filesTotal | v1 additionally filesOmitted. |
| `thread_created` | targetThreadId, targetRunId, targetProviderInstanceId, targetModel | Verify branded ids and nonempty targetModel. |
| `dynamic_tool` | toolName, input, output, outputOmitted, toolSummary | GOAT 2 additionally `outputMeta`; v1 additionally viewedImagePath. Preserve outputMeta elsewhere if needed for MCP apps. |
| `compaction` | driver, summary, beforeTokenCount, afterTokenCount | Validate driver enum. |
| `handoff` | contextHandoffId, fromProviderInstanceIds, toProviderInstanceId, fromModelSelections, toModel, strategy, summary | v1 additionally **required** fromProviderThreadIds and toProviderThreadId; GOAT 2 additionally coveredRunOrdinals and handoffStatus. Do not invent provider thread ids. |
| `system_notice` | message, severity | Validate enum. |
| `error` | failure, retry | Validate nested failure/retry schemas. |
| `subagent` | subagentId, origin, driver, providerInstanceId, childThreadId, prompt, progress, result | v1 additionally promptOmitted/resultOmitted. |
| `screen_cell` | none | GOAT 2 only: cellStatus, action, engine, durationMs, images. No v1 union member; use a separately supported renderer or explicit unsupported item, not a misleading different variant. |
| `workspace_preparation` | none | GOAT 2 only: error, canRetry, log, reason. No v1 union member. |
| unknown body | none | GOAT 2 forward-compatible unknown (`TurnItemBodyUnknown`); v1 stream decoder skips unknown items (`orchestrationV2.ts:1698`). Preserve sequence and show appropriate unavailable state. |
| v1-only variants | — | `human_handoff`, `notification`, `secret_request`, `fork`, `run_interrupt_request`, `run_interrupt_result` (`orchestrationV2.ts:1455,1592,1644,1666`); GOAT 2 has separate request/command/log paths for some, which still require explicit translation. |

### Projection arrays: when empty changes behavior

**Recommendation:** initialize arrays empty only for a new/known-empty thread, or as a marked loading state; an empty required array is syntactically legal but is not evidence that its feature is absent. `visibleTurnItems` drives the actual feed (`apps/mobile/src/state/use-thread-composer-state.ts:250`); empty hides history. `turnItems` are used for detail support, pending request item lookup, history merging and counts (`packages/v1/client-runtime/src/state/itemSupport.ts:37`, `threadRequests.ts:459`, `threadHistoryMerge.ts:99`; `apps/mobile/src/state/thread-detail-shell.ts:63`). `messages`, `runs`, `attempts`, and `nodes` feed composer and workflow status (`use-thread-composer-state.ts:223,339,387`, `packages/v1/client-runtime/src/state/threadWorkflows.ts:166`); empty can wrongly show idle or lose queued input. `runtimeRequests` is needed for approval/question actions (`threadRequests.ts:459`) and `thread-detail-shell.ts:33`.

Empty `providerThreads`, `providerSessions`, `providerTurns` are tolerated by nullable lookups in `itemSupport.ts:57` but remove provider detail and affect runtime interpretation (`threadExecution.ts:85,164`, `threadWorkflows.ts:150`). Empty `subagents` and `contextTransfers` lose relationships (`threadRelationships.ts:107,122`); empty `checkpoints` loses checkpoint detail (`itemSupport.ts:80`). `plans`, `checkpointScopes`, `contextHandoffs` likewise must be populated when the corresponding feature is represented; `itemSupport.ts:88` resolves a handoff. No blanket claim that any array may always be empty without visible degradation is justified by these selectors.

## I. Concrete cursor persistence recommendation

**Recommendation:** add a single versioned GOAT 2 shell cache envelope, keyed per environment/host identity in `client_cache` (for example `kind='shell', cache_key='goat2-snapshot'`), containing the exact `CardCursor`, authoritative card/project-derived shell snapshot, host identity/origin and capture time. Commit this envelope as one SQLite row, in the same transaction as any separately materialized card rows; it is one coherent generation. `cards_caught_up`, including its complete remote positions, establishes the safe cursor. Do not persist a later cursor paired with an earlier queued snapshot; snapshot and cursor must be captured together under the shell write lock. `apps/mobile/src/connection/environment-cache-store.ts:105` currently saves `shell/meta` and `shell/snapshot` separately; `packages/v1/client-runtime/src/state/shell.ts:239` saves snapshot then meta and deliberately skips some row-identical rewrites (`:224`). Neither is atomic with a compound cursor. Extend the store API or introduce a GOAT 2-specific atomic method and bypass the row-identity shortcut whenever the persisted cursor changes. Keep v1 meta for display/legacy callers but never use it as GOAT 2 resume authority.

On load, validate schema, environment identity, host origin and envelope integrity as one unit; an older or corrupt envelope without a cursor can paint as stale cached UI but must subscribe from null. A changed epoch or machine-scoped reset updates only the relevant draft and cursor entry; atomically save only after the corresponding catch-up. For projects, keep their latest complete subscription snapshot in the same persisted generation if used by the rendered shell; card cursor does not prove a projects feed is current, so reconnect must refresh projects independently. Existing `shell-cache-decoding.ts:8` detaches/defer-decodes PR fields; extend its schema intentionally and retain this behavior. Never let a cache serialization fallback silently advance resume position.

## J. Mechanical candidate inventory (module reachability)

### Lane C: specifically identified missing frame candidates

These are narrower than the table below: the generated `ClientFrame` union has no same-purpose named frame for the following; an indirect replacement or different service may still exist. Confirm semantics and ownership with lane C before adding a contract.

| v1 surface and evidence | Missing direct frame / consequence | Lane |
|---|---|---|
| `thread.mark-unread`, `packages/v1/client-runtime/src/operations/commands.ts:561` | `mark_read` exists but no `mark_unread` in `ClientFrame.ts:150`; clearing unread is not equivalent to marking unread. | M-B |
| `thread.active.reorder`, `operations/commands.ts:498` | `reorder_pinned_thread` exists, no active-order frame in `ClientFrame.ts:225`. | M-B |
| `thread.interaction-mode.set`, `operations/commands.ts:626` | `change_thread` carries model, runtime and follow-up mode, not interaction mode (`ClientFrame.ts:225`). | M-B |
| `ORCHESTRATION_V2_WS_METHODS.searchThreads`, `packages/v1/client-runtime/src/state/olderSettledThreads.ts:451` | No thread-search command in generated union; cards can support an explicitly local partial search, not server-wide history search. | M-B/H |
| `WS_METHODS.serverReportClientActivity`, `apps/mobile/src/connection/background-activity.ts:73` | No direct activity-report frame identified in generated union; a separate presence service may own the behavior. | M-H / R-D |

The temporary TypeScript-AST scan used all non-test source modules under `apps/mobile/src` as roots, followed relative and `@goat/client-runtime` package-export imports recursively, and collected static tag references in call-like and `tag:` contexts. It visited 1940 source files including 414 runtime modules; after excluding fixture/test/harness paths it found 444 references for 350 candidate tags. This is **not symbol-level reachability**: package barrel exports and unused atom factories can pull in unrelated functions, and dynamically computed tags, aliasing, and imports outside this graph can escape the scan. Some `tag:` properties are permissions/metadata rather than calls. Thus every row needs a symbol-use confirmation; lanes are inferred from feature names, and blank mappings are **unverified**, not a claim that no frame exists. References are candidate call/registration sites (up to three per tag). `S?` is a stream catalog match; `U?` is otherwise provisional, since some helpers infer the shape. See A for confirmed M-B seams.

| Candidate tag | Candidate call/registration sites | Shape | Lane (inferred) | GOAT 2 frame / status |
|---|---|---|---|---|
| `CHANNEL_GATEWAY_WS_METHODS.createBot` | `packages/v1/client-runtime/src/state/channels.ts:457`, `packages/v1/client-runtime/src/state/channels.ts:468` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.createIdentityLink` | `packages/v1/client-runtime/src/state/channels.ts:626` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.deleteBot` | `packages/v1/client-runtime/src/state/channels.ts:498` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.ensureBot` | `packages/v1/client-runtime/src/state/channels.ts:436` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.exportBotPackage` | `packages/v1/client-runtime/src/state/channels.ts:474` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.followThread` | `packages/v1/client-runtime/src/state/channels.ts:516` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.getBotStatus` | `packages/v1/client-runtime/src/state/channels.ts:509` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.getBotTask` | `packages/v1/client-runtime/src/state/channels.ts:530` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.getInput` | `packages/v1/client-runtime/src/state/channels.ts:621` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.getTask` | `packages/v1/client-runtime/src/state/channels.ts:547`, `packages/v1/client-runtime/src/state/channels.ts:609` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.importBotPackage` | `packages/v1/client-runtime/src/state/channels.ts:482` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.ingest` | `packages/v1/client-runtime/src/state/channels.ts:605` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listBotArtifacts` | `packages/v1/client-runtime/src/state/channels.ts:573` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listBotAttention` | `packages/v1/client-runtime/src/state/channels.ts:543` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listBotNotes` | `packages/v1/client-runtime/src/state/channels.ts:568` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listBots` | `packages/v1/client-runtime/src/state/channels.ts:176`, `packages/v1/client-runtime/src/state/channels.ts:441` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listBotThreads` | `packages/v1/client-runtime/src/state/channels.ts:135`, `packages/v1/client-runtime/src/state/channels.ts:142`, `packages/v1/client-runtime/src/state/channels.ts:539` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listChildWork` | `packages/v1/client-runtime/src/state/channels.ts:190` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listFollowedThreads` | `packages/v1/client-runtime/src/state/channels.ts:526` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listOpenAsks` | `apps/mobile/src/features/goat-bot/openAsksRead.ts:9`, `packages/v1/client-runtime/src/state/channels.ts:551` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.listTasks` | `packages/v1/client-runtime/src/state/channels.ts:616` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.readBotArtifact` | `packages/v1/client-runtime/src/state/channels.ts:579` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.resolveBotProposal` | `packages/v1/client-runtime/src/state/channels.ts:487` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.restoreBot` | `packages/v1/client-runtime/src/state/channels.ts:503` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.retryTask` | `packages/v1/client-runtime/src/state/channels.ts:601` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.reviewBotPackage` | `packages/v1/client-runtime/src/state/channels.ts:478` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.searchBotTasks` | `packages/v1/client-runtime/src/state/channels.ts:534` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.setBotHidden` | `packages/v1/client-runtime/src/state/channels.ts:492` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.snoozeBotTask` | `packages/v1/client-runtime/src/state/channels.ts:591` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.stopFollowingThread` | `packages/v1/client-runtime/src/state/channels.ts:521` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.subscribeTaskChanges` | `packages/v1/client-runtime/src/state/channels.ts:68` | S? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.unlinkIdentity` | `packages/v1/client-runtime/src/state/channels.ts:630` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.unsnoozeBotTask` | `packages/v1/client-runtime/src/state/channels.ts:596` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.updateBot` | `packages/v1/client-runtime/src/state/channels.ts:451` | U? | M-E | unverified |
| `CHANNEL_GATEWAY_WS_METHODS.updateTaskView` | `packages/v1/client-runtime/src/state/channels.ts:585` | U? | M-E | unverified |
| `ORCHESTRATION_V2_WS_METHODS.dispatchCommand` | `packages/v1/client-runtime/src/state/orchestration.ts:92`, `packages/v1/client-runtime/src/operations/forkThread.ts:41`, `packages/v1/client-runtime/src/operations/dispatch.ts:21` | U? | M-B | `command frames` |
| `ORCHESTRATION_V2_WS_METHODS.forceStopThread` | `packages/v1/client-runtime/src/state/orchestration.ts:147` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.forkThread` | `packages/v1/client-runtime/src/state/threadCommands.ts:539`, `packages/v1/client-runtime/src/operations/forkThread.ts:31` | U? | M-B | `fork_thread` |
| `ORCHESTRATION_V2_WS_METHODS.getArchivedShellSnapshot` | `packages/v1/client-runtime/src/state/orchestration.ts:185` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.getFullThreadDiff` | `packages/v1/client-runtime/src/state/orchestration.ts:162` | U? | M-B | `vcs_diff (candidate)` |
| `ORCHESTRATION_V2_WS_METHODS.getNativeChildWork` | `packages/v1/client-runtime/src/state/orchestration.ts:137` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.getOlderSettledThreads` | `packages/v1/client-runtime/src/state/olderSettledThreads.ts:277`, `packages/v1/client-runtime/src/state/olderSettledThreads.ts:295` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.getThreadFamily` | `packages/v1/client-runtime/src/state/orchestration.ts:201`, `packages/v1/client-runtime/src/state/threadLineageLookup.ts:35`, `packages/v1/client-runtime/src/state/threadFamilies.ts:270` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.getThreadProjection` | `packages/v1/client-runtime/src/state/orchestration.ts:96`, `packages/v1/client-runtime/src/operations/commands.ts:235` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.getTurnDiff` | `packages/v1/client-runtime/src/state/orchestration.ts:125` | U? | M-B | `vcs_diff (candidate)` |
| `ORCHESTRATION_V2_WS_METHODS.getTurnItem` | `packages/v1/client-runtime/src/state/threads.ts:787`, `packages/v1/client-runtime/src/state/orchestration.ts:55`, `packages/v1/client-runtime/src/state/orchestration.ts:61` | U? | M-B | `get_turn_item` |
| `ORCHESTRATION_V2_WS_METHODS.getWorkflowScript` | `packages/v1/client-runtime/src/state/orchestration.ts:130` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.getWorktreeThreadIds` | `packages/v1/client-runtime/src/state/orchestration.ts:195` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.launchThread` | `packages/v1/client-runtime/src/operations/commands.ts:677` | U? | M-B | `start_thread` |
| `ORCHESTRATION_V2_WS_METHODS.searchThread` | `packages/v1/client-runtime/src/state/orchestration.ts:167` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.searchThreads` | `packages/v1/client-runtime/src/state/orchestration.ts:179`, `packages/v1/client-runtime/src/state/olderSettledThreads.ts:451` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.searchThreadStream` | `packages/v1/client-runtime/src/state/orchestration.ts:173` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.stopHeldTurn` | `packages/v1/client-runtime/src/state/orchestration.ts:151` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.stopWorkflow` | `packages/v1/client-runtime/src/state/orchestration.ts:143` | U? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.subscribeCommandOutput` | `packages/v1/client-runtime/src/state/orchestration.ts:111` | S? | M-B | unverified |
| `ORCHESTRATION_V2_WS_METHODS.subscribeShell` | `packages/v1/client-runtime/src/state/shell.ts:635`, `packages/v1/client-runtime/src/state/orchestration.ts:102` | S? | M-B | `subscribe_cards + subscribe_projects` |
| `ORCHESTRATION_V2_WS_METHODS.subscribeThread` | `packages/v1/client-runtime/src/state/orchestration.ts:106`, `packages/v1/client-runtime/src/rpc/client.ts:765` | S? | M-B | `subscribe_thread` |
| `REMOTE_LAUNCHES_WS_METHODS.dismiss` | `packages/v1/client-runtime/src/state/server.ts:1035` | U? | M-H | unverified |
| `SLACK_CHANNEL_WS_METHODS.configure` | `packages/v1/client-runtime/src/state/channels.ts:639` | U? | M-H | unverified |
| `SLACK_CHANNEL_WS_METHODS.disconnect` | `packages/v1/client-runtime/src/state/channels.ts:643` | U? | M-H | unverified |
| `SLACK_CHANNEL_WS_METHODS.getSettings` | `packages/v1/client-runtime/src/state/channels.ts:634` | U? | M-H | unverified |
| `SLACK_CHANNEL_WS_METHODS.subscribeStatus` | `packages/v1/client-runtime/src/state/channels.ts:647` | S? | M-H | unverified |
| `WS_METHODS.assetsCreateUrl` | `packages/v1/client-runtime/src/state/assets.ts:272` | U? | M-H | unverified |
| `WS_METHODS.assetsPersistChatAttachments` | `packages/v1/client-runtime/src/operations/commands.ts:256` | S? | M-B | unverified |
| `WS_METHODS.attachmentsCreateUploadUrl` | `packages/v1/client-runtime/src/state/attachments.ts:26` | S? | M-B | unverified |
| `WS_METHODS.attachmentsDelete` | `packages/v1/client-runtime/src/state/attachments.ts:30` | S? | M-B | unverified |
| `WS_METHODS.authAccessCreatePairing` | `packages/v1/client-runtime/src/state/auth.ts:84` | U? | M-A/H | unverified |
| `WS_METHODS.authAccessRevokeClient` | `packages/v1/client-runtime/src/state/auth.ts:92` | U? | M-A/H | unverified |
| `WS_METHODS.authAccessRevokePairing` | `packages/v1/client-runtime/src/state/auth.ts:88` | U? | M-A/H | unverified |
| `WS_METHODS.browserClaimsAnswer` | `packages/v1/client-runtime/src/state/preview.ts:38` | U? | M-G | unverified |
| `WS_METHODS.browserClaimsClaim` | `packages/v1/client-runtime/src/state/preview.ts:34` | U? | M-G | unverified |
| `WS_METHODS.browserClaimsEnd` | `packages/v1/client-runtime/src/state/preview.ts:42` | U? | M-G | unverified |
| `WS_METHODS.browserClaimsRevoke` | `packages/v1/client-runtime/src/state/preview.ts:46` | U? | M-G | unverified |
| `WS_METHODS.browserClaimsSubscribe` | `packages/v1/client-runtime/src/state/preview.ts:26` | S? | M-G | unverified |
| `WS_METHODS.browserClaimsWindows` | `packages/v1/client-runtime/src/state/preview.ts:30` | U? | M-G | unverified |
| `WS_METHODS.chatGptHandoffSubscribe` | `packages/v1/client-runtime/src/state/server.ts:971` | S? | M-D | unverified |
| `WS_METHODS.chatGptImportProfile` | `packages/v1/client-runtime/src/state/server.ts:964` | U? | M-H | unverified |
| `WS_METHODS.chatGptReconnectProfile` | `packages/v1/client-runtime/src/state/server.ts:960` | U? | M-H | unverified |
| `WS_METHODS.cloudAgentsListRuns` | `apps/mobile/src/state/fleet.ts:47`, `packages/v1/client-runtime/src/state/server.ts:822` | U? | M-H | unverified |
| `WS_METHODS.cloudMachinesList` | `apps/mobile/src/state/fleet.ts:46`, `packages/v1/client-runtime/src/state/server.ts:828` | U? | M-H | unverified |
| `WS_METHODS.codexAuthCallbackSubscribe` | `packages/v1/client-runtime/src/state/server.ts:976` | S? | M-H | unverified |
| `WS_METHODS.computerUseApps` | `packages/v1/client-runtime/src/state/server.ts:940` | U? | M-G | unverified |
| `WS_METHODS.computerUseHistory` | `packages/v1/client-runtime/src/state/computerUseHistory.ts:11` | U? | M-G | unverified |
| `WS_METHODS.computerUseRemoveAllowedApp` | `packages/v1/client-runtime/src/state/server.ts:1226` | U? | M-G | unverified |
| `WS_METHODS.computerUseStatusChanges` | `packages/v1/client-runtime/src/state/server.ts:707` | U? | M-G | unverified |
| `WS_METHODS.connectionCatalogRespond` | `packages/v1/client-runtime/src/rpc/catalogHost.ts:35` | U? | M-A/H | unverified |
| `WS_METHODS.connectionCatalogServe` | `packages/v1/client-runtime/src/rpc/catalogHost.ts:18` | U? | M-A/H | unverified |
| `WS_METHODS.decisionAnswer` | `packages/v1/client-runtime/src/state/decisionRpc.ts:92` | U? | M-D | `resolve_request (candidate)` |
| `WS_METHODS.decisionGet` | `packages/v1/client-runtime/src/state/decisionRpc.ts:69`, `packages/v1/client-runtime/src/state/decisionRpc.ts:88` | U? | M-D | unverified |
| `WS_METHODS.decisionList` | `packages/v1/client-runtime/src/state/decisionRpc.ts:26` | U? | M-D | `subscribe_inbox (candidate)` |
| `WS_METHODS.decisionSubscribe` | `packages/v1/client-runtime/src/state/decisionRpc.ts:51` | S? | M-D | `subscribe_inbox` |
| `WS_METHODS.deviceAction` | `packages/v1/client-runtime/src/state/device.ts:89` | U? | M-G | unverified |
| `WS_METHODS.deviceClose` | `packages/v1/client-runtime/src/state/device.ts:71` | U? | M-G | unverified |
| `WS_METHODS.deviceConfigure` | `packages/v1/client-runtime/src/state/device.ts:45` | U? | M-G | unverified |
| `WS_METHODS.deviceDetail` | `packages/v1/client-runtime/src/state/device.ts:83` | U? | M-G | unverified |
| `WS_METHODS.deviceEasAccount` | `packages/v1/client-runtime/src/state/device.ts:55` | U? | M-G | unverified |
| `WS_METHODS.deviceList` | `packages/v1/client-runtime/src/state/device.ts:59` | U? | M-G | unverified |
| `WS_METHODS.deviceOpen` | `packages/v1/client-runtime/src/state/device.ts:65` | U? | M-G | unverified |
| `WS_METHODS.deviceShutdown` | `packages/v1/client-runtime/src/state/device.ts:77` | U? | M-G | unverified |
| `WS_METHODS.deviceTestHost` | `packages/v1/client-runtime/src/state/device.ts:51` | U? | M-G | unverified |
| `WS_METHODS.filesystemBrowse` | `packages/v1/client-runtime/src/state/filesystem.ts:218` | U? | M-H | `workspace_list_entries (candidate)` |
| `WS_METHODS.filesystemGetMetadata` | `packages/v1/client-runtime/src/state/filesystem.ts:214`, `packages/v1/client-runtime/src/state/fileMetadata.ts:145` | U? | M-H | unverified |
| `WS_METHODS.gitPreparePullRequestThread` | `packages/v1/client-runtime/src/state/git.ts:20` | U? | M-H | unverified |
| `WS_METHODS.gitResolvePullRequest` | `packages/v1/client-runtime/src/state/git.ts:16` | U? | M-H | unverified |
| `WS_METHODS.gitRunStackedAction` | `packages/v1/client-runtime/src/state/vcsAction.ts:487` | S? | M-H | unverified |
| `WS_METHODS.guestShareCreate` | `packages/v1/client-runtime/src/state/server.ts:1396` | U? | M-H | unverified |
| `WS_METHODS.handoffsOpen` | `packages/v1/client-runtime/src/state/server.ts:1402` | U? | M-D | unverified |
| `WS_METHODS.handoffsRespond` | `packages/v1/client-runtime/src/state/server.ts:1406` | U? | M-D | unverified |
| `WS_METHODS.hubDeviceChildOptIn` | `packages/v1/client-runtime/src/state/hubDeviceCommands.ts:31` | U? | M-G | unverified |
| `WS_METHODS.hubDeviceJoin` | `packages/v1/client-runtime/src/state/hubDeviceCommands.ts:18` | U? | M-G | unverified |
| `WS_METHODS.hubDeviceLeave` | `packages/v1/client-runtime/src/state/hubDeviceCommands.ts:22` | U? | M-G | unverified |
| `WS_METHODS.hubDeviceRepair` | `packages/v1/client-runtime/src/state/hubDeviceCommands.ts:26` | U? | M-G | unverified |
| `WS_METHODS.hubDeviceRoutes` | `packages/v1/client-runtime/src/state/hubDeviceCommands.ts:41` | U? | M-G | unverified |
| `WS_METHODS.hubDeviceRoutesUpdate` | `packages/v1/client-runtime/src/state/hubDeviceCommands.ts:46` | U? | M-G | unverified |
| `WS_METHODS.hubDeviceSetup` | `packages/v1/client-runtime/src/state/hubDeviceCommands.ts:36` | U? | M-G | unverified |
| `WS_METHODS.hubDeviceVerify` | `packages/v1/client-runtime/src/state/hubDeviceCommands.ts:14` | U? | M-G | unverified |
| `WS_METHODS.hubMachinesAttach` | `packages/v1/client-runtime/src/state/hubMachines.ts:16` | S? | M-A/H | unverified |
| `WS_METHODS.hubMachinesDetach` | `packages/v1/client-runtime/src/state/hubMachines.ts:24` | U? | M-A/H | unverified |
| `WS_METHODS.hubMachinesList` | `packages/v1/client-runtime/src/state/hubMachines.ts:12` | U? | M-A/H | unverified |
| `WS_METHODS.hubMachinesReissue` | `packages/v1/client-runtime/src/state/hubMachines.ts:20` | U? | M-A/H | unverified |
| `WS_METHODS.hubMachinesRelease` | `packages/v1/client-runtime/src/state/hubMachines.ts:28` | U? | M-A/H | unverified |
| `WS_METHODS.hubNodesAdd` | `packages/v1/client-runtime/src/state/server.ts:1324` | U? | M-A/H | unverified |
| `WS_METHODS.hubNodesCheck` | `packages/v1/client-runtime/src/state/server.ts:1336` | U? | M-A/H | unverified |
| `WS_METHODS.hubNodesDismissNotice` | `packages/v1/client-runtime/src/state/server.ts:1340` | U? | M-A/H | unverified |
| `WS_METHODS.hubNodesImport` | `packages/v1/client-runtime/src/state/server.ts:1328` | U? | M-A/H | unverified |
| `WS_METHODS.hubNodesRemove` | `packages/v1/client-runtime/src/state/server.ts:1332` | U? | M-A/H | unverified |
| `WS_METHODS.hubNodesSubscribe` | `packages/v1/client-runtime/src/state/server.ts:1059`, `packages/v1/client-runtime/src/connection/hubProxyDiscovery.ts:369` | S? | M-A/H | unverified |
| `WS_METHODS.mcpAppsCallTool` | `packages/v1/client-runtime/src/state/mcpApps.ts:13` | U? | M-G | unverified |
| `WS_METHODS.mcpAppsReadResource` | `packages/v1/client-runtime/src/state/mcpApps.ts:26` | U? | M-G | unverified |
| `WS_METHODS.mcpAppsToolInfo` | `packages/v1/client-runtime/src/state/mcpApps.ts:17`, `packages/v1/client-runtime/src/state/mcpApps.ts:22` | U? | M-G | unverified |
| `WS_METHODS.mcpAppsUpdateModelContext` | `packages/v1/client-runtime/src/state/mcpApps.ts:30` | U? | M-G | unverified |
| `WS_METHODS.memoryChanges` | `packages/v1/client-runtime/src/rpc/client.ts:983` | U? | M-H | unverified |
| `WS_METHODS.memoryForget` | `packages/v1/client-runtime/src/state/memory.ts:762` | U? | M-H | unverified |
| `WS_METHODS.memoryHistory` | `packages/v1/client-runtime/src/state/memory.ts:456`, `packages/v1/client-runtime/src/state/memory.ts:756` | U? | M-H | unverified |
| `WS_METHODS.memoryHubDiagnostics` | `packages/v1/client-runtime/src/state/memory.ts:758` | U? | M-A/H | unverified |
| `WS_METHODS.memoryHubReconcile` | `packages/v1/client-runtime/src/state/memory.ts:759` | U? | M-A/H | unverified |
| `WS_METHODS.memoryHubSettingsGet` | `packages/v1/client-runtime/src/state/memory.ts:770` | U? | M-A/H | unverified |
| `WS_METHODS.memoryHubSettingsUpdate` | `packages/v1/client-runtime/src/state/memory.ts:771` | U? | M-A/H | unverified |
| `WS_METHODS.memoryImportProvider` | `packages/v1/client-runtime/src/state/memory.ts:733` | U? | M-H | unverified |
| `WS_METHODS.memoryList` | `packages/v1/client-runtime/src/state/memory.ts:746` | U? | M-H | unverified |
| `WS_METHODS.memoryMove` | `packages/v1/client-runtime/src/state/memory.ts:763` | U? | M-H | unverified |
| `WS_METHODS.memoryOwnerSourceReadPolicyGet` | `packages/v1/client-runtime/src/state/memory.ts:772` | U? | M-H | unverified |
| `WS_METHODS.memoryOwnerSourceReadPolicyUpdate` | `packages/v1/client-runtime/src/state/memory.ts:773` | U? | M-H | unverified |
| `WS_METHODS.memoryProjectBindingGet` | `packages/v1/client-runtime/src/state/memory.ts:768` | U? | M-H | unverified |
| `WS_METHODS.memoryProjectBindingUpdate` | `packages/v1/client-runtime/src/state/memory.ts:769` | U? | M-H | unverified |
| `WS_METHODS.memoryRead` | `packages/v1/client-runtime/src/state/memory.ts:575` | U? | M-H | unverified |
| `WS_METHODS.memoryReadSource` | `packages/v1/client-runtime/src/state/memory.ts:760` | U? | M-H | unverified |
| `WS_METHODS.memoryResetReportAttempts` | `packages/v1/client-runtime/src/state/memory.ts:757` | U? | M-H | unverified |
| `WS_METHODS.memoryRevertResolution` | `packages/v1/client-runtime/src/state/memory.ts:767` | U? | M-H | unverified |
| `WS_METHODS.memorySearch` | `packages/v1/client-runtime/src/state/memory.ts:747` | U? | M-H | unverified |
| `WS_METHODS.memorySuggestionsAccept` | `packages/v1/client-runtime/src/state/memory.ts:765` | U? | M-H | unverified |
| `WS_METHODS.memorySuggestionsDismiss` | `packages/v1/client-runtime/src/state/memory.ts:766` | U? | M-H | unverified |
| `WS_METHODS.memorySuggestionsList` | `packages/v1/client-runtime/src/state/memory.ts:764` | U? | M-H | unverified |
| `WS_METHODS.memorySyncStatus` | `packages/v1/client-runtime/src/state/memory.ts:578` | U? | M-H | unverified |
| `WS_METHODS.memoryThreadPreference` | `packages/v1/client-runtime/src/state/memory.ts:614`, `packages/v1/client-runtime/src/state/memory.ts:615` | U? | M-H | unverified |
| `WS_METHODS.memoryTurnInspect` | `packages/v1/client-runtime/src/state/memory.ts:576`, `packages/v1/client-runtime/src/state/memory.ts:577` | U? | M-H | unverified |
| `WS_METHODS.memoryUpsert` | `packages/v1/client-runtime/src/state/memory.ts:761` | U? | M-H | unverified |
| `WS_METHODS.notesDelete` | `apps/mobile/src/features/notes/rpc/notes.ts:30` | U? | M-H | unverified |
| `WS_METHODS.notesList` | `apps/mobile/src/features/notes/rpc/notes.ts:21` | U? | M-H | unverified |
| `WS_METHODS.notesRead` | `apps/mobile/src/features/notes/rpc/notes.ts:15` | U? | M-H | unverified |
| `WS_METHODS.notesStartWork` | `apps/mobile/src/features/notes/rpc/notes.ts:34` | U? | M-H | unverified |
| `WS_METHODS.notesSubscribe` | `packages/v1/client-runtime/src/notes/rpc/index.ts:15` | S? | M-H | unverified |
| `WS_METHODS.notesWorkTargetProjects` | `apps/mobile/src/features/notes/rpc/notes.ts:42` | U? | M-H | unverified |
| `WS_METHODS.notesWorkTargets` | `apps/mobile/src/features/notes/rpc/notes.ts:38` | U? | M-H | unverified |
| `WS_METHODS.notesWrite` | `apps/mobile/src/features/notes/rpc/notes.ts:26` | U? | M-H | unverified |
| `WS_METHODS.previewAdjust` | `packages/v1/client-runtime/src/state/preview.ts:86` | U? | M-G | unverified |
| `WS_METHODS.previewClearProfile` | `packages/v1/client-runtime/src/state/preview.ts:104` | U? | M-G | unverified |
| `WS_METHODS.previewClose` | `packages/v1/client-runtime/src/state/preview.ts:98` | U? | M-G | unverified |
| `WS_METHODS.previewList` | `packages/v1/client-runtime/src/state/preview.ts:50` | U? | M-G | unverified |
| `WS_METHODS.previewNavigate` | `packages/v1/client-runtime/src/state/preview.ts:74` | U? | M-G | unverified |
| `WS_METHODS.previewOpen` | `packages/v1/client-runtime/src/state/preview.ts:68` | U? | M-G | unverified |
| `WS_METHODS.previewRefresh` | `packages/v1/client-runtime/src/state/preview.ts:92` | U? | M-G | unverified |
| `WS_METHODS.previewReportProfiles` | `packages/v1/client-runtime/src/state/preview.ts:108` | U? | M-G | unverified |
| `WS_METHODS.previewReportStatus` | `packages/v1/client-runtime/src/state/preview.ts:113` | U? | M-G | unverified |
| `WS_METHODS.previewResize` | `packages/v1/client-runtime/src/state/preview.ts:80` | U? | M-G | unverified |
| `WS_METHODS.projectCloneCancel` | `packages/v1/client-runtime/src/state/sourceControl.ts:61` | U? | M-H | unverified |
| `WS_METHODS.projectCloneRetry` | `packages/v1/client-runtime/src/state/sourceControl.ts:70` | U? | M-H | unverified |
| `WS_METHODS.projectCloneStart` | `packages/v1/client-runtime/src/state/sourceControl.ts:50` | U? | M-H | unverified |
| `WS_METHODS.projectsCreateFromThread` | `packages/v1/client-runtime/src/state/projectCommands.ts:215` | U? | M-H | unverified |
| `WS_METHODS.projectsCreateNew` | `packages/v1/client-runtime/src/state/projectCommands.ts:209` | U? | M-H | unverified |
| `WS_METHODS.projectsEnsureScratch` | `packages/v1/client-runtime/src/state/projectCommands.ts:188` | U? | M-H | unverified |
| `WS_METHODS.projectsListEntries` | `packages/v1/client-runtime/src/state/projectCommands.ts:129`, `packages/v1/client-runtime/src/state/projectCommands.ts:134` | U? | M-H | unverified |
| `WS_METHODS.projectsListIgnoredFiles` | `packages/v1/client-runtime/src/state/projectCommands.ts:140` | U? | M-H | unverified |
| `WS_METHODS.projectsMutate` | `packages/v1/client-runtime/src/operations/commands.ts:300` | U? | M-H | unverified |
| `WS_METHODS.projectsReadFile` | `packages/v1/client-runtime/src/state/projectCommands.ts:145`, `packages/v1/client-runtime/src/state/projectCommands.ts:152` | U? | M-H | `workspace_read_file (candidate)` |
| `WS_METHODS.projectsSearchEntries` | `packages/v1/client-runtime/src/state/projectCommands.ts:119`, `packages/v1/client-runtime/src/state/projectCommands.ts:123` | U? | M-H | unverified |
| `WS_METHODS.projectsWriteFile` | `packages/v1/client-runtime/src/state/projectCommands.ts:221`, `packages/v1/client-runtime/src/state/projectCommands.ts:229` | U? | M-H | `workspace_write_file (candidate)` |
| `WS_METHODS.providerAuthCancel` | `packages/v1/client-runtime/src/state/providerAuthCommands.ts:29` | U? | M-H | unverified |
| `WS_METHODS.providerAuthComplete` | `packages/v1/client-runtime/src/state/providerAuthCommands.ts:25` | U? | M-H | unverified |
| `WS_METHODS.providerAuthLogout` | `packages/v1/client-runtime/src/state/providerAuthCommands.ts:33` | U? | M-H | unverified |
| `WS_METHODS.providerAuthRemoveMethod` | `packages/v1/client-runtime/src/state/providerAuthCommands.ts:37` | U? | M-H | unverified |
| `WS_METHODS.providerAuthRespond` | `packages/v1/client-runtime/src/state/providerAuthCommands.ts:21` | U? | M-H | unverified |
| `WS_METHODS.providerAuthStart` | `packages/v1/client-runtime/src/state/providerAuthCommands.ts:13` | U? | M-H | unverified |
| `WS_METHODS.providerAuthSubscribe` | `packages/v1/client-runtime/src/state/server.ts:955` | S? | M-H | unverified |
| `WS_METHODS.providerConsumeResetCredit` | `packages/v1/client-runtime/src/state/server.ts:1132` | U? | M-H | unverified |
| `WS_METHODS.providerInstallCancel` | `packages/v1/client-runtime/src/state/server.ts:994` | U? | M-H | unverified |
| `WS_METHODS.providerInstallRemove` | `packages/v1/client-runtime/src/state/server.ts:998` | U? | M-H | unverified |
| `WS_METHODS.providerInstallStart` | `packages/v1/client-runtime/src/state/server.ts:986` | U? | M-H | unverified |
| `WS_METHODS.providerInstallSubscribe` | `packages/v1/client-runtime/src/state/server.ts:981` | S? | M-H | unverified |
| `WS_METHODS.providerUploadFeedback` | `packages/v1/client-runtime/src/state/threadCommands.ts:605` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsActivity` | `packages/v1/client-runtime/src/state/pullRequests.ts:291`, `packages/v1/client-runtime/src/state/pullRequests.ts:292` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsChangeBreakdown` | `packages/v1/client-runtime/src/state/pullRequests.ts:743`, `packages/v1/client-runtime/src/state/pullRequests.ts:744` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsChecks` | `packages/v1/client-runtime/src/state/pullRequests.ts:588`, `packages/v1/client-runtime/src/state/pullRequests.ts:589` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsComment` | `packages/v1/client-runtime/src/state/pullRequests.ts:806`, `packages/v1/client-runtime/src/state/pullRequests.ts:807` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsDetail` | `packages/v1/client-runtime/src/state/pullRequests.ts:312`, `packages/v1/client-runtime/src/state/pullRequests.ts:313`, `packages/v1/client-runtime/src/state/pullRequests.ts:521` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsDiffFileContents` | `packages/v1/client-runtime/src/state/pullRequests.ts:714`, `packages/v1/client-runtime/src/state/pullRequests.ts:715` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsFilesViewed` | `packages/v1/client-runtime/src/state/pullRequests.ts:736`, `packages/v1/client-runtime/src/state/pullRequests.ts:737` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsFilterOptions` | `packages/v1/client-runtime/src/state/pullRequests.ts:691` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsGenerateReviewGuide` | `packages/v1/client-runtime/src/state/pullRequests.ts:935`, `packages/v1/client-runtime/src/state/pullRequests.ts:936` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsInvalidate` | `packages/v1/client-runtime/src/state/pullRequests.ts:975`, `packages/v1/client-runtime/src/state/pullRequests.ts:976`, `packages/v1/client-runtime/src/state/pullRequestRouting.ts:214` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsLabelCandidates` | `packages/v1/client-runtime/src/state/pullRequests.ts:449`, `packages/v1/client-runtime/src/state/pullRequests.ts:450` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsLinkedThreads` | `packages/v1/client-runtime/src/state/pullRequests.ts:634`, `packages/v1/client-runtime/src/state/pullRequests.ts:642` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsList` | `packages/v1/client-runtime/src/state/pullRequests.ts:650` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsListStats` | `packages/v1/client-runtime/src/state/pullRequests.ts:684` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsPreview` | `packages/v1/client-runtime/src/state/pullRequests.ts:406`, `packages/v1/client-runtime/src/state/pullRequests.ts:407` | U? | M-G | unverified |
| `WS_METHODS.pullRequestsReplyToThread` | `packages/v1/client-runtime/src/state/pullRequests.ts:840`, `packages/v1/client-runtime/src/state/pullRequests.ts:841` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsReportState` | `packages/v1/client-runtime/src/state/pullRequestRouting.ts:231` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsRequestReviewers` | `packages/v1/client-runtime/src/state/pullRequests.ts:850`, `packages/v1/client-runtime/src/state/pullRequests.ts:851` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsReviewerCandidates` | `packages/v1/client-runtime/src/state/pullRequests.ts:499`, `packages/v1/client-runtime/src/state/pullRequests.ts:500`, `packages/v1/client-runtime/src/state/pullRequests.ts:507` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsReviewGuide` | `packages/v1/client-runtime/src/state/pullRequests.ts:489`, `packages/v1/client-runtime/src/state/pullRequests.ts:490` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsRouting` | `packages/v1/client-runtime/src/state/pullRequestRouting.ts:345` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsRoutingIdentity` | `packages/v1/client-runtime/src/state/pullRequestRouting.ts:419` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsRunAction` | `packages/v1/client-runtime/src/state/pullRequests.ts:552`, `packages/v1/client-runtime/src/state/pullRequests.ts:765` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsSetFilesViewed` | `packages/v1/client-runtime/src/state/pullRequests.ts:754`, `packages/v1/client-runtime/src/state/pullRequests.ts:755` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsSetLabels` | `packages/v1/client-runtime/src/state/pullRequests.ts:946`, `packages/v1/client-runtime/src/state/pullRequests.ts:947` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsSetReaction` | `packages/v1/client-runtime/src/state/pullRequests.ts:964`, `packages/v1/client-runtime/src/state/pullRequests.ts:965` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsSetThreadResolution` | `packages/v1/client-runtime/src/state/pullRequests.ts:957`, `packages/v1/client-runtime/src/state/pullRequests.ts:958` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsStack` | `packages/v1/client-runtime/src/state/pullRequests.ts:231`, `packages/v1/client-runtime/src/state/pullRequests.ts:232`, `packages/v1/client-runtime/src/state/pullRequests.ts:534` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsSubmitReview` | `packages/v1/client-runtime/src/state/pullRequests.ts:830`, `packages/v1/client-runtime/src/state/pullRequests.ts:833`, `packages/v1/client-runtime/src/state/pullRequestRevisionReview.ts:70` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsSubscribeLinkedThreadRefreshes` | `packages/v1/client-runtime/src/state/pullRequests.ts:265` | S? | M-H | unverified |
| `WS_METHODS.pullRequestsSubscribeRefreshes` | `packages/v1/client-runtime/src/state/pullRequests.ts:144` | S? | M-H | unverified |
| `WS_METHODS.pullRequestsSummary` | `packages/v1/client-runtime/src/state/pullRequests.ts:175`, `packages/v1/client-runtime/src/state/pullRequests.ts:176` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsThreadComments` | `packages/v1/client-runtime/src/state/pullRequests.ts:702`, `packages/v1/client-runtime/src/state/pullRequests.ts:703` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsUpdate` | `packages/v1/client-runtime/src/state/pullRequests.ts:795`, `packages/v1/client-runtime/src/state/pullRequests.ts:796` | U? | M-H | unverified |
| `WS_METHODS.pullRequestsUpdateComment` | `packages/v1/client-runtime/src/state/pullRequests.ts:813`, `packages/v1/client-runtime/src/state/pullRequests.ts:814` | U? | M-H | unverified |
| `WS_METHODS.remoteLaunchesList` | `apps/mobile/src/state/fleet.ts:45`, `packages/v1/client-runtime/src/state/server.ts:867` | U? | M-H | unverified |
| `WS_METHODS.reviewGetDiffFileContents` | `packages/v1/client-runtime/src/state/review.ts:148` | U? | M-H | unverified |
| `WS_METHODS.reviewGetDiffPreview` | `packages/v1/client-runtime/src/state/review.ts:52`, `packages/v1/client-runtime/src/state/review.ts:63`, `packages/v1/client-runtime/src/state/review.ts:70` | U? | M-G | unverified |
| `WS_METHODS.scheduledTasksDelete` | `packages/v1/client-runtime/src/state/server.ts:1356` | U? | M-H | unverified |
| `WS_METHODS.scheduledTasksGetWebhookDelivery` | `packages/v1/client-runtime/src/state/server.ts:1054` | U? | M-H | unverified |
| `WS_METHODS.scheduledTasksListWebhookDeliveries` | `packages/v1/client-runtime/src/state/server.ts:1050` | U? | M-H | unverified |
| `WS_METHODS.scheduledTasksRotateWebhookToken` | `packages/v1/client-runtime/src/state/server.ts:1369` | U? | M-H | unverified |
| `WS_METHODS.scheduledTasksRunNow` | `packages/v1/client-runtime/src/state/server.ts:1365` | U? | M-H | unverified |
| `WS_METHODS.scheduledTasksSetEnabled` | `packages/v1/client-runtime/src/state/server.ts:1350` | U? | M-H | unverified |
| `WS_METHODS.scheduledTasksSubscribe` | `packages/v1/client-runtime/src/state/server.ts:1063` | S? | M-H | unverified |
| `WS_METHODS.scheduledTasksUpsert` | `packages/v1/client-runtime/src/state/server.ts:1344` | U? | M-H | unverified |
| `WS_METHODS.secretsAnswerRequest` | `packages/v1/client-runtime/src/state/server.ts:1410` | U? | M-D | unverified |
| `WS_METHODS.serverAcceptAcpRegistryUrlAuth` | `packages/v1/client-runtime/src/state/server.ts:1249` | U? | M-H | unverified |
| `WS_METHODS.serverCheckComputerUse` | `packages/v1/client-runtime/src/state/server.ts:930` | U? | M-G | unverified |
| `WS_METHODS.serverCheckOpenCodexUpdate` | `packages/v1/client-runtime/src/state/server.ts:1045` | U? | M-H | unverified |
| `WS_METHODS.serverCheckOtlpEndpoint` | `packages/v1/client-runtime/src/state/server.ts:1427` | U? | M-H | unverified |
| `WS_METHODS.serverCheckSecretSource` | `packages/v1/client-runtime/src/state/server.ts:1431` | U? | M-H | unverified |
| `WS_METHODS.serverCleanUpStorageItems` | `packages/v1/client-runtime/src/state/storage.ts:32` | U? | M-H | unverified |
| `WS_METHODS.serverCleanUpStrayProcesses` | `packages/v1/client-runtime/src/state/server.ts:908` | U? | M-H | unverified |
| `WS_METHODS.serverCommitDesktopUpdate` | `packages/v1/client-runtime/src/state/server.ts:591`, `packages/v1/client-runtime/src/state/server.ts:661`, `packages/v1/client-runtime/src/connection/outdatedHostUpdate.ts:192` | U? | M-H | unverified |
| `WS_METHODS.serverCompactStorage` | `packages/v1/client-runtime/src/state/server.ts:902` | U? | M-H | unverified |
| `WS_METHODS.serverDeleteAcpRegistrySession` | `packages/v1/client-runtime/src/state/server.ts:1276` | U? | M-H | unverified |
| `WS_METHODS.serverDisableAcpRegistryProvider` | `packages/v1/client-runtime/src/state/server.ts:1303` | U? | M-H | unverified |
| `WS_METHODS.serverDiscoverSourceControl` | `packages/v1/client-runtime/src/state/sourceControl.ts:22` | U? | M-H | unverified |
| `WS_METHODS.serverGetConfig` | `packages/v1/client-runtime/src/rpc/session.ts:494`, `packages/v1/client-runtime/src/rpc/session.ts:542` | U? | M-A/H | unverified |
| `WS_METHODS.serverGetDatabaseStorage` | `packages/v1/client-runtime/src/state/server.ts:783` | U? | M-H | unverified |
| `WS_METHODS.serverGetHostResources` | `packages/v1/client-runtime/src/state/server.ts:1013` | U? | M-H | unverified |
| `WS_METHODS.serverGetHostStatus` | `packages/v1/client-runtime/src/state/server.ts:1025` | U? | M-H | unverified |
| `WS_METHODS.serverGetProcessDiagnostics` | `packages/v1/client-runtime/src/state/server.ts:1006` | U? | M-H | unverified |
| `WS_METHODS.serverGetProcessResourceHistory` | `packages/v1/client-runtime/src/state/serverResourceHistory.ts:5` | U? | M-H | unverified |
| `WS_METHODS.serverGetResourceTelemetryHistory` | `packages/v1/client-runtime/src/state/server.ts:1081` | U? | M-H | unverified |
| `WS_METHODS.serverGetStorageCleanupReport` | `packages/v1/client-runtime/src/state/server.ts:916` | U? | M-H | unverified |
| `WS_METHODS.serverGetStorageUsage` | `packages/v1/client-runtime/src/state/storage.ts:19`, `packages/v1/client-runtime/src/state/storage.ts:26` | U? | M-H | unverified |
| `WS_METHODS.serverGetTraceDiagnostics` | `packages/v1/client-runtime/src/state/server.ts:1002` | U? | M-H | unverified |
| `WS_METHODS.serverGetUsageSummary` | `packages/v1/client-runtime/src/state/server.ts:1069`, `packages/v1/client-runtime/src/state/serverUsageSummary.ts:19`, `packages/v1/client-runtime/src/state/serverUsageSummary.ts:22` | U? | M-H | unverified |
| `WS_METHODS.serverGetWorktreesDirectoryStatus` | `packages/v1/client-runtime/src/state/server.ts:922` | U? | M-H | unverified |
| `WS_METHODS.serverImportAcpRegistrySession` | `packages/v1/client-runtime/src/state/server.ts:1267` | U? | M-H | unverified |
| `WS_METHODS.serverListAcpRegistryProviders` | `packages/v1/client-runtime/src/state/server.ts:1285` | U? | M-H | unverified |
| `WS_METHODS.serverListAcpRegistrySessions` | `packages/v1/client-runtime/src/state/server.ts:1258` | U? | M-H | unverified |
| `WS_METHODS.serverLogoutAcpRegistry` | `packages/v1/client-runtime/src/state/server.ts:1312` | U? | M-H | unverified |
| `WS_METHODS.serverPlanOpenCodexSync` | `packages/v1/client-runtime/src/state/opencodexSync.ts:24` | U? | M-H | unverified |
| `WS_METHODS.serverPrepareAcpRegistryAgent` | `packages/v1/client-runtime/src/state/server.ts:1233` | U? | M-H | unverified |
| `WS_METHODS.serverProbe` | `packages/v1/client-runtime/src/rpc/session.ts:493`, `packages/v1/client-runtime/src/rpc/session.ts:538` | U? | M-A/H | unverified |
| `WS_METHODS.serverRefreshProviders` | `packages/v1/client-runtime/src/state/server.ts:1141`, `packages/v1/client-runtime/src/state/server.ts:1155` | U? | M-H | unverified |
| `WS_METHODS.serverRefreshUsageRates` | `packages/v1/client-runtime/src/state/server.ts:1419` | U? | M-H | unverified |
| `WS_METHODS.serverRemoveKeybinding` | `packages/v1/client-runtime/src/state/server.ts:1219` | U? | M-H | unverified |
| `WS_METHODS.serverReportClientActivity` | `apps/mobile/src/connection/background-activity.ts:73` | U? | M-H | unverified |
| `WS_METHODS.serverRespondWorktreeCleanupPreview` | `packages/v1/client-runtime/src/state/storage.ts:54` | U? | M-G | unverified |
| `WS_METHODS.serverResumeAutomation` | `packages/v1/client-runtime/src/state/server.ts:896` | U? | M-H | unverified |
| `WS_METHODS.serverRetryResourceTelemetry` | `packages/v1/client-runtime/src/state/server.ts:1435` | U? | M-H | unverified |
| `WS_METHODS.serverRunStorageCleanup` | `packages/v1/client-runtime/src/state/server.ts:890` | U? | M-H | unverified |
| `WS_METHODS.serverSearchAcpRegistry` | `packages/v1/client-runtime/src/state/server.ts:1088` | U? | M-H | unverified |
| `WS_METHODS.serverSetAcpRegistryProvider` | `packages/v1/client-runtime/src/state/server.ts:1294` | U? | M-H | unverified |
| `WS_METHODS.serverSignalProcess` | `packages/v1/client-runtime/src/state/server.ts:1320` | U? | M-H | unverified |
| `WS_METHODS.serverSubscribeDiskPressure` | `packages/v1/client-runtime/src/state/storage.ts:60` | S? | M-H | unverified |
| `WS_METHODS.serverSubscribeOpenCodexSync` | `packages/v1/client-runtime/src/state/opencodexSync.ts:34` | S? | M-H | unverified |
| `WS_METHODS.serverSyncOpenCodex` | `packages/v1/client-runtime/src/state/opencodexSync.ts:29` | U? | M-H | unverified |
| `WS_METHODS.serverUninstallAcpRegistryManagedBinary` | `packages/v1/client-runtime/src/state/server.ts:1241` | U? | M-H | unverified |
| `WS_METHODS.serverUpdateProvider` | `packages/v1/client-runtime/src/state/server.ts:1208` | U? | M-H | unverified |
| `WS_METHODS.serverUpdateServer` | `packages/v1/client-runtime/src/state/server.ts:562`, `packages/v1/client-runtime/src/state/server.ts:947`, `packages/v1/client-runtime/src/connection/outdatedHostUpdate.ts:172` | S? | M-H | unverified |
| `WS_METHODS.serverUpdateServerWithProgress` | `packages/v1/client-runtime/src/state/server.ts:513`, `packages/v1/client-runtime/src/connection/outdatedHostUpdate.ts:146` | S? | M-H | unverified |
| `WS_METHODS.serverUpdateSettings` | `packages/v1/client-runtime/src/state/server.ts:815` | U? | M-H | `update_settings (partial)` |
| `WS_METHODS.serverUpsertKeybinding` | `packages/v1/client-runtime/src/state/server.ts:1213` | U? | M-H | unverified |
| `WS_METHODS.shellOpenInEditor` | `packages/v1/client-runtime/src/state/shellCommands.ts:13` | U? | M-H | unverified |
| `WS_METHODS.siteNotesDelete` | `packages/v1/client-runtime/src/state/memory.ts:744` | U? | M-H | unverified |
| `WS_METHODS.siteNotesList` | `packages/v1/client-runtime/src/state/memory.ts:742` | U? | M-H | unverified |
| `WS_METHODS.siteNotesRestoreSeed` | `packages/v1/client-runtime/src/state/memory.ts:745` | U? | M-H | unverified |
| `WS_METHODS.siteNotesWrite` | `packages/v1/client-runtime/src/state/memory.ts:743` | U? | M-H | unverified |
| `WS_METHODS.sourceControlCloneRepository` | `packages/v1/client-runtime/src/state/sourceControl.ts:39` | U? | M-H | unverified |
| `WS_METHODS.sourceControlLookupRepository` | `packages/v1/client-runtime/src/state/sourceControl.ts:26` | U? | M-H | unverified |
| `WS_METHODS.sourceControlPublishRepository` | `packages/v1/client-runtime/src/state/sourceControl.ts:83` | U? | M-H | unverified |
| `WS_METHODS.sourceControlStar` | `packages/v1/client-runtime/src/state/sourceControl.ts:35` | U? | M-H | unverified |
| `WS_METHODS.sourceControlStarred` | `packages/v1/client-runtime/src/state/sourceControl.ts:31` | U? | M-H | unverified |
| `WS_METHODS.sshHostForget` | `packages/v1/client-runtime/src/state/server.ts:1392` | U? | M-H | unverified |
| `WS_METHODS.sshHostHandoffProgress` | `packages/v1/client-runtime/src/state/sshHost.ts:99` | U? | M-D | unverified |
| `WS_METHODS.sshHostPreflight` | `packages/v1/client-runtime/src/state/server.ts:1376` | U? | M-H | unverified |
| `WS_METHODS.sshHostPrepare` | `packages/v1/client-runtime/src/state/server.ts:1388` | U? | M-H | unverified |
| `WS_METHODS.sshHostProbe` | `packages/v1/client-runtime/src/state/server.ts:1380` | U? | M-H | unverified |
| `WS_METHODS.sshHostStatus` | `packages/v1/client-runtime/src/state/sshHost.ts:95` | U? | M-H | unverified |
| `WS_METHODS.sshHostTrust` | `packages/v1/client-runtime/src/state/server.ts:1384` | U? | M-H | unverified |
| `WS_METHODS.sshWorkspaceFetchBack` | `packages/v1/client-runtime/src/state/vcs.ts:368` | U? | M-H | unverified |
| `WS_METHODS.sshWorkspaceLaunch` | `packages/v1/client-runtime/src/state/vcs.ts:360` | U? | M-H | unverified |
| `WS_METHODS.subscribeAuthAccess` | `packages/v1/client-runtime/src/state/auth.ts:97` | S? | M-A/H | unverified |
| `WS_METHODS.subscribeDeviceState` | `packages/v1/client-runtime/src/state/device.ts:41` | S? | M-G | unverified |
| `WS_METHODS.subscribeDiscoveredLocalServers` | `packages/v1/client-runtime/src/state/preview.ts:61` | S? | M-H | unverified |
| `WS_METHODS.subscribePreviewEvents` | `packages/v1/client-runtime/src/state/preview.ts:55` | S? | M-G | unverified |
| `WS_METHODS.subscribeProjectClones` | `packages/v1/client-runtime/src/state/sourceControl.ts:79` | S? | M-H | unverified |
| `WS_METHODS.subscribeResourceTelemetry` | `packages/v1/client-runtime/src/state/server.ts:1076` | S? | M-H | unverified |
| `WS_METHODS.subscribeServerConfig` | `packages/v1/client-runtime/src/rpc/session.ts:330`, `packages/v1/client-runtime/src/state/serverConfigState.ts:167` | S? | M-A/H | `subscribe_settings (partial)` |
| `WS_METHODS.subscribeServerLifecycle` | `packages/v1/client-runtime/src/state/server.ts:191`, `packages/v1/client-runtime/src/state/server.ts:628`, `packages/v1/client-runtime/src/state/server.ts:1097` | S? | M-H | unverified |
| `WS_METHODS.subscribeTerminalEvents` | `packages/v1/client-runtime/src/state/terminal.ts:99` | S? | M-F | unverified |
| `WS_METHODS.subscribeTerminalMetadata` | `packages/v1/client-runtime/src/state/terminal.ts:104` | S? | M-F | unverified |
| `WS_METHODS.subscribeVcsBranch` | `packages/v1/client-runtime/src/rpc/client.ts:856` | S? | M-H | unverified |
| `WS_METHODS.subscribeVcsStatus` | `packages/v1/client-runtime/src/state/vcs.ts:334`, `packages/v1/client-runtime/src/rpc/client.ts:874` | S? | M-H | unverified |
| `WS_METHODS.subscribeWorktreeSetup` | `packages/v1/client-runtime/src/state/vcs.ts:386` | S? | M-H | unverified |
| `WS_METHODS.terminalAttach` | `packages/v1/client-runtime/src/state/terminal.ts:85` | S? | M-F | unverified |
| `WS_METHODS.terminalClear` | `packages/v1/client-runtime/src/state/terminal.ts:130` | U? | M-F | `terminal_clear` |
| `WS_METHODS.terminalClose` | `packages/v1/client-runtime/src/state/terminal.ts:144` | U? | M-F | `terminal_close` |
| `WS_METHODS.terminalObserve` | `packages/v1/client-runtime/src/state/terminal.ts:68` | S? | M-F | unverified |
| `WS_METHODS.terminalOpen` | `packages/v1/client-runtime/src/state/terminal.ts:112`, `packages/v1/client-runtime/src/state/terminal.ts:114` | U? | M-F | `terminal_open` |
| `WS_METHODS.terminalResize` | `packages/v1/client-runtime/src/state/terminal.ts:124` | U? | M-F | `terminal_resize` |
| `WS_METHODS.terminalRestart` | `packages/v1/client-runtime/src/state/terminal.ts:136`, `packages/v1/client-runtime/src/state/terminal.ts:138` | U? | M-F | `terminal_restart` |
| `WS_METHODS.terminalWrite` | `packages/v1/client-runtime/src/state/terminal.ts:120` | U? | M-F | `terminal_input` |
| `WS_METHODS.threadGetWorkspaceStatus` | `packages/v1/client-runtime/src/state/storage.ts:38` | U? | M-H | unverified |
| `WS_METHODS.threadRestoreWorkspace` | `packages/v1/client-runtime/src/state/storage.ts:45` | U? | M-H | unverified |
| `WS_METHODS.vcsCreateRef` | `packages/v1/client-runtime/src/state/vcs.ts:402` | U? | M-H | unverified |
| `WS_METHODS.vcsCreateWorktree` | `packages/v1/client-runtime/src/state/vcs.ts:379` | U? | M-H | unverified |
| `WS_METHODS.vcsInit` | `packages/v1/client-runtime/src/state/vcs.ts:416` | U? | M-H | unverified |
| `WS_METHODS.vcsListRefs` | `packages/v1/client-runtime/src/state/vcs.ts:166`, `packages/v1/client-runtime/src/state/vcs.ts:315` | U? | M-H | unverified |
| `WS_METHODS.vcsPull` | `packages/v1/client-runtime/src/state/vcs.ts:346` | U? | M-H | unverified |
| `WS_METHODS.vcsRefreshBranch` | `packages/v1/client-runtime/src/state/vcs.ts:325`, `packages/v1/client-runtime/src/rpc/client.ts:904` | U? | M-H | unverified |
| `WS_METHODS.vcsRefreshStatus` | `packages/v1/client-runtime/src/state/vcs.ts:353`, `packages/v1/client-runtime/src/state/vcs.ts:374` | U? | M-H | unverified |
| `WS_METHODS.vcsRemoveWorktree` | `packages/v1/client-runtime/src/state/vcs.ts:395` | U? | M-H | unverified |
| `WS_METHODS.vcsSwitchRef` | `packages/v1/client-runtime/src/state/vcs.ts:409` | U? | M-H | unverified |
| `WS_METHODS.worktreeSetupCancel` | `packages/v1/client-runtime/src/state/vcs.ts:391` | U? | M-H | unverified |

## K. M-B S3+ (Wave 1-4) implemented wire methods

Registered in `packages/v1/client-runtime/src/goat2/shellMethod.ts` (`registerGoat2Methods`) and exposed via `packages/v1/client-runtime/src/goat2/session.ts` (`goat2Methods`):

| v1 RPC method | Module | GOAT 2 frames | Notes / semantics |
|---|---|---|---|
| `ORCHESTRATION_V2_WS_METHODS.subscribeShell` | `shellMethod.ts`, `shellProjection.ts` | `subscribe_cards`, `subscribe_projects`, `subscribe_inbox` | S2b baseline; active thread shell snapshot + incremental deltas. |
| `ORCHESTRATION_V2_WS_METHODS.subscribeThread` | `threadMethod.ts`, `threadProjection.ts` | `subscribe_thread`, `thread_reset`, `thread_event`, `thread_caught_up`, `item_started`, `text_append`, `resync_item`, `read_page`, `thread_usage` | Buffers replay until `thread_caught_up`, auto-backfills older lines via `read_page` on checkpoint replay (`seq > 1`, unless `acceptBoundedSnapshot: true`), exposes `readGoat2ThreadPage` for explicit pagination, enforces UTF-16 offset tracking with `resync_item` on gap/divergence, preserves `(runId, itemId)` isolation, and synthesizes pending request cards to satisfy v1's `hasMissingPendingRequestCard` invariant. |
| `ORCHESTRATION_V2_WS_METHODS.dispatchCommand` | `commandMethod.ts` | `send_input`, `stop_thread`, `archive_thread`, `resolve_request`, `fork_thread` | Subset: `message.dispatch` (`send_input` with stable `clientRequestId: commandId`; fail-closed on `Goat2ResultUnknownError` / host `unknown_outcome`, never wrapped into `RpcClientError` and never auto-resent), `thread.stop`/`run.interrupt` (`stop_thread`), `thread.archive`/`thread.unarchive` (`archive_thread`), `runtime-request.respond`/`thread.user-input.dismiss` (`resolve_request`), `thread.fork` (`fork_thread`, excluding `checkpoint` and `sideChat`). Unmapped command variants fail explicitly with `"<type> is not on GOAT 2 yet"`. |
| `ORCHESTRATION_V2_WS_METHODS.forkThread` | `commandMethod.ts` | `fork_thread` | Returns host-assigned `targetThreadId` from `CommandValue.threadId`; maps `latest_stable`/`run` and worktree `includeUncommitted`; refuses `checkpoint` with `reason: "unsupported"`. `session.ts` advertises `capabilities: { serverResolvedCommandContext: true, threadStop: true, threadForkWorkspace: true }`. |
| `ORCHESTRATION_V2_WS_METHODS.getTurnItem` | `commandMethod.ts`, `threadProjection.ts` | `get_turn_item` | Decodes run-scoped reused item IDs (`goat2-run:<runId>:<itemId>`) into `{ itemId, runId }` for `get_turn_item` and projects `CommandValue.turnItem` through `projectTurnItem`; returns `{ item: null }` on missing item (`not_found` other than `thread_not_found`) or GOAT 2-only/unknown item body. |
| `WS_METHODS.decisionSubscribe` | `decisionMethod.ts` | `subscribe_inbox` (`acceptParts: true`), `inbox` | Reassembles split `InboxPart` snapshots, filters remote (`machine`) and `usage_limit` items, injects `from.environmentId` and `requiredProfile`, clamps approval kinds, recovers from transient `store_error` / malformed part sequences, and keeps a per-`Wire` cache warm. |
| `WS_METHODS.decisionList` | `decisionMethod.ts` | `subscribe_inbox` (`acceptParts: true`), `inbox` | Reuses warm per-`Wire` cache or runs a one-shot subscription with clean unsubscribe; handles `host`/`hosts` (`unavailableHosts`), non-open `status`, and `limit`/`truncated`. |
| `WS_METHODS.decisionGet` | `decisionMethod.ts` | `subscribe_inbox` (`acceptParts: true`), `inbox` | Matches raw `id` or `pendingDecisionId(threadId, requestId)`; fails with `OrchestratorMcpFailure` (`not_found` / `host_unavailable`). |
| `WS_METHODS.decisionAnswer` | `decisionMethod.ts` | `subscribe_inbox`, `resolve_request` | Enforces C5-21 `truncated: true` guard (refuses answering clamped inbox rows without sending a frame), resolves `(threadId, requestId)` from `dock` → `pending` → prefixed `id`, maps `optionId`/`decision`/`answers` to `resolve_request` with no auto-retry on `Goat2ResultUnknownError` (`mayHaveStarted: true, reason: "outcome_unknown"`). |

Unmapped RPC tags continue failing explicitly in `session.ts` with `"<tag> is not on GOAT 2 yet"` without sending frames. Remaining unmapped seams (cursor persistence, archived shell query, thread search, workspace/VCS, terminal, previews, bots) stay tracked in sections A–J and `docs/lanes/mobile/W1-4.md`.
