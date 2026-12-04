# 030 — WP3 wires typed fake reads and one replayable watch transaction (rev 2)

**Rev 2 (2026-11-30, lidge, goat2 7c5fd4a0bb4):** folds the architect's WP3 proposal
(070, written against 858bd039) and its re-verification against 7c5fd4a0bb4 (071). Where the
"Rev 2 amendments" or the slice table below differ from the rev-1 body further down, rev 2 wins.
All file:line anchors below were re-read at 7c5fd4a0bb4. v1 is readable on lidge with
`git -C ~/Developer/goat show 25cd07b7ba5:<path>` (server files included; 071 could not find them
in the lifted trees only).

**Before:** WP1/WP2 forge service is callable only by Rust tests. **After:** visible UI and one-shot
agent reads exercise their public contract on an explicitly injected fake backend; canonical links
and internal watch state use one atomic, bounded, replayable commit. Public watch commands, real
providers, automatic watches and production `Inner.forge` stay off until WP4.

## Rev 2 amendments (authoritative)

- **A-R1 (cancel budget, landed in ef58c7e2d).** `apps/forge-helper/src/server.ts:375` keeps one
  delayed ack per unsettled target and refuses repeats with `busy`; the 64-target bound follows from
  one reservation per admitted target (`:397`), so no separate pool is added. Residual is proof only:
  `test/contract.test.ts` must assert all 64 cancel acks and their ordering, a duplicate cancel ID,
  a blocked writer and a late completion (S1).
- **A-R2 (Node).** `PROTOCOL.md:3` already separates bundled Node >=22.19 from source type
  stripping; S2 names the root development pin (`package.json:14`, 26.12.1) and adds a packaged
  bundle smoke on a supported runtime. If no supported non-pinned Node exists on lidge, the smoke runs
  the bundle under the pinned Node and the packaged-runtime range stays a NOT RUN line for lane G.
- **A-R3 (public types).** Public PR identity is `{host, repository, number}`; the host-private
  `forge::PullRequestRef` (`forge/mod.rs:41`, has `cwd`) is resolved from the authorized project via
  `Projects` (`projects/service.rs:124`, `Project.repository_identity` at
  `contracts/src/project.rs:596`), never from a wire path. Public `PullRequestDetail`/
  `ForgeProviderStatus` mirror the private DTOs (`forge/protocol.rs:14,50`) through explicit
  conversions with parity fixtures. `HostSettings` (`contracts/src/settings.rs:24`) gains
  `projectSettingsOverrides` through `UpdateSettings` (`subscribe.rs:654`, handler
  `core/commands.rs:2524`); patch/clear/deleted-project semantics follow decision C1.
- **A-R4 (fake cache).** `ReadScope::Fake` (`forge/mod.rs:186`) gains the operation in both the
  cache key and the flight key; fake scope stops refusing detail/status (`:394`). The credential key
  is already operation-aware and is not duplicated. A one-shot fresh lease bypasses cache and shared
  flights, keeps lease/generation/credential fences (`:459,606`) and bounded admission, closes on
  success/error/cancel, and never cancels an unrelated visible flight.
- **A-R5 (MCP).** Entries come from embedded sources (`mcp/catalog.rs:10`); discovery reads the
  static `registry()` (`mcp/mod.rs:30`). Fake-only PR entries are absent from production discovery
  and dispatch alike (a host-built registry filter, decided with lane E, E3). New writes follow
  `registry_contract.rs:192,220,245,287`: required key plus a registered reconcile read (or a named
  key domain with its own store/reason). Keys use `mcp/keys.rs` (24 h results, salted digests,
  unknown outcome after an interrupted reservation; `KeyDomain` at `:68`); thread log/fold stays link
  authority and the crash path is decision E1. Outside-client writes are refused before reservation.
- **A-R6 (secret ingress).** The generic command path serializes before secret classification
  (`core/commands.rs:522,533`). `ForgeConnect` gets its own redacted ingress before dedupe/digest;
  phone and peer streams (`subscribe.rs:383,2013`, `host/src/phones.rs`) refuse it (decision E2).
  Tests assert no secret in Debug, parse errors, dedupe, logs or replies.
- **A-R7 (actor admission).** `accept_with` computes `starts_run` before building `pre`
  (`core/actor.rs:1670,1704,1744`) and `admits_start` reads the current queue (`:889,905`). The
  watch commit computes admission from the **projected** queue after exactly its validated
  cancellations, keeping held inputs and `starting_input_ids`. Stop-hold release (`:1699`) gets an
  explicit validated-watch exemption. Stale-continuation cleanup already selects only
  `continuation:`-prefixed accepted records (`:2070,2092`); watch keys use the distinct `watch:`
  prefix and stay identifiable after compaction, and a log read failure keeps holding the queue
  (`:2083`) as today. `rebuild_dedupe` (`core/commands.rs:3338`) sees User inputs only, so bounded
  per-watch receipts live in checkpointed fold state. Validity is rechecked at delivery. Provider
  switching (`actor.rs:205`, `commands.rs:3087`), `run_started_at` (`log.rs:976`, `fold.rs:705`),
  scheduler, snooze and merge-back are preserved and tested beside a watch.
- **A-R8 (replay).** Required fold keys stay the nine in `thread-store/src/contract.rs:14`
  (checked at `line.rs:91`). Pending staging is stripped from the startup index and restored on touch,
  as native-agent history is (`store.rs:687,1705`). Replay never decompresses segments
  (`structure/20_data.md:24`); read-at-commit uses the active checkpoint plus tail, else resets to an
  authoritative fold at or after the commit (decision A2). Replay today is `Tx::unbounded`
  (`ws/mod.rs:183,2232`) and live `sent.seq` advances per queued line (`:2317`) under 128 events/1 MiB
  (`contracts/src/limits.rs:114`): parts plus commit queue as one recoverable unit with bounded
  backpressure, and the cursor never acknowledges a commit before its parts. Web rebuilds through
  `deriveThread` (`apps/web/src/host/store.ts:536`); the new frame joins the thread-stream class at
  `client.ts:61`.
- **A-R9 (byte measurement).** "Event bytes" means `serde_json::to_vec(&event).len()`, the store's
  own check (`thread-store/src/store.rs:2818`, `BLOB_THRESHOLD_BYTES` = 65,536 at
  `limits.rs:96`): JSON quotes/escaping and event metadata included, line envelope and LF excluded.
  Raw progress bytes are canonical UTF-8 before base64. ID/text limits count UTF-8 bytes of the JSON
  string content after escaping, quotes excluded. Derived parts split by count **and** encoded size.
- **A-R10 (compatibility).** Each new tag joins `ADDED_AFTER_FREEZE` (`contracts/tests/frozen_v1.rs:14`)
  with its own fixture; frozen samples are untouched. Decoding fixtures do not prove safe downgrade:
  WP3 adds the version fence chosen in A1 (recommended: reuse the provider-handoff v2 line/checkpoint
  fence, `limits.rs:19,76`, `log.rs:158`, `line.rs:43`) for watch progress/commit; old-web capability
  is an owner decision gating WP4 activation only, since WP3 has no production writer.
- **A-R11 (grouped digest, parity gap).** v1 groups PR notices into one digest and drops only the
  affected wake on a head change (`PullRequestDigest.ts` `dropQueuedPullRequestWakes`, v1 pin). WP3's
  fake may use one wake per PR; docs/parity records the gap and WP4 must implement grouping before
  claiming parity.
- **A-R12 (inbox).** PR log events do not poke the inbox projection (`core/mod.rs:506,1630`) unless
  its owner asks; a react wake already reaches it as an ordinary accepted input.

## Ordered slices (rev 2)

F = full independent review (contracts/store/secrets/keyed MCP/actor), max two rounds, only P0/P1
block. L = light check. Each slice compiles alone and stays <= ~400 changed lines (split at an
inert seam if larger). All integration is fake-injected; production `Inner.forge` stays None and
production discovery shows no PR entries. goat2-host squashes get a macOS post-merge run on
macbookpro2.

| # | Rev | Files | Focused proof | Gate |
|---|---|---|---|---|
| S1 | L | forge-helper `test/contract.test.ts` (+PROTOCOL note) | all 64 acks + order, duplicate cancel ID, blocked writer, late completion | none |
| S2 | L | forge-helper `PROTOCOL.md`, bundle smoke test | root pin named; bundle runs from a clean copy | none |
| S3 | F | contracts `forge.rs`, `settings.rs`, `codegen.rs`, `lib.rs`, generated | DTO conversions, public identity, old settings default | C1 for overrides |
| S4 | F | contracts `subscribe.rs`, host `api/commands.rs`, generated | closed nested frames, fixed non-echo errors, unavailable until wired | — |
| S5 | F | host `forge/mod.rs`, forge tests | fake summary/detail/status isolation; fresh lease vs held flight; rotation/close/cancel | none |
| S6 | F | host `api.rs`, `core/{mod,commands}.rs`, `ws/mod.rs` | fake route + lease lifetime; redacted ForgeConnect; phone/peer refusal | E2 |
| S7 | L | web `host/{wire,client,store,fakeHost}.ts` | typed fake reads, unavailable state | — |
| S8 | F | contracts `log.rs`, thread-store `fold/store/index`, host `forge/links.rs` | canonical links, compact projection, cardSeq stable, restart | — |
| S9 | F | host `core/{actor,commands}.rs`, `settings.rs` | serialized link/delete race, project identity, settings persistence | C1 |
| S10 | F | host `mcp/{catalog.rs,mod.rs,registry.json,pull_requests.rs}`, `api.rs` | read/list schemas+dispatch; fake-only discovery; one-shot read | E3 |
| S11 | F | host `mcp/{mod,pull_requests,keys}.rs` (+key domain) | key/reconcile, mismatch, crash/unknown, outside refusal before reservation | E1 |
| S12 | F | contracts `log/forge/subscribe/codegen/lib`, `frozen_v1.rs` | new tags/defaults/frames, version fence, fixtures | A1, C2 |
| S13 | F | host `forge/progress.rs`, thread-store `fold/store/index/line` | bounds and +1, staging, checkpoint/tail, index rebuild, compaction crash | A2 |
| S14 | F | thread-store `fold/store`, host `core/actor.rs` | checked commit, projected admission, receipts, Stop/merge-back/snooze/provider switch, restart | A3 |
| S15 | F | host `store/mod.rs`, `ws/mod.rs`, thread-store `store.rs` | read-at-commit/reset; bounded parts+commit cursor; slow consumer; reconnects | A2 |
| S16 | L | web `client/store/fakeHost` | per-sub/epoch/seq verification, reset, cache, hidden tab | — |
| S17 | L | cross-component tests, `docs/PROVENANCE.md`, `docs/parity/forge.md` | fake vertical; parity gaps (A-R11, Part 10, automatic watches) | — |

Order: S1, S2, S5 need no decision and start first; S3/S4/S7/S8 next; decision-gated slices wait
for their answer and never ship a guessed semantics.

## Open decisions (sent to lane G for relay)

- **C1 (lane C):** `projectSettingsOverrides` in `UpdateSettings`: per-project entry replaces whole,
  `null` clears, deleting a project drops its entry (v1 parity check in S3). Recommended as stated.
- **C2 (lane C):** public frame names/shapes in S4/S12 reviewed by C before merge (no new policy).
- **A1 (lane A + owner):** downgrade: reuse the provider-handoff v2 fence for watch progress/commit
  lines and checkpoints with pending staging. Recommended.
- **A2 (lane A):** read-at-commit from active checkpoint + tail; else reset to an authoritative fold
  at/after the commit; no segment decompression (no structure change). Recommended.
- **A3 (lane A/E):** checked watch commit runs in the thread actor, which builds the projected queue
  and calls one store-owned checked append; the actor is never awaited under a store/publication lock.
- **E1 (lane E):** PR link/unlink use the generic `mcp-keys` reservation with `pull_request_list` as
  reconcile read; an interrupted reservation reports unknown and the reconcile read against the log
  decides. Recommended over a named domain.
- **E2 (lane E):** `ForgeConnect` is local-UI only; phone/peer/outside clients refuse before parsing
  the secret into any log/dedupe path.
- **E3 (lane E):** fake-only MCP entries are filtered out of the static registry unless the host was
  built with an injected fake forge (test hosts only).
- **Owner (WP4 gate, not WP3):** old-web/old-reader activation policy for real watches; grouped
  digest parity before WP4 claims it.

---

## Rev-1 body (normative except where rev 2 amends it)


**Before:** WP1's service is callable only by Rust tests. **After:** visible UI and one-shot agent
reads exercise their contract on an explicit fake backend; canonical links and internal watch state
use one atomic, bounded, replayable commit. Public watch commands remain absent until WP4 supplies
real snapshots and automatic creation. Production `Inner.forge` stays None/not_available until
WP4. This preserves WP3's immutable WP1 dependency; WP4 depends on WP2+WP3 and installs the real
producer.

## Read, link and settings change map

- **MODIFY** `crates/goat2-contracts/src/forge.rs`: add `PullRequestRef`,
  `PullRequestDetail {summary,body?,headSha?,reviewers?,checks?,mergeCapabilities?}`,
  `ThreadPullRequestLink`, `ThreadPullRequestWatch`, `PullRequestWatchPolicy`,
  `ForgeProviderStatus`, `WatchProgressCommit` and fixed result/error types. Reuse P3-C types;
  persisted string enums retain unknown raw values.
- **MODIFY** `crates/goat2-contracts/src/subscribe.rs`: add closed `SubscribePullRequest`,
  `ForgeProviders`, `ForgeConnect`, `ForgeDisconnect`, `PrForThread`, `PrGet`,
  `PrLink`/`PrLinkMany`, `PrUnlink`/`PrUnlinkMany` and scoped `PrChanged`. Add bounded
  `PrWakeCancellationPart` on the ordinary thread subscription. `PrWatch`/`PrUnwatch` remain
  absent until WP4.
- **MODIFY** `crates/goat2-contracts/src/settings.rs`: owner-approved
  `projectSettingsOverrides[projectId]` with `reviewGuide {enabled,model,instructions}` and
  `pullRequestWatchPolicy`, defaults/validation/fixtures. Project rows stay P5-P's.
- **MODIFY** `crates/goat2-contracts/src/{codegen.rs,lib.rs}` and generated
  `packages/contracts-rs/{src,schema,test}`: cover every type/frame, closed-input and
  serde/JSON-Schema parity, unknown enums and old/new checkpoints.
- **MODIFY** `crates/goat2-host/src/api.rs`: optional `WsHost::forge` and explicit
  `McpHost::pull_request_{read,list,link,unlink}`. `Caller` separates `Thread` (active-run,
  mode/scope) from `ExternalClient` (fixed Part 10 refusal). WP4 denies every outside write before
  reservation/log/provider effects; no external session issuer is introduced.
- **MODIFY** `crates/goat2-host/src/{ws/mod.rs,core/mod.rs,core/commands.rs,api/commands.rs}`:
  route fake reads/links through an explicitly configured Inner.forge; normal production is None.
  Refcount visible leases and release on unsubscribe/disconnect/reset. Serialize PR writes through
  the thread lane and implement the same effects for MCP.
- **MODIFY** `core/commands.rs`: `ForgeConnect` uses redacting secret input and the pre-dedupe
  path; no secret enters dedupe/debug/reservation/malformed errors. Uncertain connect reads status.
- **NEW** `crates/goat2-host/src/forge/links.rs`: canonicalize URLs and persist multiple links,
  stack layers, snapshots and source idempotently, independent of watch state.
- **MODIFY** `crates/goat2-host/src/mcp/{mod.rs,registry.json}` and new
  `mcp/pull_requests.rs`: implement link/link_many/unlink/unlink_many/list/read only on fake test
  hosts. Production answers not_available/zero helper calls until WP4. Read uses a one-shot lease
  and fresh-cache bypass. Watch and other operations remain unregistered.

## W1 — Both commit variants use one verified transition

- **MODIFY** `crates/goat2-contracts/src/log.rs`: add `pull_request.linked`,
  `pull_request.unlinked`, `pull_request.watch`, `pull_request.progress` and
  `pull_request.snapshot`. Extend all tags/matches/fixtures. `WatchProgressCommit` contains batch
  id, chunk count, raw digest, watch generation/head and cancellation count/digest, never the ID list.
  Attach the same commit reference to `InputAccepted.pull_request_wake` and `PullRequestSnapshot`.
  `InputAccepted`/`QueuedInput` also carry optional action-continuation `{decisionId}` for WP4.
  The same optional `pull_request_wake` on both retains watch id/startedAt/generation/head/
  fingerprint/commit reference and deterministic clientRequestId in the fold/checkpoint after the
  original accepted line compacts away.
- **NEW** `crates/goat2-host/src/forge/watch.rs` and **MODIFY**
  `crates/goat2-thread-store/src/fold.rs`: both variants call one `apply_watch_progress_commit`:
  verify the complete staged payload/current generation/head; remove exactly the listed still-queued
  wakes; apply watermark/fingerprint/head/note/context; enqueue a react wake in that same transition,
  or apply snapshot note/ignore without enqueue; clear staging only after success.
- **MODIFY** `crates/goat2-thread-store/src/store.rs`: validate a complete commit against staged
  fold before append. Incomplete, duplicate, corrupt, stale or oversized input writes no successful
  commit and mutates no visible state. Replay calls the same transition; a malformed committed line
  surfaces corruption instead of enqueueing partial progress.
- The watch coordinator serializes read/recheck/commit under the thread lane. Unwatch, unlink,
  close/merge or a newer head cannot commit an older batch after the recheck. Admission rechecks a
  queued wake's generation/head before engine delivery.
- **MODIFY** `crates/goat2-host/src/core/actor.rs`: add
  `Msg::WatchCommit {commit, wake: Option<NewInput>}`. The provider reader sends this to the
  thread actor, which rechecks generation/head/fence before store commit. A reacting wake enters
  `accept_with` with its WatchProgressCommit attached, then uses existing startsRun/runtime-busy/
  maybe_start behavior; snapshot/note commits publish without a new run. No store-only wake claim.
- **MODIFY** `crates/goat2-contracts/src/log.rs`: watch inputs retain existing
  `InputSource::System`; no new source variant is added. Optional additive metadata decodes in
  pinned old decoders (decoding fixtures only); persisted watch-bearing records are fenced per A1
  (rev 2.1 F4). The deterministic clientRequestId uses a distinct bounded `watch:` prefix, never the
  engine continuation prefix, and the accepted fold dedupes it after restart. Existing sources keep
  behavior.
  Add old-decoder fixtures for the additive fields; fenced records get rejection tests (F4).
- **MODIFY** `crates/goat2-host/src/core/actor.rs`: every watch NewInput explicitly uses
  `InputMode::Followup`, never the thread's default Steer. Add watch metadata to `admits_start` and
  the scheduler's queued-run selection/admission branches **by pull_request_wake metadata**, not a
  new source enum. Automatic-input/snooze behavior is preserved. Stop-hold release is prevented by
  an explicit `pull_request_wake.is_some()` exemption in accept_with. The distinct watch prefix is
  outside stale-continuation cleanup; cleanup also refuses
  to treat validated watch metadata as an engine continuation. Idle admitted watches persist
  `startsRun=true`; active or Stop-held watches
  persist false until admitted. No interrupt path is called.
- Actual host tests require an idle committed wake to start one new engine run, an active thread to
  **use a Steer-mode thread yet queue as Followup without steering/interruption**, Stop-held to remain
  stopped, and restart/compaction to preserve one admitted wake. Assert the persisted startsRun value
  in idle/active/Stop cases. Store/fold tests alone do not satisfy this actor-admission acceptance.
  A queued watch survives restart before and after compaction while a real stale engine continuation
  beside it is still dropped; no watch request uses the continuation prefix.

## W2 — Cancellation is chunked and delivered independently of PR visibility

- **NEW** `crates/goat2-host/src/forge/progress.rs`: canonical raw payload includes progress,
  `cancelledWakeInputIds` and bounded note/context. Neither commit variant repeats that ID list.
- **MODIFY** `crates/goat2-contracts/src/subscribe.rs`: `PrWakeCancellationPart` carries subId,
  thread/epoch, commit sequence, batch id, part index/count and a bounded ID slice. The commit's
  cancellation count/digest authenticates the complete part set.
- **MODIFY** `crates/goat2-host/src/ws/mod.rs`: only after durable commit, emit all derived parts
  on the ordinary thread subscription **immediately before** that commit's ThreadEvent, for both
  input.accepted and snapshot variants. This reaches an open thread with its PR tab hidden. Respect
  the existing capped queue/backpressure reset and never advance a resumable cursor past the commit
  until parts+commit are applied together.
- **MODIFY** `apps/web/src/host/store.ts`: stage parts by subscription/epoch/commit/batch; on the
  matching commit line verify count/digest/all parts, remove old IDs and apply the line in one visible
  update. Missing/conflicting/stale parts trigger thread resync; never expose a new wake while
  retaining old ones. **MODIFY** `fakeHost.ts` to emit/apply the identical frame sequence.
- **MODIFY** `crates/goat2-host/src/store/mod.rs` and thread-store implementation: add a
  read-at-commit operation that reconstructs verified cancellation parts from the active checkpoint
  plus its uncompacted tail only (never segment decompression, structure/20_data.md:24), because a
  cursor may sit after chunks but before commit. Otherwise reset to an authoritative fold at or after
  the commit (rev 2.1 F9), never an earlier checkpoint, instead of omitting cancellations.
- Scoped `PrChanged` carries PR data only and is not the cancellation transport. Replay/reconnect,
  dropped part, disconnect between parts/commit and backpressure tests prove no partial queue state.

## W3 — Pending batches survive checkpoint and tail replay

- **MODIFY** `crates/goat2-contracts/src/log.rs`: defaulted `Fold.pending_watch_batches` stores
  each batch id, declared count/digest, indexed received chunks and bounded accounting. It is included
  in Checkpoint.fold/card.json; the existing nine required `FOLD_KEYS` remain unchanged.
- **MODIFY** `crates/goat2-thread-store/src/{fold.rs,store.rs,contract.rs,known.rs,card*.rs}`:
  restore pending batches without discarding them; replay remaining tail chunks and a later commit
  against that restored state. A complete commit removes its staging. Only after replay reaches the
  durable tail may a fresh new-ID replacement fence an incomplete old batch; a late old commit then
  fails. No cleanup can delete a prefix whose valid commit remains in the unread tail.
- A complete pre-change compacted checkpoint defaults to no PR state/batches and remains valid.
  Old decoders accept the additive optional fields in decoding fixtures; persisted watch state an
  old reader cannot interpret safely (queued wakes, receipts, staging, cards/index) is fenced (F4).
  Test checkpoint after a strict chunk prefix, compact/reopen, remaining chunks+commit, stale
  card.json/rebuilt index, interrupted compaction and a client cursor between chunks and commit.

## W4 — Exact measurable limits

- Canonical UTF-8 progress, including cancellation IDs, is at most **10,000,000 raw bytes** and is
  the hash input. Base64-encode raw slices so arbitrary JSON is not re-escaped. Canonical operation
  ordering and unsplit raw hashing are fixed in `forge/progress.rs`.
- Each serialized `pull_request.progress` event, metadata included, is at most **32,768 bytes**.
  A batch has at most **2,048 chunks** and **67,108,864 aggregate encoded event bytes**. Base64 plus
  bounded metadata fits under these limits for every raw value within the cap.
- Every non-item commit stays within the store's **65,536 serialized bytes**; wake/note text is at
  most **4 KiB** encoded. Rejection leaves watermark, queue and published effects unchanged.
- Cancellation IDs are at most 512 encoded bytes each; a derived part has at most 16 IDs and 24,576
  encoded bytes, with at most 4,096 parts/65,536 IDs per commit. Excess is a fixed failed read, never
  truncation. These are transport limits, not durable authority.
- Test exactly-at/over every raw/chunk/commit/count/aggregate limit with controls, multi-byte UTF-8,
  base64 padding and maximum metadata. Include a head change that cancels many old wakes and enqueues
  a reacting wake while the PR tab is hidden; Rust fold, live web, fakeHost and replay must agree.

## Remaining activation and verification

- Fake `pr.detail` through PrGet/MCP returns body/head/reviewers/checks and fresh-cache behavior.
  Normal production has no forge service, not_available and zero provider calls. WP2 independently
  proves real detail; WP4 runs it through this unchanged public contract.
- Multiple links/stack/unlink/restart preserve order/source/snapshot/watch without body scans.
  One MCP read may make its required provider calls but never schedules polling.
- Internal scripted `watch_snapshot` covers baseline, held-context react/keep/ignore, termination,
  rate limits, wake-once, crash before/after commit and duplicate fingerprint. WP4 exposes real
  watch/unwatch and policy-enabled automatic created/agent-link watches after revalidating these.
- Run contracts/codegen/generated fixtures, thread-store fold/compaction/replay/index tests, host
  forge/ws/mcp/watch tests, web store/fakeHost tests, affected clippy and TS typecheck. P3-C reviews
  contract/log/settings, lane A store/card/recovery, lane E host/MCP/wake and lane D parity.
- **MODIFY** `docs/PROVENANCE.md` and `docs/parity/`: cite v1 `pull_request.ts`,
  `orchestration-v2/goat/PullRequest{WatchSync,WakeDrops,AutoWatch}.ts` and
  `ThreadPullRequestService.ts`; record W1-W4, Part 10 outside-client refusal and phase gating.

## MCP registry contract (lane E / P5-M rule, 2026-11-30)

Every new write or destructive entry in crates/goat2-host/src/mcp/registry.json needs `capability` (the v1
capability name, or "none" with `capabilityReason`) and `idempotency` ("key" with `reconcile` naming a
registered read and `keyRequired: true`, or `idempotencyReason`); reads carry neither. P5-M's
mcp/tests/registry_contract.rs checks every entry, and mcp/tests.rs needs a decoder, schema and dispatch arm per
entry. Applies to every PR tool this phase registers.


## Rev 2.1 — architect reflection fixes (072, ALIGNED-WITH-FIXES; these win over rev 2)

- **F1 / C1 (v1 parity, v1 `packages/shared/src/serverSettings.ts:199-220`,
  `apps/server/src/provider/ProjectSettingsOverrideSweep.ts:7-37`).** A non-null project entry
  replaces ordinary fields but keeps omitted `providerInstances`/`builtInSkills`; explicit empty maps
  clear them; `null` keeps `builtInSkills`, clears the rest, and deletes the entry only if empty.
  Deleting a known project keeps `worktreeCleanup` (incl. legacy null) and drops other overrides;
  orphaned entries are swept. Unrelated project entries are untouched. Fields GOAT 2 has not ported
  are preserved verbatim (lane C decides representation), never silently dropped. Tests: replace,
  null, explicit empty maps, deletion, orphan sweep, unrelated entries.
- **F2 / A-R11.** v1 head change drops only that PR's check notices for a different head; same-head
  and non-check notices and other PRs' notices survive; stop/merge/close and resume use their own
  rules (`PullRequestDigest.ts:123-126,160-207`). A grouped observation is rejected whole if any member
  fails its locked recheck and retried separately (`PullRequestWatchSync.ts:90-137,173-190`). WP3's
  fake one-wake-per-PR records all of this as a WP4 parity gate.
- **F3 / A-R12 (corrected).** `InputAccepted` does not poke the inbox; `inbox_feed.rs:151-169` reacts
  to `InputChanged`/`InputDelivered`/`InputSteering`. A watch commit that cancels queued wakes (react
  or snapshot) pokes the inbox routing invalidation; decision I1 with the inbox owner; tests cover
  react and snapshot with an unchanged card projection.
- **F4 / A1 (fence scope).** The fence covers every persisted state an older reader cannot interpret
  safely: watch-bearing `input.accepted` instances, progress/commit lines, checkpoints and
  `card.json`/index while queued watch wakes, receipts or staging exist, across compaction, mirroring
  the handoff invariant (`limits.rs:19-27,73-80`). Proof uses pinned old decoders across card cache,
  index, checkpoint and tail; reusing numeric v2 needs a shown rejection path in shipped v2-capable
  builds, else a new version. Large-checkpoint delivery and old web stay WP4 activation gates.
- **F5 / E1.** An interrupted keyed link/unlink returns caller-visible `outcome_unknown`
  (`mcp/keys.rs:1-8,53-63`, `mcp/mod.rs:1163-1176`); a list read lets the caller inspect state and
  never settles or re-executes the operation. Deterministic settlement needs a log receipt agreed with
  lane E. Tests: crash before/after append and before settlement, opposite concurrent mutations,
  thread deletion/epoch change. E1 stays open (generic vs receipt-backed).
- **F6 / A-R5.** `registry_contract.rs:233-263` allowlists named domains by path, so a PR domain needs
  E-approved validator changes; generic keys must refuse a missing key at runtime before any effect
  (schema metadata alone is not enforcement, `:201-207`). Reconcile names a registered path
  (`pull_request.list` if selected), not a tool alias.
- **F7 / E3.** The static registry is one process-global `OnceLock` (`mcp/mod.rs:30-70`); fake entries
  come from an immutable catalog through a host-scoped view applied identically to describe, search,
  nearest, resources, listing, dispatch, aliases, schemas and surface version. Tests: fake and
  production hosts in both construction orders and concurrently. Injection only from trusted tests.
- **F8 / E2.** WS frames are deserialized before routing (`ws/mod.rs:456-458`). Either a
  pre-deserialization transport gate or a local-only path for ForgeConnect; decision E2 picks. Tests
  prove malformed secret frames never echo and refusal precedes log/dedupe; transient buffers and
  diagnostics stay secret-free. This is a GOAT 2 security rule, not v1 parity.
- **F9 / A2, A3.** Reset carries an atomic snapshot/cursor cut that includes the resulting queue and
  receipts, so it neither skips an effect nor loops on the same commit. The checked append rechecks
  inside the store callback; failure leaves no progress, watermark or publication; no async work or
  store re-entry under its lock. Races to prove: delete, recreate/epoch, unlink, provider switch,
  compaction.
- **F10 / replay and bytes.** Parts stream with bounded memory (no buffering of a maximum unit in the
  outbound queue; today's replay burst is per subscription, `ws/mod.rs:177-183,2153-2164`); the
  client applies parts+commit atomically and the cursor recovers. Bounded memory also covers a large
  checkpoint and simultaneous subscriptions. Derived-part bytes = the full serialized wire frame
  (metadata and JSON envelope, LF excluded); chunk and aggregate counts exclude LF. `limits.rs:114`
  values are replay thresholds only.
- **F11 / slice order (replaces the rev 2 order line).** S8 splits: **S8a** inert link contract events
  with their frozen fixtures (gate C2), **S8b** store fold/writer. S4 and S12 are gated on C2; S12 on
  A1; S13 after S12. S11 includes registry metadata/schema and dispatcher tests. Security and
  maximum-batch/reconnect proofs from 071 are part of each slice's proof. New order: S1, S2, S5 (no
  gate) -> S3 (C1 for overrides only) -> S4, S8a (C2) -> S6 (E2), S7 -> S8b -> S9 (C1) -> S10 (E3)
  -> S11 (E1) -> S12 (C2, A1) -> S13 (A2) -> S14 (A3, I1) -> S15 (A2) -> S16 -> S17.
- **Open decisions (replaces rev 2 list):** C1 (F1 semantics, confirm), C2 (frame review), A1 (F4
  fence form), A2/A3 (F9 obligations, confirm), E1 (generic outcome_unknown vs log receipt), E2
  (transport gate vs local-only path), E3 (host-scoped view, confirm), I1 (inbox poke on watch
  cancellations), owner (old-reader/old-web activation and grouping timing; WP4 gate).

## Rev 2.2 — audit A1 fixes (073, NO-GO: 3 P1 + 2 P2; these win over rev 2.1)

- **G1 (P1-1, staging never reaches a client).** Pending watch staging is host-private: it is persisted
  in the store's checkpoint file for recovery but stripped from every client-facing fold, snapshot,
  `card.json` projection and reset (same strip-on-index / restore-on-touch pattern as native-agent
  history, `thread-store/src/store.rs:687,1705`). Clients need only committed effects: after a commit
  the fold's queue already reflects its cancellations, so an A2 reset carries the resulting queue and
  cursor, never chunks. A client snapshot therefore stays within today's fold size and the 8 MiB frame
  cap (`contracts/src/limits.rs:141,166`; over-cap behavior at `ws/mod.rs:306-323` unchanged). Live
  cancellation parts stream per F10 and are bounded by A-R9's part limits, not by staging size. Tests
  (S13/S15): near-maximum incomplete batch, compaction/restart, reconnect and reset under the real frame
  cap with a slow consumer and two concurrent subscriptions; assert the client's queue and cursor equal
  the host fold, and that no client frame contains staging.
- **G2 (P1-2, aggregate admission).** Per thread at most **one** incomplete batch; starting a new batch
  while one is incomplete fences the old one (its later chunks/commit fail with a fixed
  `stale_batch`) and releases its bytes at the next checkpoint. Per host at most **8** threads with an
  incomplete batch and **128 MiB** of staged encoded bytes in total; a batch start beyond either cap is
  refused with fixed `busy` before any durable write and retried by the producer. Per thread at most
  **64** watches; per watch the receipt set keeps the last **64** fingerprints (32-byte digests, FIFO);
  older fingerprints are dropped only after their commit is durable, so a retry of a dropped one is
  refused by the watch generation/head fence, not re-applied. Tests: repeated interrupted batches,
  many watches, limit and +1 for each cap, restart/compaction with a full receipt set; visible state
  unchanged on every refusal; the valid-tail guarantee (W3) holds.
- **G3 (P1-3, caller policy in WP3).** S11 runs the shared write gate before key reservation, log
  mutation or result disclosure: `caller()` (host generation, process generation, live session,
  active run; `core/mcp_ops.rs:1610-1655`), calling thread equals the grant's thread, the target thread
  is in the caller's scope, an edit-permitting runtime mode (the `edit_mode_required` pattern at
  `mcp_ops.rs:343-353`), non-plan interaction, and outside clients refused (Part 10). Tests per path:
  stale run, wrong thread/host generation, plan mode, read-only runtime mode, missing scope, outside
  client and a retried key after revocation, each asserting zero reservations and zero log lines.
- **G4 (P2-4, MCP result budget in S10).** Fake read/list results go through a 256 KiB after-read
  clipper that keeps identifiers and cursors and reports omissions (`004_operation_matrix.md:108-112`);
  WP4 reuses it. Tests: exact boundary and +1, escaped and multibyte body text, long arrays, omission
  metadata visible through MCP.
- **G5 (P2-5, S3 split).** **S3a** public DTOs (detail/status/identity) + their generated fixtures, no
  settings; **S3b** `projectSettingsOverrides` (C1-gated) + settings fixtures, placed right before S9.
  Each intermediate commit must pass contracts codegen drift and frozen tests on its own.
- **Order (replaces F11's order):** S1+S2 (shipped) -> S5 -> S3a -> S4, S8a (C2) -> S6 (E2), S7 -> S8b ->
  S3b (C1) -> S9 -> S10 (E3, G4) -> S11 (E1, G3) -> S12 (C2, A1) -> S13 (A2, G1, G2) -> S14 (A3, I1, G2)
  -> S15 (A2, G1) -> S16 -> S17.

## Rev 2.3 — audit A2 fixes (074, NO-GO: 2 P1; these win over rev 2.2 G1/G2)

- **H1 (replaces G1: staging lives only in the log tail).** Compaction never cuts a checkpoint past the
  first chunk of an incomplete batch: the newest checkpoint always precedes every still-incomplete
  batch, so no checkpoint, `card.json` or checkpoint event ever contains staging and the native-agent
  restore pattern is not used. Recovery is authoritative and bounded: on touch the store replays the
  uncompacted tail from that checkpoint (an incomplete batch is <= 67,108,864 encoded bytes, H2), which
  also covers a missing or stale `card.json`, an index rebuild and an interrupted compaction. A
  commit or a fence ends the batch, after which compaction proceeds normally. Clients receive
  `pull_request.progress` lines as ordinary log lines (each <= 32,768 bytes, existing replay thresholds
  and backpressure) and keep only their sequence: the web store and fakeHost drop the payload and stage
  nothing; cancellations reach clients only as commit-derived parts (F10). **Client fold bound:** the
  checked append refuses (fixed `snapshot_too_large`, no visible change) any watch commit after which
  the serialized client fold would exceed **7,340,032 bytes** (7 MiB, 1 MiB under the 8 MiB frame cap,
  `limits.rs:142-166`); watch state is itself capped at 64 watches, 64 queued watch wakes per thread
  and 4 KiB text each. Tests: near-limit committed queue and other fold data, compact/reopen with an
  incomplete batch (checkpoint stays before it), missing/stale card, reconnect through snapshot and
  through replay; client queue and cursor equal the host fold; no snapshot or checkpoint contains
  staging.
- **H2 (replaces G2: reserved accounting and a monotonic fence).** A batch header declares its encoded
  byte total (<= 67,108,864) and chunk count; admission **reserves the declared total** before the first
  durable chunk, and a chunk that would exceed its batch's declaration is refused. Reservations are
  recorded in a host-level ledger `<dataDir>/forge/watch-reservations.json` (atomic write-rename,
  entry = thread, batch id, declared bytes, state open/fenced) **before** the header line is appended,
  and released only when the batch is committed, or fenced **and** compaction has dropped its lines.
  Host caps: <= 8 entries and <= 134,217,728 reserved bytes, fenced-but-retained batches included. At
  startup the ledger is read before any admission; an entry whose thread tail shows a commit or no
  header (crash between ledger write and append) is reconciled on that thread's first touch and
  released then, so caps are conservative, never undercounted. **Retry fence:** each watch carries a
  durable monotonic `observationSeq` (u64 in fold, part of every commit); the actor assigns
  last-committed + 1 under the thread lane and the checked append requires `seq == last + 1` for the
  current generation, so a retry of any older observation, evicted fingerprint or not, is refused,
  while later same-head observations commit normally. The 64-fingerprint set (G2) remains only as a
  same-seq duplicate check. Tests: concurrent growth of eight batches up to and over 128 MiB,
  replacement without checkpoint (bytes stay reserved), restart with eight incomplete threads (no new
  admission until reconciled), crash between ledger write and header append, more than 64 distinct
  same-head observations then a retry of the oldest (refused), and a valid later observation (accepted).
- Both P1s concern S12-S15, which are also gated on lane A decisions (A1-A3) and get full independent
  reviews of their code; H1/H2 go to lane A with those decisions. Review-rule limit reached (two
  plan-audit rounds), so H1/H2 are verified there, not in a third plan round. S5-S11 do not depend on
  them.

## Carried review obligations (S4a/S4b reviews 077/078, P2, fix forward in the named slice)

- S6: authorize thread/project visibility and PR-project association before lookup, provider
  calls, subscription registration or disclosure; cross-scope and revocation tests (077).
- S6/WP4: v1 PR reference selectors (projectId, expectedAccountId, allowStale) -> resolve the
  authorized project and credential safely, never silently another account (077).
- S10/S11: v1 linked-list paging (50, cursor, state filter) and fresh unlinked reads (077).
- S8b/S9: canonicalize every batch item (URL and ref spellings) and reject canonical duplicates
  before any append; mixed/alternate spelling tests (078).
- S11: v1 `unlink_many` selects visible links by last-known state (unknown stays linked); keep
  that MCP operation via scoped selection serialized with the write, or record a parity decision
  (078). v1 alreadyLinked/wasLinked flags, per-URL invalid reports in link_many, dismissed stack
  members: decide in S8b/S11 (078).
- S9/S11: route link/unlink to the thread actor/write lock and run the G3 caller gate first (078).
- Lane C: shared frame-id schema maxLength counts code points while serde counts UTF-16 units
  (pre-existing, every reqId/subId/clientRequestId) (077).
- S6a review 079 (P2, fix forward): (a) centralize subId replacement before routing every subscribe incl.
  rejected terminal/workspace ones (S6a-fix); (b) PR subscription refresh: reauthorize and re-read on
  cache invalidation / PR change and emit PrChanged (S6c, before WP4 activation); (c) reject unverified
  or malformed repository identity, never treat empty strings as identity (S6a-fix); verified identity
  + invalidation from P5 before activation (WP4 gate); (d) tests: active/in-flight unsubscribe and
  socket close, cross-socket 64-slot exhaustion/recovery, archived/no-project, non-GitHub case,
  in-flight command reauthorization (S6a-fix); per-connection fairness of the 64 slots and an
  archive-revocation policy before activation (WP4 gate); v1 canonical/alternate repository identity
  routing and broader lowercasing, credential/viewer binding (WP4 parity).
