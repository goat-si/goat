# MCP parity with GOAT 1 and T3 (lane mcp-parity-t3)

Owner request 2026-12-04: make GOAT 2's agent control plane (the `/mcp` endpoint: `goat_describe` + `goat_call`,
catalog, dispatch, permissions) at least as good as GOAT 1's and take the best ideas of T3 Code's MCP, without changing
the two-tool design (two tools, `resource.verb` paths, Lisp-style one-line signature, `ok | error | needs_human`).
This page is the audit and the roadmap. Branch `goat2_mcp_parity_t3`.

Pins: GOAT 2 `origin/goat2` `229bc285496`; GOAT 1 `/Users/jun/Developer/goat` dev `7514fe58d14`; T3 Code
`efbd62a7a70` (MIT, `LICENSE:1-13`; ideas only, no code lifted). GOAT 2 paths are relative to
`crates/goat2-host/src/` unless they start with `crates/`, `docs/` or `apps/`. GOAT 1 paths start with `apps/` or
`packages/` of the GOAT 1 repo. Source reading only: nothing in this page was run.

## 1. Reading and messaging another thread (owner P0)

Owner instruction 2026-12-04: "reading another thread must be possible from any thread".

GOAT 1 decides per operation, not by parentage:

- **Reads** (`thread.read`, `thread.status`, `thread.wait`, `thread.list`, `thread.search`) use
  `readsOrReachesHost` (`apps/server/src/mcp/toolkits/orchestrator/handlers.ts:235`, `:242`, `:269`, `:290`;
  `apps/server/src/mcp/toolkits/thread/handlers.ts:139`; wrapper `apps/server/src/mcp/McpToolAccess.ts:351`). A local
  target needs only an existing, undeleted thread (`apps/server/src/mcp/OrchestratorMcpService.ts:705-735` for read,
  `:3578-3590` for status, `:3513-3514` for wait). No child check, no caller liveness check for local reads.
- **Send and interrupt** use `writesThreads` (`handlers.ts:260`, `:281`; `McpToolAccess.ts:460-486`): the client
  must not be read-only (`McpToolAccess.ts:106-113`), a thread caller must hold a live run
  (`OrchestratorMcpService.ts:660-667`), and the target's runtime and interaction modes may not exceed the caller's
  (`McpToolAccess.ts:470-482`, rechecked under the orchestrator lock; `OrchestratorMcpService.ts:3431-3433`, `:3611-3613`).
  A send to another thread also needs the `threads.launch` permission of the caller's profile
  (`OrchestratorMcpService.ts:3449`). No child check. Workers (task children) follow the same rules.

| Operation, local target that is not the caller's child | GOAT 1 | GOAT 2 at `229bc285496` | GOAT 2 after this lane |
|---|---|---|---|
| `thread.read` | allowed | `not_your_child` (`core/mcp_ops.rs:4904-4922` via `own_child_or_launch`, `core/mcp_ops.rs:791-813`) | allowed (slice S1) |
| `thread.status` | allowed | `not_authorized` (`mcp/remote_dispatch.rs:3573-3603`) | allowed (S1) |
| `thread.wait` | allowed | `not_your_child` (`core/mcp_ops.rs:5328`) | allowed (S1) |
| `thread.turn_diff` (GOAT 2 only; "same caller check as read") | n/a | `not_your_child` (`core/mcp_ops.rs:4801`) | follows read (S1) |
| `thread.list`, `thread.search` | any thread | any thread (`core/mcp_ops.rs:5083-5190`, `:8962-8982`) | unchanged |
| `thread.send` | allowed with the write gates above | `not_your_child` (`core/mcp_ops.rs:4556`) | allowed with the same gates (S2) |
| `thread.interrupt` | allowed with the write gates | `not_your_child` (`core/mcp_ops.rs:5432`) | unchanged in S1/S2; GOAT 1 parity row in P2 backlog |
| `thread.stop`, `thread.organize`, `queue.*`, `thread.fork`, `task.cancel` | per-operation rules | child only | unchanged (not asked; each is its own decision) |
| `task.read`, `thread.diff`, `workspace.*`, `worktree.list` (reads that are not the thread itself) | per-operation rules | owner only (`core/mcp_ops.rs` `task_read`, `mcp/part5_ops.rs:912`, `core/mcp_ops.rs` `workspace_root`) | unchanged: file and task access are separate decisions |
| outside MCP client (no thread) | read any; write within its token ceiling | ownership bypassed, ceiling enforced (`core/mcp_ops.rs:791-813`, `:4556-4568`) | unchanged |
| remote target (`host`) | read/status/wait/send through the remote host's own checks | read: origin binding or `RemoteThreads` grant (`mcp/remote_dispatch.rs:5499-5541`); status: origin binding only (`:5544-5554`); wait: `not_supported` (`core/mcp_ops.rs:5320-5326`) | unchanged; remote status and wait are P2 backlog rows |

What S2 keeps from GOAT 2 and adds from GOAT 1 for a send to a thread that is not the caller's child or launch:
the caller identity is already proven by its grant and live run (`core/mcp_ops.rs:4050-4110`, the GOAT 1 liveness
rule); the target's runtime mode is checked against the caller's own runtime mode under the target's actor (the same
`InputWithCeiling` path outside clients use; it checks runtime mode only), archived threads and archived bots refuse
(GOAT 1 `apps/server/src/orchestration-v2/ThreadManagementService.ts:1320`, `:1393`), an agent send to a finished
review child refuses whoever sends it (GOAT 1 `ThreadManagementService.ts:1347`), a keyed retry of a delivered send
still answers with the first delivery, the message records `senderThreadId` (the UI names the sender:
`apps/web/src/v1/components/chat/TimelineSentByLabel.tsx:79-87`), and the send neither takes the caller's child budget
nor registers a child round (those stay for the caller's own children, `core/mcp_ops.rs:4640-4710`). A Plan-mode
caller keeps GOAT 2's stricter rule: every `thread.send` from Plan mode is refused (`mcp/mod.rs:1130-1140`,
`:2729-2731`); GOAT 1 lets a Plan caller send to a Plan target (`resolveInteractionMode`). Widened reads keep the
client-token redaction every MCP result gets (`mcp/mod.rs:1774`).

How S1 waits on a thread the caller does not own: `thread.wait` only watches it (`Host::wait_run_end` in
`core/mcp_ops.rs`). It subscribes to the thread's live lines and returns at its next `run.finished`; it never registers
a waiter keyed by the caller's run, because such a waiter takes the result in place of the parent's wake
(`core/actor.rs` `child_result`) and is stopped with the caller's run (`stop_wait_children`). The caller's own
children and launches keep the old waiter path. A thread cannot wait on itself (`invalid_params`).

S2 (this slice) admits a send to a thread that is not the caller's child or launch in `thread_send` (`core/mcp_ops.rs`):
the target's actor checks the caller's runtime mode and that the target is not archived under the card's write lock
(`core/actor.rs` `write_on_card`; the archived check applies to every agent admission with a ceiling, outside clients
and peer sends included, as GOAT 1 refuses agent sends to archived threads for every sender), a missing caller card
fails closed, a thread cannot send to itself (`not_allowed`), and such a send skips the child budget, the child round
and the scheduled-task mark. The caller's ceiling is checked against the target card and against the mode the running
turn started with (a card change applies from the next run), for every ceiling admission. Only the target's parent or
launcher (or a person) undoes a person's Stop: another thread's message to a held or stopping thread is refused
(`thread_not_sendable`, GOAT 1 `ThreadManagementService.ts:1261`). With no `mode`, another thread's message steers
(GOAT 1 `ThreadSendMode.ts:13`). Not done, on purpose: GOAT 1 refuses an agent's send to a finished review child
(`ThreadManagementService.ts:1347`); GOAT 2 keeps no task role on a thread (the role only prefixes the task prompt,
`task_with_role_prefix` in `core/mcp_ops.rs`), so that rule needs the role persisted first (backlog P3). GOAT 1 also
claims a permission-profile admission for a target with no runs (`OrchestratorMcpService.ts:3463-3489`); GOAT 2 has
no profiles, so foreign sends have no admission cap beyond the run scheduler (backlog P2).

S6 (owner item 2026-12-04) is in: `Projects::place` and `Projects::containing` (`crates/goat2-host-projects/src/projects/service.rs`)
choose the project from an explicit `projectId`, else from the registered project whose root holds `cwd` (innermost;
a linked Git worktree counts as its main checkout), else, only when no `cwd` was given, the caller's project. A
`projectId` whose project does not hold `cwd` while another registered project does is `invalid_params` naming
both. Local `thread.launch` (`mcp/remote_dispatch.rs` `thread_launch`), the target host of a remote launch
(`execute_remote_launch`) and `task.create` (`core/mcp_ops.rs` `thread_start`) all use it. A remote worktree launch
with neither `cwd` nor `projectId` is refused when the target host's default folder is not a Git repository. The
local launch result carries `cwd`, the folder the new thread works in (its worktree once prepared). GOAT 1 has no
`cwd` on `thread.launch` (project = `projectId` or the caller's, `apps/server/src/mcp/ThreadLaunchMcpService.ts:377-389`)
and no MCP path to move a thread to another project (`thread.update`: "Workspace and branch changes are unsupported",
`packages/contracts/src/agentSurface/entries/thread.ts:219`), so a `thread.move_project` path is not GOAT 1 parity:
decided not to build it in this lane (backlog P3 proposal). The sidebar groups a project-less thread by the folder of
`engine.cwd` (`apps/web/src/v1/seam/goat2/sidebar/ThreadSidebarList.tsx:145-149`), which is why a remote thread with
no project there showed as "lidgeai".

S3 (describe accuracy) is in: `goat2_host_mcp_catalog::shapes` (`crates/goat2-host-mcp-catalog/src/shapes.rs`) renders
each structured argument's shape (`{instanceId?, model, options?: [{id, value}], providerInstanceId?}`, enums as
`"a"|"b"`, unions with `|`), which path detail returns as `argumentShapes` beside the unchanged one-line signature;
an argument error from `goat_call` adds `details.argument` (a dotted path such as `modelSelection.options`) and
`details.expectedShape`, except for `screen.run` and `code.run`, which never echo what was sent. An unknown
`detail` names `names, summary or full`. `thread.read`'s schema lists every argument its decoder takes (`view`,
`tail`, `afterPosition`, `runLimit`, `maxCharsPerItem`; `beforePosition` as an alias of `before`), `thread.send`
says `message` is accepted as `text`, and `task.create`'s guide states the `continueFrom` rule and the
`thread.send` path for any other follow-up. A catalog test checks that every example fits its own schema.

Deliberate differences from GOAT 1, kept: GOAT 2 has no per-profile `threads.launch` permission store yet (the
catalog's `capability` gate and the outside-client token ceiling cover it); Plan-mode callers cannot send at all;
interrupt, stop and organize stay child-only until the owner asks; remote status and wait stay as they are.

Where "Sent from another thread" comes from today: the label is the UI's fallback for a message with no recorded sender
thread (`TimelineSentByLabel.tsx:23-24`, `:87`). In GOAT 2 the host records no sender for outside-client sends
(`core/mcp_ops.rs:4731`), so a coordinator that calls GOAT 2's MCP with a client token shows up this way; a local
`thread.send` from a thread records `senderThreadId` and shows the sender's title instead. Which other host-made
inputs (`core/pr_watch.rs:511`, `core/handoff.rs:927`) reach that label was not traced.

## 2. GOAT 1 parity of the whole surface

GOAT 1 registers 311 paths, GOAT 2 153 paths plus 30 aliases. 198 GOAT 1 paths have no GOAT 2 path or alias of the
same name; 70 GOAT 2 names are GOAT 2 only (mostly v1 tool-name aliases and GOAT 2 domains: `machine.*`, `code.run`,
`bot.*`; `remote_update.*` was removed on 2026-12-08).

### 2.1 Behaviour of the two tools

| Area | GOAT 1 | GOAT 2 | Verdict | Plan |
|---|---|---|---|---|
| Result envelope `ok / error {code, reason, message, retryable} / needs_human {handoff}` | `packages/contracts/src/agentSurface/envelope.ts:6-30`, `:53-89` | `mcp/extra_dispatch.rs:983-1010`, `mcp/mod.rs:1116-1127` | same | none |
| Retry safety classes | retryable from transient class and dedup (`envelope.ts:383-407`) | explicit `nothing_ran` / `releases_key` classes (`mcp/failure_classes.rs:8-78`, `mcp/mod.rs:340-374`) | GOAT 2 better | none |
| Idempotency keys | same key + args replays, other args refused (`entries/thread.ts:616`) | (thread, path, key) digest, durable, 24 h, `idempotency_mismatch` (`mcp/keys.rs:24-69`, `:437-483`; `mcp/mod.rs:386-392`) | same | none |
| `operation.wait` | 60 s default, 300 s max (`apps/server/src/mcp/toolkits/agentSurface/operations.ts:26`, `:53-63`) | same bounds (`mcp/operations.rs:20-22`, `:492-524`) | same | none |
| Signature | arrays, enums and one nested level on path detail (`packages/contracts/src/agentSurface/signature.ts:105-141`) | top-level keys only (`mcp/mod.rs:1077-1089`) | GOAT 2 worse, P2 | S3 |
| Invalid `detail` | refused (`toolkits/agentSurface/tools.ts:167-171`) | "Invalid detail", no allowed values (`mcp/describe.rs:393-396`) | GOAT 2 worse, P3 | S3 |
| Unknown path in `goat_describe` | turns into a search (`toolkits/agentSurface/describe.ts:316-327`) | `not_found` with nearest paths (`mcp/describe.rs:685-714`) | GOAT 2 worse, P2 | S4 |
| Unknown path in `goat_call` | `not_found/unknown_path` naming the path, suggests search (`toolkits/agentSurface/handlers.ts:39-49`) | `invalid_request/unknown_path` "Unknown path" (`mcp/mod.rs:1790-1797`) | GOAT 2 worse, P2 | S4 |
| Default path detail | outside clients full, thread callers summary (`describe.ts:260-268`, `:284-300`) | summary for everyone (`mcp/describe.rs:393-397`) | GOAT 2 worse, P3 | S4 |
| Search `limit` above 50 | refused (`tools.ts:173-176`) | zero refused (`mcp/describe.rs:425-429`), above 50 clamped (`:598-603`) | different, P3 | S4 |
| Unknown `resource` filter | refused (`describe.ts:179-187`) | empty result (`mcp/describe.rs:501-523`) | GOAT 2 worse, P3 | S4 |
| Search order | tier, then matched words, then score (`toolkits/agentSurface/search.ts:119-165`) | tier, then score (`mcp/describe.rs:544-585`) | different, P3 | backlog |
| `available.now` | served, host, scope, permissions, profile (`apps/server/src/mcp/toolAvailability.ts:66-116`) | outside-client policy and worker-only `thread.report_result`; otherwise true (`mcp/describe.rs:30-57`) | GOAT 2 worse, P2 | backlog |
| Remote `goat_describe {host}` | forwarded (`toolkits/agentSurface/hostDescribe.ts:101-123`) | refused (`mcp/describe.rs:430-438`) | GOAT 2 missing, P2 | backlog |
| Description budget | 400 chars / 1,500 bytes (`descriptionBudget.ts:1-9`) | compact signatures, no budget test found (`mcp/mod.rs:1091-1114`) | unverified, P3 | backlog |

### 2.2 Catalog entries

| Path | GOAT 1 | GOAT 2 | Verdict | Plan |
|---|---|---|---|---|
| `thread.read` schema | `view`, `tail`, positions (`entries/thread.ts:171-204`) | struct accepts `view`, `tail`, `afterPosition`, `runLimit`, `maxCharsPerItem` (`crates/goat2-host-api/src/api/mcp_args.rs:132-151`); catalog schema lists only `threadId`, `host`, `before`, `limit` with `additionalProperties: false` (`mcp/registry.json:776-811`) | GOAT 2 worse (describe hides working arguments), P1 | S3 |
| `thread.send` schema | `message`, modes `auto/queue/steer/restart` (`entries/thread.ts:236-283`) | struct takes `text` with alias `message` (`mcp_args.rs:106-116`), catalog advertises `text` only and "child only" (`mcp/registry.json:659-709`) | GOAT 2 worse, P1 | S2 (scope text), S3 (schema) |
| `thread.launch` `modelSelection` | n/a | at `229bc285496` the catalog said only "object"; `adac622848e` (lane `goat2_task_target_alias`) added the nested schema, an example and the `providerInstanceId` alias (`mcp/catalog/remote_dispatch.json`, `crates/goat2-host-api/src/api/mcp_model_target.rs`) | fixed on `goat2` | none |
| `task.create` `target` | both option shapes documented (`entries/task.ts:14-25`) | decoder takes map or array (`crates/goat2-contracts/src/mcp_ops.rs:177-253`); `adac622848e` documents both shapes and the `instanceId` alias | fixed on `goat2` | none |
| `task.create` `continueFrom` | rule in the guide (`entries/task.ts:14-25`) | rule only at run time (`core/mcp_ops.rs:1330-1342`) | GOAT 2 worse, P2 | S3 |
| `task.create` remote `remote.cwd`, `interactionMode` | accepted (`entries/task.ts:5-27`, `:60-67`) | not in schema (`mcp/catalog/remote_dispatch.json:66-123`) | GOAT 2 missing, P2 | backlog |
| `surface.screen_run` | `entries/screen.ts:5-26` | `screen.run` (`mcp/registry.json:1879-1896`) | mapped | none |
| `host.cordon/uncordon/drain` | `entries/host.ts` | `machine.cordon/uncordon/drain` | mapped | none |
| `preview.*` (35) | `entries/preview.ts` | browser tabs in `screen.run` | mapped | none |
| `pending_request.list/read/respond` | `entries/pending_request.ts:4-102` | `decision.list/read/answer` cover decisions only (`mcp/registry.json:1685-1831`) | fixed: `pending_request.*` adapter over `decision.*` (`goat2_p5_15_pending_request`); approvals stay person-only | none |
| receipts: `queue.receipt`, `queued_run.receipt`, `origin.report_receipt`, `thread.lifecycle_receipt` | `entries/lifecycle.ts:113-148`, `entries/origin.ts:53-67` | replay of the same key only | GOAT 2 missing, P2 | backlog |
| `origin.report_wait`, `resolve_binding`, `bound_delete(_receipt)`, `force_stop` | `entries/origin.ts:73-212` | none | GOAT 2 missing, P2 | backlog |
| `thread.watch`, `watch_list`, `update`, `configure`, `configuration_read`, `retry`, `delete`, `create_many`, `reschedule`, `transfers`, `handoff_host`, `replication_set`, `checkpoint_*` | `entries/thread.ts`, `entries/lifecycle.ts` | partly covered by `thread.organize`, `thread.launch`, `thread.unwatch` | GOAT 2 missing, P2/P3 | backlog |
| `background.wait`, `message.show`, `surface.eval`, `workflow.stop`, `acp_session.list`, `provider_session.*` | `entries/background.ts`, `message.ts`, `surface.ts`, `workflow.ts` | none | GOAT 2 missing, P3 | backlog |
| feature domains: `hub.*` 16, `channel.*` 15 (tasks, bot home), `memory.*` 13 (GOAT 2 has 7 + `memory_*` aliases), `pull_request.*` writes 18, `provider.*` login/sync 12, `cloud_agent.*`/`cloud_machine.*` 9, `goal.*` 6, `note.*` 6, `ssh.*` 6, `connection.*`/`host_link.*` 6, `browser_claim.*`/`browser_site_note.*` 4, `storage.*`, `fallback_chain.*`, `permission_profile.*`, `pull_request_guide.*`, `repository.snapshot`, `worktree.diff_*`, `host.process_history/resource_history`, `environment.preferences_update` | `packages/contracts/src/agentSurface/entries/*.ts` | not in GOAT 2 | feature gaps, owned by the feature lanes, P3 here | backlog |

## 3. T3 Code ideas

| Idea | T3 | Decision | Where |
|---|---|---|---|
| (a) say which `detail` values exist | n/a (seed from a live caller) | adopt | S3, `mcp/describe.rs:393-396` |
| (b) nested argument shapes | compact per-tool JSON Schema on demand, one 8,000-byte budget per deferred-proxy search response, schemas dropped past it (`apps/server/src/mcp/McpToolExposure.ts:18-20`, `:116-141`; `advertisedJsonSchema.ts:86-134`) | adapt: full path detail already returns `inputSchema` (`mcp/describe.rs:69-77`); make the schemas match the decoders, render one nested level in the signature (GOAT 1 rule), and name the argument and its expected shape when decoding fails. The two `options` shapes stay (shared wire/storage type `ModelSelection`); `adac622848e` already documents both and accepts each provider-field spelling as an alias | S3 |
| (c) cross-field rules visible before the call | tool descriptions (`toolkits/orchestrator/tools.ts:92-108`) | adopt as guide text (`continueFrom` needs `role: review`; for any other follow-up send to the child) | S3 |
| (d) a few hot tools listed with full schemas, the rest deferred | `McpToolExposure.ts:5-16`, `:143-155` | reject: more listed tools changes the two-tool contract (owner decision if ever wanted); the two-tool listing already defers everything | none |
| (e) continue the same worker for a non-review follow-up | send to a finished child starts a fresh task (`toolkits/orchestrator/tools.ts:289-295`) | already in GOAT 2: `thread.send` to an own idle child registers a new child round (`core/mcp_ops.rs:4657-4710`); only describe does not say so. Adopt the guide text | S3 |
| tool failure analytics | per-thread failure codes, 10 min, 256 threads (`apps/server/src/mcp/ToolFailures.ts:1-55`) | reject: GOAT 2 failure classes already carry retry safety | none |
| declarative access per handler | `McpToolAccess.ts:123-165`, `:444-485` | adapt later: a test that every catalog path has an authorization decision | backlog P3 |
| thread-not-found hints | `threadAccess.ts:37-103` | adapt later, only for threads the caller may read | backlog P3 |

## 4. Slices

One branch, one small landable slice per cycle, in this order. Every Rust slice: failing-first host-handler tests,
focused `cargo test -p goat2-host <filter>`, clippy, fmt, ratchets, then READY to the desk.

| Slice | Class | What | Review |
|---|---|---|---|
| S1 | permissions (C4) | `thread.read`, `thread.status`, `thread.wait`, `thread.turn_diff` accept any local thread for thread callers and workers; catalog guides say so | full terra review |
| S2 | permissions (C4) | `thread.send` to any local thread with the GOAT 1 write gates of section 1 | full terra review |
| S3 | describe (C3) | accurate schemas for `thread.read` and `thread.send`; nested signature on path detail; allowed `detail` values; cross-field and follow-up guide text; decode errors name the argument and its expected shape; a test that every catalog example passes the router's validation | light check |
| S4 | describe/call recovery (C3) | unknown describe path searches; unknown call path answers `not_found/unknown_path` naming it; `limit` above 50 and unknown `resource` refused; outside clients get full path detail by default | light check |
| S5 | docs | `docs/structure/30_wire.md` MCP section and the built-in MCP guide text match the code | light check, self-landed |
| S6 | launch placement (C3) | owner item 2026-12-04: `thread.launch` files a thread with an explicit `cwd` under the caller's project (`mcp/remote_dispatch.rs:1927-1933` at `e2b0bef5809`; thread `thr_6d85b0c8c2504844ab312ebaa41e5ec3`). Without `projectId`, use the registered project whose root holds `cwd` (longest match), the caller's project only when `cwd` is absent, and refuse a `projectId` that disagrees with `cwd`; same for `task.create` if it inherits the same way; remote launch resolves on the target host and refuses early when a worktree is asked for but neither `cwd` nor `projectId` names a repository; guide text says how project and `cwd` are chosen; check what the card and the launch result show for the worktree path; decide (not build) whether a move-to-project path belongs here, with GOAT 1 `file:line` | full terra review (decides where work runs) |

Status 2026-12-04: S1, S2, S3 and S6 landed together as `41398ecfb23` after their reviews (S1 two rounds plus a confirmation round, S2 two rounds plus a confirmation round on the last fixes, S6 two rounds plus a confirmation round, S3 light check plus confirmation; all APPROVE). The guide text and the `30_wire.md` part of S5 landed with them. S4 (describe and call recovery) landed as `3b1189b1f5e` with its `30_wire.md` line (light check plus two confirmations, APPROVE; no ratchet raise, the helpers live in `goat2-host-mcp-catalog`). Every slice of section 4 has landed. The rows this lane did not fix are in `docs/backlog/P2.md` (section "Agent MCP surface") and `docs/backlog/P3.md`; the three review follow-ups once marked in-lane are open there, because their fixes grow the `goat2-host` facade.

Wave 2 (`docs/lanes/PART_HOT_W2.md`): W2-catalog moves `mcp/catalog/`, `mcp/registry.json` and `mcp/catalog.rs`;
W2-ports and W2-mcp later split `mcp/mod.rs`, `mcp/describe.rs`, `mcp/extra_dispatch.rs` and `mcp/remote_dispatch.rs`.
S1 and S2 change `core/mcp_ops.rs` and `mcp/remote_dispatch.rs` bodies and a few catalog strings; S3 and S4 change
catalog JSON, `mcp/describe.rs` and `mcp/mod.rs`. Each slice rebases on `origin/goat2` before Build, edits a moved file at
its new home, and stops and reports if a W2 lane is mid-move on the same file.

## 5. NOT RUN

Builds, tests and live MCP calls for this audit. GOAT 1 worker-specific and remote send paths were read, not run.
Approval prompts (`needs_human`) and handoff persistence were compared by shape only.
