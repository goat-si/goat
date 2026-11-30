# GOAT v1 memory tool access and conversation pause

Source pin: `916b5ccc1b2` in `~/Developer/goat`. Paths and line numbers below are at that pin. This extends `v1-access-injection.md`; that note describes the full ceiling decision table and provider policy.

## The 12 MCP tools

The contract list uses grant names; `/mcp` lists each with a `goat_` prefix (`packages/contracts/src/memoryMcpTools.ts:1`). The table gives the handler's *actual* permit, in addition to the outer tool access wrapper (`apps/server/src/mcp/toolkits/memory/handlers.ts:248`).

| Contract name | Permit | Handler |
|---|---|---|
| `memory_search` | read | `apps/server/src/mcp/toolkits/memory/handlers.ts:260` |
| `memory_recall` | read | `apps/server/src/mcp/toolkits/memory/handlers.ts:249` |
| `memory_list` | read | `apps/server/src/mcp/toolkits/memory/handlers.ts:270` |
| `memory_read` | read | `apps/server/src/mcp/toolkits/memory/handlers.ts:280` |
| `memory_history` | read | `apps/server/src/mcp/toolkits/memory/handlers.ts:300` |
| `memory_sync_status` | read | `apps/server/src/mcp/toolkits/memory/handlers.ts:310` |
| `goat_memory_remember` | write | `apps/server/src/mcp/toolkits/memory/handlers.ts:335` |
| `memory_upsert` | write | `apps/server/src/mcp/toolkits/memory/handlers.ts:320` |
| `memory_forget` | write, destructive wrapper | `apps/server/src/mcp/toolkits/memory/handlers.ts:381` |
| `memory_revert_resolution` | write, destructive wrapper | `apps/server/src/mcp/toolkits/memory/handlers.ts:399` |
| `memory_read_source` | source | `apps/server/src/mcp/toolkits/memory/handlers.ts:290` |
| `goat_memory_suggestions` | read | `apps/server/src/mcp/toolkits/memory/handlers.ts:372` |

`read` requires `memory:read`; `write` requires `memory:write` and a non-read-only destination; `source` requires *both* `memory:read` and `orchestration:read`. `binding-read` requires `memory:write`, but is not a permit for any of these 12: the separate administration handler uses it for `peekProjectBinding`. The read-only check in this particular permit applies to `write`, not `binding-read` (`apps/server/src/memory/MemoryAccess.ts:24`, `apps/server/src/mcp/toolkits/memoryAdministration/handlers.ts:59`).

The handler also requires the memory capability and live reauthorization, maps refusal to `unavailable`, and for thread calls composes a conversation-run permit with the credential permit (`apps/server/src/mcp/toolkits/memory/handlers.ts:86`, `apps/server/src/memory/MemoryService.ts:2531`). `memoryAccessPermit` is repeatable: it tests the original scopes and invokes live caller and reauthorization on execution (`apps/server/src/memory/MemoryAccess.ts:42`). This is a second fence, not merely a one-time tool-list filter.

## Captured ceilings: schedules, dispatches and children

Ceilings are `none`, `read`, `read_write`, ordered in that sequence. Missing `memory:read` captures `none`; read alone or a read-only capture yields `read`; read plus write on a writable destination yields `read_write`. Policy readiness, environment allowance, destination read-only status and dispatch scopes can narrow the result. A null ceiling means an ordinary user start (`read_write` before narrowing), while undefined legacy task metadata means `none` (`apps/server/src/memory/MemoryAccess.ts:58`, `apps/server/src/memory/MemoryAccess.ts:98`).

The server captures the actual scopes and reauthorizes them before persistence; absent scopes or reauthorization produces `none`. Public task metadata cannot supply a non-`none` grant (`apps/server/src/auth/RpcAuthorization.ts:511`). The migration gives both `scheduled_tasks.memory_grant_ceiling` and `remote_dispatches.memory_grant_ceiling` a non-null `none` default, including existing rows (`apps/server/src/persistence/Migrations/101_MemoryTaskGrantCeiling.ts:7`).

MCP schedule creation captures and saves the calling authority; scheduled runs carry the saved value, and missing captured value becomes `none`. Routine work is forcibly `none` (`apps/server/src/mcp/OrchestratorMcpService.ts:1729`, `apps/server/src/scheduledTasks/ScheduledTaskService.ts:696`, `apps/server/src/scheduledTasks/ScheduledTaskService.ts:1066`). Delegation captures the active caller's ceiling and passes it to the child/review continuation; a missing follow-up value is `none` (`apps/server/src/mcp/OrchestratorMcpService.ts:1965`, `apps/server/src/mcp/OrchestratorMcpService.ts:1994`, `apps/server/src/orchestration-v2/goat/SubagentFollowupArtifacts.ts:49`). Delegated child transcripts themselves are excluded from automatic user-memory summaries; the parent summary captures what lasts (`apps/server/src/memory/memorySourceScan.ts:11`).

For outside remote thread launch, forwarded metadata is accepted only from an authenticated outside client, and is compared against live captured destination authority; a forwarded ceiling above it is refused. A missing forwarded value is captured from the caller; missing committed policy fails closed (`apps/server/src/mcp/ThreadLaunchMcpService.ts:134`, `apps/server/src/mcp/ThreadLaunchMcpService.ts:237`). **UNVERIFIED:** every remote-dispatch creation and retry path beyond these fences has not been individually traced.

## Bots, channels, OAuth and read-only callers

A channel task's session ceiling is the lower of its recorded ceiling (missing means `none`) and the requester's current grants. Slack and iMessage requester lookup re-resolves the linked external identity and intersects current scopes with the intake snapshot; removal, reassignment, or revocation cannot widen the original grant (`apps/server/src/channels/channelDispatchAuthority.ts:15`, `apps/server/src/channels/channelDispatchAuthority.ts:43`, `apps/server/src/channels/channelDispatchAuthority.ts:60`). Paused-origin and routine workers receive `none` (`apps/server/src/channels/channelDispatchAuthority.ts:141`).

For the bot's explicit memory search, each read obtains current viewer scopes via `viewerNow`; failures become an empty list. Search separately checks live `memory:read`, enabled memory and local readiness, then supplies a repeatable authorization callback that rechecks live scopes. A conversation-policy permit is also checked; errors skip GOAT memory. The batch rechecks policy before delivery and replaces GOAT-memory lines with the local result if the permit is invalidated (`apps/server/src/channels/ChannelReceptionService.ts:453`, `apps/server/src/channels/channelConversationMemory.ts:15`, `apps/server/src/channels/channelConversationMemory.ts:69`). This is the connecting person's live access, not a bot-wide inherited memory grant.

OAuth advertises `memory:read` and `memory:write` as separate scopes, and derives the MCP memory capability from either; the individual operation still requires its own scope (`apps/server/src/auth/McpOAuth.ts:64`, `apps/server/src/auth/McpOAuth.ts:610`, `apps/server/src/mcp/toolkits/memory/handlers.ts:101`). Outside MCP reauthorization reads the active session's live scopes; revoked, replaced, expired or insufficient sessions fail (`apps/server/src/auth/McpClientAuthority.ts:1`, `apps/server/src/auth/McpClientAuthority.ts:24`). Thread MCP credentials also check the recorded memory policy, live caller, scope, read-only state and credential generation on reauthorization (`apps/server/src/mcp/McpSessionRegistry.ts:409`). A read-only destination narrows a captured read-write grant to read and blocks memory writes (`apps/server/src/memory/MemoryAccess.ts:77`, `apps/server/src/memory/MemoryAccess.ts:47`). **UNVERIFIED:** complete OAuth consent/default scope selection for every client-registration flow.

## Global conversation setting and what pause blocks

The web UI calls the setting:

```text
Use GOAT memory in conversations
```

Its exact description is:

```text
While paused, agents cannot read or save GOAT memories in this environment. Messages from this period are excluded from future summaries. A request that was already being sent when you paused may still finish.
```

The switch controls `conversationMemoryEnabled`; its decoded default is `true`. `enableAgentMemoryAccess` and the separate summary-generation setting `memoryEnabled` also default `true` (`apps/web/src/components/settings/MemoryGenerationSettings.tsx:78`, `packages/contracts/src/settings.ts:1180`). The provider's committed effective allowance is the conjunction of conversation enabled and agent access enabled, and policy starts unready/denied until published (`apps/server/src/memory/MemoryProviderPolicy.ts:36`). The worker resolves a memory model only when both `memoryEnabled` and `conversationMemoryEnabled` are on (`apps/server/src/memory/MemoryWorker.ts:107`). Summary admission fails while paused, and its generation check invalidates an admitted summary after any off/on cycle (`apps/server/src/memory/conversationMemoryPolicy.ts:28`).

The pause is a conversation control: its visible promise is about agents and future summaries, not deletion of already saved memories or a claim that all administrative APIs are unavailable. Non-thread MCP calls get the credential permit without the conversation-run permit (`apps/server/src/mcp/toolkits/memory/handlers.ts:114`). Exact independent administrative behavior during pause is **UNVERIFIED**.

## Pause boundaries, channel origins and exclusion after resume

Policy rows record monotonically ordered generations and an `after_sequence` boundary. On a change only, the boundary is the maximum of the latest event sequence and previous boundary; with no row the effective value is enabled (`apps/server/src/memory/conversationMemoryPolicy.ts:8`, `apps/server/src/persistence/Migrations/186_ConversationMemoryPolicy.ts:6`). At channel acceptance, `channel_inbox.conversation_memory_enabled` snapshots the current value, defaulting to 1; a paused origin or sender is recognized later even after resume (`apps/server/src/persistence/Migrations/186_ConversationMemoryPolicy.ts:19`, `apps/server/src/channels/channelAcceptInput.ts:150`, `apps/server/src/channels/channelMessageMemory.ts:6`). A paused channel input gets no bot conversation-memory permit (`apps/server/src/channels/ChannelReceptionService.ts:1061`).

A trigger persistently marks `(thread_id,message_id)` for every message update during pause, preserving identity even if an intermediate revision is compacted; thread deletion clears these entries (`apps/server/src/persistence/Migrations/187_ConversationMemoryExcludedMessages.ts:11`, `apps/server/src/persistence/Migrations/187_ConversationMemoryExcludedMessages.ts:23`). Channel forwarding explicitly records deterministic message IDs before dispatch if the origin or sender was paused, including delayed dispatch after resume (`apps/server/src/channels/channelMessageMemory.ts:60`). Migration backfills paused intervals, channel launches and follow-ups, and conservatively marks messages spanning incomplete compacted pause windows (`apps/server/src/persistence/Migrations/187_ConversationMemoryExcludedMessages.ts:37`, `apps/server/src/persistence/Migrations/187_ConversationMemoryExcludedMessages.ts:58`, `apps/server/src/persistence/Migrations/187_ConversationMemoryExcludedMessages.ts:74`, `apps/server/src/persistence/Migrations/187_ConversationMemoryExcludedMessages.ts:106`).

The source scan marks a message paused either by its durable excluded ID or by the policy interval at its event sequence. It collects excluded message IDs and run IDs, associates queued/steered user input to runs even if they start after resume, and propagates exclusion through restart/quota continuation ancestry; it filters those IDs and runs before choosing settled current user and completed assistant messages for summaries (`apps/server/src/memory/memorySourceScan.ts:58`, `apps/server/src/memory/memorySourceScan.ts:117`, `apps/server/src/memory/memorySourceScan.ts:161`, `apps/server/src/memory/memorySourceScan.ts:190`). Conversation-run tool admission similarly rejects a paused generation, excluded input, paused contributing input or broken/too-long continuation ancestry, and checks generation again (`apps/server/src/memory/conversationRunEligibility.ts:6`). This prevents a resumed edit, queued prompt or late assistant response from laundering paused content into a later summary or tool-enabled run.

## Port notes

- Reproduce the individual tool requirements, live reauthorization, capability and source/binding distinction; never let a file path bypass those checks. Preserve captured ceilings and default unknown/legacy delegated authority to `none`.
- Reproduce policy epochs and run/input provenance across asynchronous delivery, pause/resume, remote dispatch, queued channel messages, edits and continuations. A markdown-only design needs durable exclusion metadata and atomic/fenced updates equivalent to the cited SQL trigger and transactions.
- The storage representation and indexing can change to files; access and pause semantics are behavior constraints, not an instruction to reproduce SQLite tables. Raw source access additionally has owner-side authorization documented in `v1-search-forget-summary.md`.
- Open: **UNVERIFIED** full remote-dispatch retry matrix, OAuth consent defaults, and all standalone administration behavior while paused. Verify each before claiming full parity. No code or runtime tests were run; this is source research only.
