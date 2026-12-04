# 040 — WP4 completes operations, log-owned actions and real guide generation

**Before:** WP2 has real summary/detail providers; WP3 verifies fake-only contract reads, links and
internal watch foundations while production Inner.forge is unavailable. **After:** the real helper
is installed and every 004 operation has a real producer/consumer/test; public watches include
automatic creation; commit/push/create work; merge/close/action decisions reconstruct solely from
goat.jsonl; Guide starts or joins a real head-bound coding run.

WP4 cannot enter P until the bound `p5p-projects-landed` decision supplies P5-P's actual landed
origin/goat2 head containing `crate::projects::Projects`. WP1-WP3 can proceed independently. The
adapter is never compiled against an absent module and no replacement project service is invented.

## Complete operation producer map

- **MODIFY** `apps/forge-helper/src/{protocol,server,validation,drivers/registry}.ts`: implement
  every 004 read/write with strict closed inputs, typed results, cancellation and byte checks. Add
  `pr.diff`, `pr.diffPaths`, `pr.file`, `pr.fileRevisions` with cursor/commit/path/revision
  mapping to v1 `PullRequestProvider.ts:458-505`. Set outer request/response caps to 64 MiB and
  enforce raw 4,000,000 body / 8,000,000 GitLab list / **10,000,000-byte diff** caps.
- **NEW** `apps/forge-helper/src/host/gitActions.ts`: adapt v1 `GitManager.ts` push
  (:1918-2009), create (:2070-2087), stack (:2783-2814) and clone/publish on WP2's real
  `SourceControlHost` process/git interface. Preserve staging/hooks/progress, detached/default
  guards, pushRemote/upstream, fork head/base and existing PR behavior. No shell interpolation or
  credential in argv/URL/config.
- **NEW** `crates/goat2-host/src/forge/cache.rs`: implement all 004 operation keys/TTLs, with
  identity resolved before cache/flight lookup. MCP read/checks bypass cache and existing flights.
  Failures have zero TTL; writes/push/credential/repository changes invalidate affected generations.
- **NEW** `crates/goat2-host/src/forge/{operations,git,writes}.rs`: dispatch every 004 operation,
  including review-thread/file/diff/path/stats/filter/guide/stack/viewed and clone/publish. Map fixed
  public errors and emit targeted changes. An absent real operation is a review blocker.
- **MODIFY** `crates/goat2-host/src/core/mod.rs`: install the real `HelperBackend` as production
  Inner.forge only now. Run WP2's real local-mock detail through WP3's unchanged public PrGet and
  MCP read before enabling the other operations. WP3's explicit fake backend remains test-only.
- **MODIFY** `crates/goat2-contracts/src/{forge,subscribe,log}.rs` and generated contracts: add
  every 004 command/result/page/omission/cursor type. Git results expose phase/head/PR; writes expose
  completed/refused/unknown and optional observed summary. Include every consumer match/fixture.
- **MODIFY** `crates/goat2-contracts/src/vcs.rs` and `subscribe.rs`: reuse the forge
  `PullRequestRef {host,repository,number}`; add optional `pull_request` to VcsDiff/VcsPatch and
  echo it in DiffList, with generated fixtures. **MODIFY** `checkpoint/mod.rs`: install a
  forge-owned `PrDiffSource {list,patch}` on CheckpointService. DiffScope::Pr without source/target
  is Unavailable; with it, list/patch call 004's diff operations. Patch allows only paths listed for
  that PR (the local-range issued allowlist does not cover PRs), with 10,000,000-byte/truncated rules.
- **MODIFY** `crates/goat2-host/src/ws/mod.rs`: destructure the additive pull_request field on
  VcsDiff/VcsPatch and pass it through changed serve_diff/serve_patch signatures into
  CheckpointService/PrDiffSource. Real WebSocket tests cover both frames, absent source/target,
  identity preservation and PR patch-path allowlisting; this is the required host route from web.
- **MODIFY** `crates/goat2-host/src/mcp/{pull_requests.rs,registry.json,mod.rs}`: register the
  full v1 read 16/write 13 surface. Apply after-read 256 KiB UTF-8-safe clipping with identifiers,
  cursors and omissions. No hidden unavailable tools remain registered.

## Origin viewer-dependent lists have an explicit activation gate

- Implement 004's `origin_viewer_unavailable` contract and exact message through helper, Rust, host,
  MCP and list UI. Before every Origin list or list-backed MCP search, require a supported
  snapshot-bound, email-valued viewer for all/reviewing/authored. No namespace, empty string,
  unbound CLI account or injected-only test viewer satisfies it. Without a producer, make zero Origin
  list calls, keep its visible provider/unreadable reason and preserve other providers' results;
  a mixed MCP search returns those results plus Origin's typed per-provider reason. Only Origin-only
  list/search calls return the top-level typed refusal. Local linked-PR listing, summary/detail
  remain available independently. Do not confuse this verification failure with signed-out state.
- Run all negative activation modes and prove summary/detail/local-link continuity. A positive list
  gate requires a real source and the two-account/rotation/pagination/stale-viewer tests in 004.
  Record the parity limitation and producer gap. Without that source, every-operation acceptance and
  final Origin list/filter parity remain open; only an explicit owner decision could change that bar.

## Every MCP write passes caller policy before provider dispatch

- **NEW** `crates/goat2-host/src/forge/policy.rs`: port v1 `writeHandlers.ts:34-54` and
  `threadAccess.ts:89-101,131-135` for agent-thread callers: require current active process/host/
  run fence, writable credential scope and default (not plan) interaction, from server-issued
  Caller/McpGrant. The owner-approved outside branch is fixed `capability_denied` with “Outside MCP
  clients get PR writes with accounts and client sessions, Part 10.” It applies before reservation,
  request.opened or provider dispatch to every outside write, including guide/merge/close/action.
- **MODIFY** `crates/goat2-host/src/core/mcp_ops.rs`: keep the active process/host/run fence at
  continuation as well as initial dispatch. Plan/read-only/stale-run/missing-scope/external
  refusal tests each prove zero provider/reservation/log calls. Every outside write gets the same
  fixed Part 10 refusal; there is no positive external branch in Part 3.

## Approval facts live only in the thread log

- **MODIFY** `crates/goat2-contracts/src/log.rs`: `RequestOpened` gains optional
  `pull_request_action: PullRequestActionBinding`; one append opens the dock and records decision
  id, thread, canonical PR, operation, non-secret canonical arguments + digest, reviewed head and
  caller policy plus `origin: UserPanel|AgentThread`. `RequestResolved` gains optional `pull_request_action {decisionId, approved}`;
  one append resolves the dock and records approved/declined. New `LogEvent::PullRequestAction`
  records `consumed|dispatched|completed|unknown` plus public result. Add all tags/matches/fixtures.
- **MODIFY** `crates/goat2-contracts/src/log.rs` and `crates/goat2-thread-store/src/fold.rs`:
  `Fold.pull_request_actions` defaults empty and derives pending/approved/consumed/dispatched/
  completed/unknown from these events. Existing nine checkpoint-required keys remain unchanged;
  compacted pre-change logs stay valid. Card projections expose only the PR view's action status.
  Each action also retains `continuationInputId` and `continuationAccepted`. An
  `InputAccepted.pull_request_action_continuation {decisionId}` sets that fact permanently in the
  fold/checkpoint even after normal delivery removes the input from the visible queue.
- **NEW** `crates/goat2-host/src/forge/decisions.rs`: a per-thread serialized coordinator reads
  the current fold, validates exact binding and appends state transitions. There is **no
  forge-actions.sqlite** or other authoritative decision store. A consumed/dispatched event without
  completed returns unknown on retry; it never auto-replays. A completed event replays its public
  result through normal idempotency.
- **MODIFY** `crates/goat2-host/src/core/commands.rs`: on affirmative UI ResolveRequest, append
  the combined request.resolved/action approval, then HostClient's dock callback immediately sends
  the exact action with decision id **only for UserPanel origin**. AgentThread uses its answer wake;
  it never auto-dispatches from a generic UI resolution callback. On restart either origin's PR shows
  an explicit Continue approved action button; no automatic dispatch occurs. Decline/cancel writes
  only the declined/withdrawn outcome.
- **MODIFY** `crates/goat2-host/src/core/actor.rs` resolver: branch on the persisted origin before
  its current generic runless answer-input creation. UserPanel gets no answer input; AgentThread
  reuses that one input with continuation metadata; no other origin can create an action because
  outside writes were refused before request.opened. This suppresses the existing runless wake for
  UI and prevents a second generic wake for agents.
- **MODIFY** `crates/goat2-host/src/mcp/pull_requests.rs`: initial merge/close/action returns the
  dock decision. For a thread caller, the existing agent-decision resolver's answer input is **reused**: its text includes
  the exact continuation instruction and its input.accepted carries the action-continuation metadata.
  No second generic answer wake is created. On startup/replay, approved/not-consumed with
  `continuationAccepted=false` creates that one input; true never duplicates it, including after
  delivery/compaction. This never calls the provider or auto-runs the action. An approved action whose
  one wake did not consume it remains available for explicit PR Continue. Caller policy is checked
  again at continuation.
  An outside caller never reaches this path: policy refuses it before dock/reservation/log/provider
  effects with the Part 10 reason.
- **MODIFY** `crates/goat2-host/src/mcp/mod.rs` before generic reservation comparison/replay:
  recognize agent-thread pull_request merge/close/action by an action-specific reservation.
  Authenticate and apply thread-caller policy before reservation lookup or result disclosure; outside
  callers have already been refused. Compare a canonical copy with **only decisionId removed**;
  operation, canonical PR and every other argument must match the original. The decisionId must
  name that reservation's durable fold action. A no-decisionId retry may observe pending only; the
  exact approved decision may execute; consumed/dispatched returns unknown until completed, and a
  completed result replays only after fresh authorization. Never replay the initial needs_you as a
  terminal result. Generic MCP storage may retain reservation metadata, but action authority remains
  solely the thread log/fold.

Crash tests cover before/after request.opened, request.resolved, consumed, dispatched and completed.
Concurrent approve/action calls make one transition and at most one dispatch. Approved+open after
restart cannot come from a two-store crash: one request.resolved append simultaneously closes the
dock and records approval. Before it the action is pending/unapproved; after it the action is
approved/closed. Missing/mismatched/replayed/declined/stale-head/arguments
and cancel paths make zero provider calls.
  Deliver the continuation, restart and compact before the agent consumes the action:
  continuationAccepted remains true, no second wake appears and explicit Continue still works.
  Drive agent-thread initial pending → approval → same-key continuation through this reservation path. Changed
  target/arguments/decisionId and revoked authorization make zero calls; concurrent UI Continue and
  agent retry consume once; restart/result replay still requires authorization and reads the fold.
  Every outside write, including ordinary/merge/close/action/guide, returns the Part 10 refusal before
  reservation, request.opened or provider effects. UI, agent and explicit Continue approval tests are
  separate and prove the actor/generic answer input and HostClient auto-continuation cannot race.

## Public watches and automatic creation

- **MODIFY** `crates/goat2-contracts/src/subscribe.rs`, host core and MCP: add
  `PrWatch`/`PrUnwatch` and watch/unwatch tools only now. Map real provider detail/checks/
  activity/fingerprint to the WP3 watch snapshot and rerun every policy/termination/crash test.
- **MODIFY** `crates/goat2-host/src/forge/watch.rs`: implement v1 `PullRequestAutoWatch.ts`.
  When project `pullRequestWatchPolicy.autoWatch` allows, a `created` or `agent` link starts an
  automatic watch unless archived, settled, a native/provider subagent or stopped at the latest run.
  Settings failure skips only the watch. Automatic watches wake but do not hold Working; explicit
  watch upgrades preserve progress. Unwatch/merge/close/Stop remove queued wakes as WP3 specifies.

## Guide generation is a real managed run

- **NEW** `crates/goat2-host/src/forge/guide.rs`: port
  `PullRequestReviewGuideService.ts:377-549`. Check enabled/project ownership, fresh detail/head,
  same-head join and head recheck under one claim lock. A new head supersedes; an old run cannot
  persist. Read activity/stack/settings and the exact detached change, invoke structured generation,
  normalize references to real changed files/hunks, then persist only while still owning the head.
- **NEW** `crates/goat2-host/src/forge/project.rs` adapter over P5-P's `crate::projects::Projects`:
  use `Projects::get`,
  `get_by_workspace_root` and `subscribe` through spawn_blocking. `Project.repository_identity
  == None` fails visibly: “Connect this project to its repository to generate a guide.” No fake
  project or unverified remote. Rebase onto/consume the exact P5-P landed head recorded by that
  decision; coordinate the later repository_identity enrichment for the final real generation test.
- **MODIFY** `crates/goat2-contracts/src/card.rs`: additive open `ThreadKind::ReviewGuide` with
  existing parent origin. Host settings resolve `reviewGuide {enabled,model,instructions}` from
  projectSettingsOverrides; validate model/provider at guide start and refuse a missing route.
- **MODIFY** `crates/goat2-host/src/core/` and `providers/mod.rs`: start the guide through normal
  internal worker admission, process tracking, token accounting and shutdown. Restart interruption
  settles failed with no resend hold. Cancel/PR close/replacement settles or compacts the guide
  thread; usage remains counted.
- **MODIFY** `crates/goat2-engine-api/src/lib.rs` and `crates/goat2-contracts/src/capabilities.rs`:
  add `EngineExecutionPolicy::ReadOnlyNeverApprove` on SessionSpec/TurnSettings and an explicit
  `supports_read_only_never_approve` driver capability, default/unsupported for existing drivers.
  **MODIFY** `crates/goat2-engine-codex/` to map it to actual Codex read-only sandbox and
  never-approve turn/session parameters. Codex becomes eligible only after that mapping passes;
  Cursor and every other driver refuse guide generation until they implement equivalent enforcement,
  avoiding Cursor's approval-required autoReview behavior. Any engine request is rejected by the
  driver before host delivery; the host also declines/fails closed as a backstop.
- **MODIFY** `crates/goat2-engine-api/src/lib.rs`, Codex driver and
  `crates/goat2-host/src/{core/actor.rs,core/mcp_ops.rs,mcp/mod.rs}`: add
  `ToolAccess::Disabled` to SessionSpec. Guide startup selects it; Codex receives no GOAT MCP
  endpoint/token/config and the process environment contains no host bearer. No ReviewGuide grant is
  issued. If one is forged/presented, its deny-all policy rejects goat_call, thread.start,
  request.ask and every read/write effect, including runless requests. thread.start also rejects
  ReviewGuide callers explicitly. These are transport and server controls, not prompt instructions.
  The owner has explicitly replaced the earlier dock-visible sentence with lane E's rule: any guide
  approval/question fails immediately with no dock request, and the PR shows “The guide run asked
  for permission; guides only read. Try again or write the guide by hand” with View log. Record this
  exact behavior in docs/parity.
- **NEW** `crates/goat2-host/src/forge/guide_checkout.rs`: validate commits/refs/remotes, fetch
  into a per-run ref, create the hooks-disabled detached checkout and compute the merge base/change.
  Scope cleanup removes only that run's checkout/ref. **NEW** `forge/guide_output.rs`: lift the
  v1 review-guide prompt/input shape, require and parse the structured result, and normalize stops
  against actual changed files/hunks; malformed output is a failed run, never generated prose.
- **NEW** `crates/goat2-host/src/forge/guide_store.rs`: atomic owner-only PR-domain JSON keyed by
  canonical PR, containing completed guide, head/model, current run/thread id and public run state.
  This is generated PR data, not an alternative thread log. Product scratch is
  `<dataDir>/scratch/forge/guide`; detached checkout/ref hooks are disabled and cleaned on success,
  failure and cancel, with a host-start sweep. Restart does not silently resend an unknown run.
- **MODIFY** `apps/web` in WP5: Guide shows stored/running/failed/outdated state, “Generated by a
  guide run · View log” and Cancel. Filter `ThreadKind::ReviewGuide` by one rule from sidebar,
  Threads, agents, inbox, attention, ChildCounts, MCP thread.list, search and bot routing; still count
  admission/host_status/usage. P3-A may later expose it under the PR through existing parent/kind.

Guide tests cover same-head join, head change during claim, old/new completion race, ownership/
remote mismatch, fork/exact-SHA checkout, hook suppression, cleanup/cancel/restart, disabled/missing
model, malformed structured output, persisted-guide survival and v1 normalization fixtures. The
missing-project message and cancelled/failed states are visible; no mock generator proves a real run.
An adversarial guide fixture attempts a write and approval: the driver transport refuses both before
any host request, an unsupported driver is refused before session start, and the host backstop test
separately proves no request can wait in an inbox.
Inspect the spawned Codex MCP configuration/environment for absent endpoint/token. Direct goat_call,
thread.start, request.ask and PR-write attempts with a test ReviewGuide grant all fail without a log
or provider effect; no runless dock request is created.

## Git, byte and uncertain-write activation

- Local bare remotes/linked worktrees prove selected-worktree commit, intended remote/fork/base,
  existing PR link, hook/detached/empty guards and clone/publish failures. Partial commit/push/create
  phases remain visible. Ambiguous write/push returns unknown and reads back, never auto-retries.
- Confirmed push/create produces the chip within 10 s measured from confirmation; post-turn timing
  starts at terminal run/checkpoint. No arbitrary mid-turn shell-push promise.
- Multi-file PR activates diffPaths → deferred diff pages → file revisions/content → P3-D renderer.
  Test rename, commit/revision mismatch, pagination and exactly 10,000,000/over-byte payloads.
- Every MCP refusal above and every dock refusal makes zero provider calls. Warm helper round trips
  are measured against the 20 ms PRD budget.

## Verification (C)

Run helper full protocol/driver/git/diff tests; host operation/cache/policy/watch/decision/guide/
core-event tests; contract/store generated/restart/compaction suites; affected clippy/typecheck and
v1 fake-forge parity. P3-C, A, E, V, D and P5-P review their boundaries. WP5 must consume the exact
action continuation, guide run link and P3-D data interfaces produced here.

## MCP registry contract (lane E / P5-M rule, 2026-11-30)

Every new write or destructive entry in crates/goat2-host/src/mcp/registry.json needs `capability` (the v1
capability name, or "none" with `capabilityReason`) and `idempotency` ("key" with `reconcile` naming a
registered read and `keyRequired: true`, or `idempotencyReason`); reads carry neither. P5-M's
mcp/tests/registry_contract.rs checks every entry, and mcp/tests.rs needs a decoder, schema and dispatch arm per
entry. Applies to every PR tool this phase registers.
