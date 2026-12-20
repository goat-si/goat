# Bot sprint W1-C: MCP event routine trigger (B-15)

## Goal

A routine (scheduled task) can subscribe to events that this host's external MCP servers publish
on the `goat://mcp/events` bus. When a matching event arrives, the enabled routine fires once
through the normal scheduler dispatch, with the event shown to the agent as untrusted data. A
routine is created through the WebSocket contract (`ScheduledTaskSchedule`) or the
`schedule.create` / `schedule.update` MCP tools with
`{"type":"mcp_event","server":"github","eventKind":"resources_updated","filter":{...}}`.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `441e3b2f40` (2026-12-18); rebased onto `d23ee581b5` before delivery
  (two new commits, neither touching a Rust crate, `Cargo.lock`, `packages/` or any file of this
  branch).
- Observed (read on the baseline): `crates/goat2-host-mcp/src/mcp/events.rs` already has a bounded,
  redacting, process-wide bus (`global_mcp_event_bus`) with cursor poll and long-poll `wait`, fed
  in-process (`process_supervisor.rs`, `mcp_servers.rs` in goat2-host-mcp-dispatch) and from the
  `lazy-stdio` NDJSON spool. Nothing in the scheduler consumed it.
- Observed: `StoredSchedule::is_webhook()` doubled as "has no timer" in
  `scheduled_tasks/quiet_endings.rs` (failure backoff) and `scheduled_tasks/service.rs` (timing
  edits, resume). A new event-triggered kind must take those paths too, or a failed firing would
  get a timed retry and turn the routine into a timer.
- Observed: the bus rewrites a server name through secret redaction on publish, so long digit runs
  inside a name become `[REDACTED]` (probe: 4 of 2000 random `global-<uuid hex>` names changed).
- Layering: goat2-host-scheduler is layer 6 and goat2-host-mcp layer 5 (already a dependency of
  goat2-host-core), so the scheduler may depend on the bus crate directly.

### Vertical wiring

| Layer | Where | Change |
|---|---|---|
| 1 contracts | `crates/goat2-contracts/src/scheduled_task.rs`, regenerated `packages/contracts-rs` | `ScheduledTaskSchedule::McpEvent { server, eventKind, filter? }`, `ScheduledTaskMcpEventKind`, `ScheduledTaskMcpEventFilter { method?, uriPrefix?, payload? }` |
| 2 ports | `crates/goat2-host-ports/src/scheduled_tasks/` | `StoredSchedule::McpEvent`, `StoredMcpEventKind`, `StoredMcpEventFilter`, validation and normalization, both conversions, `is_mcp_event()` / `is_event_triggered()`, no next run, no catch-up, no timed failure backoff |
| 2 ports (MCP tools) | `crates/goat2-host-ports/src/mcp/schedule.rs`, `core/mcp_ops.rs`, `crates/goat2-host-mcp-catalog/src/catalog/schedule.json` | `mcp_event` trigger kind with `server`, `eventKind`, `filter`, validator, conversion, tool schema |
| 3 scheduler | `crates/goat2-host-scheduler/src/mcp_event_trigger.rs`, `lib.rs` | bus consumer started from `SchedulerDispatch::start_background` |
| 3 host | `goat2-host-core` WebSocket validation, `goat2-host-bot` Hub archive | accept `mcp_event` on create, keep these routines local-only (they listen to this host's MCP servers) |
| 4 clients | `packages/contracts/src/scheduledTask.ts` and its surface mirrors | Effect schema variant so clients decode routines of the new kind |

## Decisions

- **Consumer design (lead).** One task per host reads the bus with a cursor, page by page, so each
  event is matched once and a burst cannot be skipped by a lagging notification. The cursor is
  taken synchronously in `start_with` before the task spawns, so nothing published after the
  scheduler starts is missed.
- **Replay guard (lead).** The spool is re-read from offset 0 when it is attached, which can replay
  old lines with new bus sequence numbers. Events stamped more than 2 s before the consumer
  started never fire.
- **Dedup (lead).** An event fingerprint (server, kind, method, URI, timestamp, payload; never the
  sequence number) is remembered for 10 minutes, at most 1024 at once.
- **Backpressure (lead).** Per routine: no firing while the previous MCP-event firing is being
  admitted or its run is still tracked as active, a 10 s minimum gap, at most 30 firings per
  rolling hour. Skipped events are dropped with a debug log, never queued, so a routine whose own
  run causes MCP events cannot loop. At most 4 admissions run at once and the reader waits for a
  slot, so the backlog stays in the bus's bounded ring (overflow is logged as missed events).
- **Normal dispatch path (lead).** Firings call `dispatch_task_inner(..., automatic = true)`, so
  bound threads, fresh sessions, gate scripts, team routines, Hub admission, notifications and
  run settlement behave as for a timer firing. `is_event_triggered()` keeps the failure backoff
  from giving these routines a timer.
- **Prompt framing (lead).** The event is appended as one JSON line inside
  `<mcp-event-{random nonce}>`, labelled untrusted, with mentions, skill and currency sigils and
  frame-like tags defused (same idea as the webhook template), and the payload replaced by its
  size above 8 KiB.
- **Delegation (lead).** Grok 4.7 (high, default tier) built the `schedule.*` MCP surface, catalog
  and TypeScript schema slice; Kimi 3.1 Pro (high) wrote the whole-Host end-to-end tests. The
  helpers shared the lead's checkout and target folder with disjoint file ownership because the
  4-core VM cannot afford a cold build per worktree. The Kimi helper stopped before compiling on
  the preflight's kache check; the lead ran its tests, fixed two of its waits and ran the load proof.
- **Filter language (lead).** Payload predicates reuse the webhook filter ops and semantics
  (`equals`, `notEquals`, `startsWith`, `in`, `exists`; `[]` expands an array; a missing value
  fails every op but `exists` with `false`). Paths are relative to the event payload. `in` also
  accepts numbers and booleans. The server is required and matched exactly; there is no wildcard.
- **Manual run (lead).** `schedule.run` stays allowed for `mcp_event` routines (prompt without an
  event block), unlike webhooks. `goat2 schedule run` (CLI) queues an immediate run through
  `next_run_at`; `catch_up_grace_ms` gives `mcp_event` the fixed-time window so the ticker
  dispatches that run instead of silently clearing it.
- **Behind a switch for app clients (lead, after C-gate round 1).** The WebSocket
  `list_scheduled_tasks` answer leaves `mcp_event` routines out (`ScheduledTaskService::list_app_tasks`)
  and `packages/contracts` keeps the kind out of the read `ScheduledTaskSchedule` (it is in the
  upsert schema and exported as `ScheduledTaskMcpEventSchedule`). The web, mobile and desktop
  routine screens cannot show the kind, an older client fails to decode a whole list holding an
  unknown kind, and `apps/web` belongs to another lane while an `apps/mobile` change needs a
  Release simulator proof this Linux VM cannot make. Agents create and list these routines through
  MCP `schedule.*`. `client-runtime` also skips the kind and refuses to adapt one as a webhook.
- **Team routines (lead, after C-gate round 1).** A `team-routine:<id>` or inline team routine
  prompt is the routine definition, so the event block is not appended to it.
- **Stale relative to the last firing (lead, after C-gate round 1).** Before admission and again at
  dispatch the routine is re-read; an event stamped before its last firing's `completedAt` (a
  spool line read late) or arriving while its last run is `running` never fires it.
- **Corrupt rows (lead, after C-gate round 1).** The consumer lists routines with
  `ScheduleStore::list_readable_tasks`, which skips an undecodable row instead of failing, so one
  corrupt row cannot stop every event routine.
- **Null predicate values (lead, after C-gate round 1).** `equals` / `notEquals` refuse `null`
  (a stored `null` reads back as no value); `exists` covers it.
- **Ratchets (lead).** `scheduled_tasks/mod.rs` would have crossed 1000 production lines, so the
  `mcp_event` model moved to `scheduled_tasks/mcp_event.rs` and the contract conversions to
  `scheduled_tasks/convert.rs` (both re-exported, no path changes). The host-core line ratchet is
  held by keeping the logic in host-ports (`list_app_tasks`, `mcp_ops::update_trigger`). The
  event framing returns an error instead of `expect` on the constant regex.
- **Catalog size (Grok slice, adjusted by lead).** `schedule.create` must stay under the 4000-byte
  listing cap. The lead restored the tool description, prompt and gate script guidance the slice had
  shortened and compacted only the new payload predicate items on `schedule.create` (3955 bytes);
  `schedule.update` keeps the full predicate schema.
- **Local-only in the Hub archive (lead).** `mcp_event` routines are not exported to the Hub,
  like webhooks and gate scripts.
- **Process (lead).** The `$cxc-loop` skill and `cxc` CLI are not installed on the lane VM; the
  PABCD phases ran by hand and are recorded here. The VM has no kache, so
  `scripts/disk-preflight.sh` exits 1 on the machine check (disk passed: 254 GB free). The lane
  owner confirmed building without kache; incremental stays off and no debug-info settings changed.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-sprint-w1-c-mcp-events` | W1-C | B-15 | code `3902489ef689`, base `d23ee581b5` (2026-12-18), not landed |

## Verification Proofs

Code head `3902489ef689` (the devlog commit on top changes only this file). The commands below ran
on the same commits before the rebase onto `d23ee581b5` (pre-rebase `fdeac0998267`,
`c3d950e1c165`, `c63867d922ea`, same order); the rebase changed no file of this branch. Observed on the lane VM
(Linux, 4 cores), 2026-12-18:

- `cargo test -p <crate>` (every test binary of the crate): goat2-contracts 911 passed (154
  binaries); goat2-host-ports 410 passed; goat2-host-scheduler 90 passed; goat2-host-core 651 passed,
  1 ignored (pre-existing `real_hc_launches_...`, needs an external binary); goat2-host-bot 343
  passed; goat2-host-mcp-catalog 36 passed; goat2-host-mcp 325 passed (includes the 7,500 B
  `goat_describe` full ratchet). goat2-contracts ran on `85f255c7c97d`; the later commit does not
  touch it or its dependencies.
- Flake proof: the 23 `mcp_event_trigger` tests (unit and whole-Host end-to-end) 50/50 passes at
  `3902489ef689` with `RUST_TEST_THREADS=4` and one busy loop per core. An earlier batch showed
  1 failure in 190 runs, traced to the test's random hex server name being rewritten by the bus's
  redaction (probe: 4 of 2000 names); the test now uses a fixed name.
- Red proofs (each guard disabled, then restored byte for byte): filter ignored ->
  `server_kind_method_uri_and_payload_mismatches_never_fire` fails; replay guard off ->
  `event_stamped_long_before_trigger_start_never_fires` fails; dedup keyed by seq ->
  `identical_event_published_twice_fires_once` fails; last-firing check off ->
  `event_stamped_during_the_last_run_but_read_late_does_not_fire_again` fails.
- `cargo clippy --locked -p goat2-contracts -p goat2-host-ports -p goat2-host-scheduler -p goat2-host-core -p goat2-host-bot -p goat2-host-mcp-catalog --all-targets -- -D warnings`: clean.
- `cargo check --locked -p goat2-host-mcp-dispatch -p goat2-host-cli -p goat2-host -p goat2-host-mcp --all-targets`: clean.
- `cargo fmt --all --check`, `python3 scripts/check-layers.py --manifests` (0 violations),
  `pnpm check:ratchets` (exit 0), `node scripts/check-surface-parity.ts --no-diff` (0 findings),
  `node scripts/check-discipline.ts origin/goat2` (0 findings), `git diff --check`: clean.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` regenerated
  `packages/contracts-rs`; the plain test passes in the contracts run above.
- TypeScript on `85f255c7c97d` (later commits change no TypeScript): `pnpm -r typecheck` exit 0
  (all packages, including apps/web and apps/mobile); vitest `packages/contracts/src/scheduledTask.test.ts`
  29 passed and `packages/client-runtime/src/goat2/scheduledTasksMethods.test.ts` 7 passed (Node 26.12.1).
  `pnpm -r typecheck` re-run on the rebased tree (on `d23ee581b5`): exit 0.
- C-gate (Astra 6.3, high, default tier): round 1 on `322957ae17dd` BLOCK with 3 P1 (TypeScript
  breakage, late spool event, team routine prompts) plus P2s; round 2 on `85f255c7c97d` PASS
  (0 P0/P1). Its round-2 P2 (SQLite step errors in `list_readable_tasks`) is fixed in
  `3902489ef689`.

NOT RUN: `cargo test --workspace` and the goat2-host integration test suites (the CI opt-in
`ci:rust-test` jobs cover the changed crates); a third review round on `3902489ef689` (AGENTS.md
allows two rounds and round 2 passed); `scripts/disk-preflight.sh` passes its disk check but exits 1
on the machine check because kache is not installed on the lane VM.

## Open Gaps

1. P2: `mcp_event` routines are hidden from the app routine screens (web, mobile, desktop) until a
   UI slice adds the kind; then drop `list_app_tasks`'s filter and add the kind to the read schema.
2. P3: events published between host start and the scheduler's start are not seen (the cursor
   starts at the bus's latest event), by design of the replay guard.
3. P3: the bus redacts digit runs inside server names on publish, so a configured server whose name
   contains a long digit run never matches. Next step: validate or warn on such names at create
   time, or match against the bus's sanitized form.
4. P3: the cooldown, hourly cap and concurrency are constants; no per-routine setting.

## Update 2026-12-18: merge with #6354 (B-10) for PR #6374

PR #6374 conflicted with #6354, which landed first (`gate_script` / `gate_timeout_ms` on the
task view and the WebSocket create/update authority helpers moved to `scheduled_tasks/edit.rs`).
The branch merged `origin/goat2` at `ab47b192da` once (no rebase of the open PR):

- `scheduled_tasks/mod.rs`: the conversions stay in `convert.rs`, now carrying #6354's
  `gate_script` / `gate_timeout_ms`. `execute_11_13.rs`: #6354's moved helpers are kept as they
  landed; the WebSocket list still uses `list_app_tasks`.
- `edit.rs` `validate_ws_schedule` accepts `mcp_event` (checked in full by
  `validate_and_normalize`), and the trigger reuses #6354's `edit::is_team_routine_prompt`.
- Team routine files refuse an `mcp_event` schedule while the kind is behind the app switch, and
  `apps/web` `TeamRoutinesPanel` narrows to `webhook` explicitly (the lane owner authorized
  this one-function change; `ci:web` is added for it).
- Verifier findings on the TypeScript contracts: MCP `schedule.create` / `schedule.list` results
  now read `ScheduledTaskAgentSchedule` (the app schedule plus `mcp_event`), and the upsert
  `mcp_event` schedule accepts `filter: null` on update, with decode tests.
- `mcp/schedule.rs` tests moved to `mcp/schedule_tests.rs` to stay under the 1000-line file
  ratchet now that the base has no slack.

Verification on the merged code: `cargo test -p` goat2-contracts 914, goat2-host-ports 411,
goat2-host-scheduler 94, goat2-host-core 652 (1 pre-existing ignored), goat2-host-bot 344,
goat2-host-mcp-catalog 36, goat2-host-mcp 325, all passed;
`cargo check --all-targets` on goat2-host, goat2-host-mcp-dispatch, goat2-host-cli and goat2-host-mcp
clean; `cargo clippy -p` (six touched crates, all targets, `-D warnings`) clean; `pnpm -r typecheck` exit 0; vitest contracts 55 and client-runtime 7 passed; ratchets,
fmt, check-layers, surface parity, discipline and `git diff --check` clean; `mcp_event_trigger`
tests 50/50 under CPU load. The lane VM's memory cgroup killed some `rustc` / `clippy-driver` runs
while another lane built on the same VM; those runs were repeated with fewer jobs.

## Update 2026-12-18: opt-in thread lifecycle triggers (owner and GOAT2GOAT addendum)

Fast-forward commits on top of `53ad6e6b77c` (no rebase). A new schedule kind
`thread_event` (`{type:'thread_event', eventKind, filter?:{payload?}}`) fires a routine when a
thread of its own project reaches `thread.completed`, `thread.failed`, `thread.needs_input`,
`approval.requested` or `pr.updated`. The events go to the same consumer as MCP events, so
dedup, the in-flight skip, the last-firing check, the cooldown, the hourly cap and bounded dispatch
apply unchanged.

Safety invariants:

- Off by default. The card watcher (`thread_event_trigger.rs`) holds a card subscription only
  while an enabled `thread_event` routine exists. Creating, enabling or resuming one through
  `ScheduledTaskService` subscribes before the write returns (an opt-in hook registered by the
  watcher). A routine written to the store another way (bot archive restore) is picked up by the
  5-second recheck, and the seed replays what happened meanwhile.
- safe_generic payload. A firing sees only ids, thread kind and status, run outcome, the waiting
  request's kind and open-ask count, and a linked pull request's repository, number, state and
  draft flag. Titles, excerpts, needs-you summaries, run reasons, URLs and branches never reach
  filters or prompts.
- Scope. Only the routine's project, never bot threads, never a thread one of the routine's own
  firings ran in (persisted in `scheduled_task_threads` for every run, not only the recent-runs
  window).
- History never fires a routine. Each event carries when it happened (completion time, pull request
  update time, the oldest open request's time on replay, else the time it was seen), and fires only
  routines last updated at or before it.
- No outbound requests. Pull request data comes from the card overlay.
- A usage limit is no attention event (`RequestKind::UsageLimit`), so it fires nothing.
- App clients still do not list event kinds (`list_app_tasks`), and team routine files refuse them.
- No `goat2-host-core` source change.

Review rounds with Astra 6.3 (`high`, service tier `default`) on the delta:

1. Round 1 (`aa96ee85603c`) blocked on four P1s: pull request refreshes were dropped, steady card
   traffic postponed the opt-out forever, completions in the opt-in gap were lost, and run
   ownership was forgotten after 20 runs. Fixed in `5dfd48c2bf75`: `Refreshed` is diffed, the raw
   card never erases pull request state, one persistent recheck interval, seed replay by event
   time, persisted per-task thread ownership.
2. Round 2 (`5dfd48c2bf75`) blocked on three P1s, fixed in the next commit:
   - A replayed waiting request was stamped with the time it was seen, so a request older than a
     newer routine could fire it on every restart. The seed now stamps it with `needsYouAt`.
   - The seed read raw store cards, which never list pull requests, and a request opened and
     answered before the watcher subscribed was lost. The seed now reads the overlaid card
     (`Host::with_fence`), and the opt-in hook subscribes before the routine write returns.
   - A reset or lagged card stream re-subscribed even after the last routine was gone. It now
     re-subscribes only while a routine opts in and drops the subscription otherwise (also on a
     store error). The replay point after a lag is the newest card time received, less 2 seconds
     of clock slack, instead of the processing time.
   - P2s fixed alongside: `UsageLimit` fires nothing, and the per-thread pull request map holds
     only the pull requests the last overlay listed.
3. Round 3 (`9b2292c2d917`) passed with 0 P0/P1 (no lock-order inversion, reference cycle or
   stranded subscription found). Of its findings, the next commit fixes the P2 where answering the
   newer of two open requests showed the older one's kind again and fired it as new: a waiting
   request now fires only when more asks or more resends are open, or when the kind changed and
   neither count decreased. Round 4 (`0a11d74a785e`, 0 P0/P1) found that this first version
   missed a resend left by a finishing run that also closed an approval in the same card change.
   Asks and resends are now counted apart. The P3 store-replay test writes the routine after the
   producer's completion with an earlier time, so the seed path is the expected one.
4. Rounds 4 and 5 (`2efff3ca8a72`) passed with 0 P0/P1. Round 5's residual P2 is recorded below as
   gap 4.

Remaining gaps on thread events:

1. P2: beyond 20,000 tracked threads, new threads are not tracked (no eviction), and a seed
   overlays every stored card and builds its whole replay before the 256-event queue cap applies.
2. P2: the card exposes only the newest open request's kind and the oldest one's time. On replay, a
   request opened after the oldest open one carries the oldest one's time, so a routine created
   between the two does not see it (for example an approval opened after an older question). Live,
   a request answered and another of the same kind opened between two card changes leaves the
   kind and count unchanged and fires nothing.
3. P3: a routine written straight to the store (archive restore) waits up to 5 seconds for the
   recheck, and a request opened and answered inside that window is not replayed.
4. P2: the card carries no request identity. While an older request stays open, two later
   requests of the same kind opened one after the other (the first answered in between) produce
   the same kind, oldest time and counts, so the consumer's 10-minute dedup suppresses the second.
   Next step: dedup on a request id once the card exposes one.

## Update 2026-12-19: merge with #6383 (W1-A webhook routines)

#6383 landed first (webhook routines end to end: auth modes, capture mode, test and replay). The
branch merged `origin/goat2` at `96ba69dc85` once, on top of `08611944b2ad` (no rebase):

- `scheduled_tasks/mod.rs`: the wire conversions stay in `convert.rs`, now with #6383's
  `capture_mode`, signature `scheme` / write-only `secret`, and the view's `webhookAuth`,
  `webhookPath` and `captureMode`.
- `service.rs`: #6383's routine-write guard and gateway sync run as landed. The thread event
  opt-in hook runs after them, under the same guard (the hook takes only the watcher's lock and the
  store lock, and nothing takes those before the guard).
- `store.rs`: both new tables (`webhook_capture_arms`, `scheduled_task_threads`).
- `edit.rs`: webhook signatures go through #6383's `validate_signature`, and the event kinds are
  checked by `validate_and_normalize`.
- MCP `schedule.*`: the trigger input carries both `captureMode` and the event fields. `mcp_event`
  and `thread_event` refuse `captureMode` like the other webhook options. The catalog keeps #6383's
  webhook text and adds the two event trigger lines.
- TypeScript: client-runtime keeps #6383's capture and delivery mappers next to
  `isAppScheduleView`, the contracts tests keep both suites, and `packages/contracts-rs` is
  regenerated.
- Size limit: with #6383's webhook text, `schedule.create` and `schedule.update` exceeded the 7,500-byte
  `goat_describe` cap (7,758 and 7,565 bytes with the output schema). Only B-15's additions were
  shortened: tighter event trigger lines and description on create, no length limits on the create
  `server` field, and plain objects for update's payload predicates (the server still validates
  them in full). #6383's text is unchanged. Both now pass the describe size tests.

## Update 2026-12-19: merge with #6401 (B-06 webhook classifier and delivery mode)

#6401 landed first (webhook `semanticFilter`, `deliveryMode` run/post, `schedule.test_filter`,
stored webhook routing). The branch merged `origin/goat2` at `445fc655a5` once, on top of
`568fe85e6617` (no rebase):

- `schedule_writes.rs` takes #6401's version. #6401 moved the update trigger conversion to
  `goat2_host_ports::core::mcp_ops::schedule_update_trigger`, which now also takes the stored
  schedule and goes through B-15's `update_trigger` (an omitted `mcp_event` / `thread_event` filter
  keeps the stored one). Host-core gains one argument and no lines.
- `scheduled_tasks/`: #6401's `contract_views.rs` owns the task view and run result conversions,
  so they left `convert.rs` (identical bodies). The service keeps #6401's locked view and calls the
  thread event opt-in hook from it. The store keeps both sides' tests.
- MCP `schedule.*`: `mcp_event` and `thread_event` refuse every webhook option through #6401's
  `sets_webhook_options` (now including `semanticFilter` and `deliveryMode`) plus `captureMode`,
  with tests. B-15's duplicate webhook filter converter is gone in favor of #6401's
  `convert_webhook_filter`.
- File size: the merged `mcp/schedule.rs` would have been 1,159 lines (both sides were under
  1,000). B-15's event trigger inputs and validation moved to `mcp/schedule_events.rs`, and #6401's
  `schedule.test_filter` arguments and validation moved unchanged to `mcp/schedule_test_filter.rs`,
  both re-exported at the same paths. `schedule.rs` is 915 lines.
- Catalog: #6401's shorter field descriptions are kept. `schedule.update` with the output schema was
  7,769 bytes, so B-15's `server` and `filter` there became plain types with a one-line shape
  description (the server still validates them in full). The `eventKind` list stays.

## Update 2026-12-20: clean rebase onto `origin/goat2` (`63c9a8de2`, #6842) + PABCD closure

Rebased `feat/bot-sprint-w1-c-mcp-events` linearly onto `origin/goat2` (`63c9a8de2480`),
eliminating earlier merge commits and preserving upstream B-05 (`app_event`, #6452), B-09 (mobile
routine CRUD & phone policy, #6416), B-14 (`freshSession`, #6495), and `#6822..#6842`:

### 4-Layer Vertical Wiring Summary

| Layer | Surface | Wired Changes |
|---|---|---|
| 1 Core | `goat2-host-scheduler`, `goat2-host-ports`, `goat2-host-bot`, `goat2-host-core`, `goat2-host-ws` | `mcp_event_trigger.rs` (+ RAII `InFlightGuard`), `thread_event_trigger.rs`, `scheduled_tasks/{mcp_event,thread_event,convert,edit,mod,quiet_endings,service,service_tests,store,time}.rs`, Hub archive `is_event_triggered()` local-only, WS `list_app_tasks`, B-09 phone policy `LocalUiOnly` for `McpEvent`/`ThreadEvent` |
| 2 Contracts | `goat2-contracts`, `packages/contracts-rs`, `packages/contracts` | `ScheduledTaskSchedule::{AppEvent,McpEvent,ThreadEvent}`, regenerated JSON schemas & TS bindings (`GOAT2_CONTRACTS_BLESS=1`), `ScheduledTaskAgentSchedule` & `ScheduledTaskUpsertSchedule` |
| 3 MCP / UI | `goat2-host-mcp-catalog`, `goat2-host-ports/src/mcp`, `packages/client-runtime`, `apps/web` | `catalog/schedule.json` (B-14 `freshSession` text + B-15 triggers under 7,500 B describe cap), `mcp/schedule*.rs`, `core/mcp_ops.rs`, `scheduledTasksMethods.ts` (`isAppScheduleView`), `TeamRoutinesPanel.tsx` (`app_event` + `webhook` + explicit throw for `mcp_event`/`thread_event`) |
| 4 Defaults / Docs | Opt-in guards & devlog | Hidden behind `list_app_tasks` for app clients; `ThreadEventOptInHook` keeps zero card subscriptions when unused; this devlog updated |

### Rebase & Audit Fixes

- **Unified event-trigger predicates**: `StoredSchedule::is_event_triggered()` covers `Webhook | AppEvent | McpEvent | ThreadEvent` across failure backoff (`quiet_endings.rs`), timing/resume (`service.rs`), and Hub archive export/validate (`archive/routines.rs`), while `is_event_driven()` stays scoped to `Webhook | AppEvent` for `runner/webhook.rs::snapshot_drift`.
- **Ratchets**: Extracted `scheduled_tasks/service.rs` unit tests to `scheduled_tasks/service_tests.rs` so `rust-file-lines-over-1000` passes at `134 / 134` and `host-core-src-lines` passes at `91460 / 91495` with zero ceiling raises.
- **Describe cap**: Preserved upstream B-14 `freshSession:true` text in `catalog/schedule.json` and trimmed 27 B from B-15's two guide lines so `schedule.create +outputSchema` stays at `7,487 B` (`<= 7,500 B`).
- **Phone policy (A-Gate, fail-first RED->GREEN)**: Widened `is_local_ui_only_schedule` in `crates/goat2-host-ws/src/ws/phone_policy_routines.rs` to keep `McpEvent` and `ThreadEvent` routine writes `LocalUiOnly` (`phone_routine_writes_keep_mcp_and_thread_event_triggers_local_ui_only` failed before the fix and passed after).
- **Independent Neon C-Gate review (`invoke_subagent`)**: Verdict **PASS** (`0 P0`, `0 P1`, `1 P2`, `5 P3`). Closed the single P2 by adding `InFlightGuard` (`Drop`) in `mcp_event_trigger.rs` so `Admission::in_flight` releases on cancellation or panic.

### Verification Proofs (`2026-12-20`)

- Base SHA: `63c9a8de24800eb2c76c24ac2d38e7d3f9ce9d6d` (`origin/goat2`)
- `cargo fmt --check`: clean.
- `CARGO_BUILD_JOBS=2 cargo clippy --locked` (`--all-targets -- -D warnings`) on `goat2-contracts`, `goat2-host-mcp-catalog`, `goat2-host-mcp`, `goat2-host-ports`, `goat2-host-scheduler`, `goat2-host-core`, `goat2-host-bot`, `goat2-host-ws`, `goat2-host-cli`, `goat2-host`: clean (0 warnings).
- `TMPDIR=/tmp CARGO_BUILD_JOBS=2 cargo test --locked`:
  - `goat2-contracts --test generated`: 7 passed, 0 failed.
  - `goat2-host-mcp-catalog`: 36 lib + 2 integration passed, 0 failed.
  - `goat2-host-mcp --lib`: 342 passed, 0 failed (incl. `tier1_describe_full_fits_under_antigravity_8kib_cap_for_all_entries`).
  - `goat2-host-ports --lib`: 509 passed, 0 failed.
  - `goat2-host-scheduler`: 151 passed, 0 failed (re-verified `mcp_event_trigger` after `InFlightGuard` fix).
  - `goat2-host-ws --lib`: 576 passed, 0 failed, 1 pre-existing ignored (incl. RED->GREEN `phone_routine_writes_keep_mcp_and_thread_event_triggers_local_ui_only`).
  - `goat2-host-bot --lib`: 398 passed, 0 failed.
  - `goat2-host-core --lib`: 673 passed, 0 failed, 1 pre-existing ignored.
- TypeScript / Web:
  - `pnpm --filter @goat2/contracts typecheck`, `pnpm --filter @goat2/client-runtime typecheck`, `pnpm --filter @goat2/web typecheck`: exit 0.
  - `pnpm --filter @goat2/contracts test`: 152 files passed.
  - `pnpm --filter @goat2/client-runtime test`: 427 files / 5,173 tests passed.
  - `pnpm --filter @goat2/web exec vitest run src/settings/routines/`: 16 files / 124 tests passed.
  - `pnpm lint:oxlint` on all 10 changed TS/TSX files: 0 warnings, 0 errors.
- Gates:
  - `pnpm check:ratchets`: exit 0 (`rust-file-lines-over-1000` `134/134`, `host-core-src-lines` `91460/91495`, `prompt-budget` `15119/15129`, `mcp-catalog-codegen` in sync, unwired seams clean).
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
  - `node scripts/check-surface-parity.ts --no-diff`: 0 findings.
  - `python3 scripts/check-layers.py --manifests`: 0 violations.

### NOT RUN

- Full `cargo test --workspace` and `goat2-host` integration test binaries (deferred to GitHub PR CI).
- Live browser screenshot capture for `TeamRoutinesPanel.tsx` (16-line type narrowing only; no visible UI/layout/style change; `TeamRoutinesPanel.test.tsx` 11/11 passed; coordinator can capture/attach before/after screenshots if the PR `UI screenshot` gate requires them).
- Mobile Release simulator build/E2E (no `apps/mobile` files modified; Linux host).
