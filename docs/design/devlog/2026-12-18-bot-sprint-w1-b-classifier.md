# Bot sprint W1-B: natural-language webhook classifier, 0-LLM post mode, schedule.test_filter (B-06)

## Goal

A webhook-triggered scheduled task can:

- hold back events that do not match a plain-language condition (`semanticFilter: { instruction, minConfidence }`),
  checked by an LLM classifier after the JSON-path `filters`;
- deliver an admitted event without starting an agent turn (`deliveryMode: "post"`): the prompt template is
  rendered, credentials redacted, and posted to the bound thread as a notice;
- be dry-run against a sample payload with the MCP tool `schedule.test_filter` (filters, classifier, rendered
  preview), with nothing recorded and nothing fired.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `441e3b2f40` (2026-12-18). Delivered as one squashed commit on `a8a8b7db1a` (after #6354 B-10 and #6344).
- Observed (reading code at the baseline):
  - `crates/goat2-host-scheduler/src/runner/webhook.rs` admits a delivery with JSON-path filters only
    (`webhook_template::failed_filter`) and always dispatches an agent turn (`dispatch_task_inner`).
  - `crates/goat2-host-ports/src/scheduled_tasks/webhook_template.rs` renders the prompt with every value inside a
    per-delivery `webhook-data-<nonce>` frame and redacts credential headers and query values.
  - `StoredSchedule::Webhook` and `TaskRecord` are built with exhaustive struct literals in
    `crates/goat2-host-cli/src/cli/tests.rs` (another Wave 1 lane's crate) and `crates/goat2-host-bot` tests.
  - MCP `schedule.create` / `schedule.update` refuse every webhook schedule through `Unshipped::WebhookSchedule`
    (`crates/goat2-host-ports/src/core/mcp_ops.rs` `schedule_create_refusal`, switch in
    `crates/goat2-host-ports/src/unshipped.rs`, owned by another Wave 1 lane).
  - The host already has a structured text-generation route (`text_generation_route`,
    `EngineFactory::generate_text` / `generate_text_isolated`); only the Claude driver proves a tool-free call
    (`text_completion_isolation`).
  - `schedule.create` `goat_describe` with its output schema sits just under the 7,500 B Antigravity ratchet
    (`crates/goat2-host-mcp/src/mcp/describe/tests.rs`).
- GOAT 1 comparison: GOAT 1 webhook tasks (`webhookTemplate.ts`, `webhookFilter.ts` at `916b5ccc1b2`, cited in
  `webhook_template.rs`) have JSON-path filters and always run the agent; no semantic filter, post mode or dry-run
  tool exists there, so B-06 is new behaviour.

## Wiring table (P)

| Layer | Where | What |
|---|---|---|
| Core types and rules | `goat2-host-ports/src/scheduled_tasks/webhook_routing.rs` | `StoredWebhookRouting` (`semanticFilter`, `deliveryMode`), bounds, `post` needs a bound thread |
| Classifier port | `goat2-host-ports/src/scheduled_tasks/semantic_filter.rs` | `EventClassifier`, framed and redacted request, strict verdict parsing, threshold (fail closed), `ProviderEventClassifier` (isolated call only) |
| Rendering | `goat2-host-ports/src/scheduled_tasks/webhook_template.rs` | per-filter results, body credential redaction, output bounded while it is built, `render_post` |
| Dry run | `goat2-host-ports/src/scheduled_tasks/webhook_dry_run.rs` | sample to `PendingWebhook`, filters, classifier after filters, bounded run/post preview, target |
| Storage | `goat2-host-ports/src/scheduled_tasks/store.rs` | `webhook_routing_json` column (new and migrated databases), task and routing in one savepoint, `begin_webhook_post` (pending to posting only while the task exists and is enabled), `record_webhook_filter_reason` |
| Service | `goat2-host-ports/src/scheduled_tasks/service.rs` | routing on create/update (keep, clear, drop on non-webhook, revalidate every write), `webhookRouting` on views, classifier slot |
| MCP args | `goat2-host-ports/src/mcp/schedule.rs`, `api.rs`, `core/mcp_ops.rs` | trigger fields, `ScheduleTestFilterArgs` + validation, `convert_webhook_routing`, `run_schedule_test_filter` |
| Host wiring | `goat2-host-core/src/scheduled_tasks/mod.rs`, `core/schedule_writes.rs` | `Host::webhook_event_classifier`, create/update pass routing |
| Runtime | `goat2-host-scheduler/src/runner/webhook.rs`, `dispatch.rs` | settle earlier admission first, classifier step, re-check after the model call, 0-LLM post with bot/archived checks |
| MCP surface | `goat2-host-mcp-catalog/src/catalog/schedule.json`, `goat2-host-mcp`, `goat2-host-mcp-dispatch`, generated tool lists | `schedule.test_filter` (local, thread callers only); new fields on `schedule.create` / `schedule.update` |

## Decisions

- Routing is stored beside the task row (`scheduled_tasks.webhook_routing_json`), not as new fields of
  `StoredSchedule::Webhook` or `TaskRecord`, so the exhaustive literals in `goat2-host-cli` tests keep compiling and
  the generated TypeScript contracts do not change. Old rows read as "no routing"; the task and its routing are written
  in one SQLite savepoint. Consequence: the desktop UI does not show or edit the routing yet; MCP views do
  (`webhookRouting`).
- MCP input puts `semanticFilter` and `deliveryMode` inside the webhook `schedule` object next to `filters`. On update each
  given field replaces the stored one, `null` clears it, omitted fields are kept. Routing arrives inside `schedule`,
  so the existing privilege ceiling of `schedule.update` applies. These fields take effect on MCP once the
  `Unshipped::WebhookSchedule` switch is lifted by its owning lane; the runtime, storage and `schedule.test_filter`
  work now. #6383 has since lifted the switch (see the merge section below).
- The classifier fails closed (no model, model not provably tool-free, timeout, call failure, malformed answer): the
  delivery is recorded as `filtered` with the reason. It passes only when the model says it matches with at least
  `minConfidence` (default 0.7), and it runs only after the JSON-path filters pass.
- The classifier runs only through `generate_text_isolated` on a driver whose `text_completion_isolation` is tool-free
  (C-gate round 1). Webhook text is untrusted; a model that can read files could copy them into its reason, which the
  delivery record and the dry run return. Today only the Claude driver qualifies; with another background model the
  filter holds every event back with "cannot prove it runs without tools".
- The classifier sees the request only inside the `webhook-data` frame, with header, query and body credentials
  redacted (`goat2_secret_redaction`) and the body cut to 16 KiB.
- `post` text is unframed (it goes to a person, not a model), credentials redacted, bounded while built and cut to
  8,000 characters. A post is written at most once: the admission moves to `posting` in the same statement that checks
  the task still exists and is enabled; a host that stops mid-post records the delivery as failed with that reason.
  Posts to bot conversations take the same admission ticket and output checks as bot runs; archived threads and bots
  are refused.
- Board posting (`postBoardId`) was built in round 0 and removed after C-gate round 1: the board store derives an
  event's provenance from the poster only, so webhook text posted as a personal member thread would read as that
  member's trusted text. It needs a board API for host-relayed untrusted posts first.
- The runner reads a task and its routing under one store lock and keeps that snapshot. After a classifier call, again
  under the store lock that claims a post, and again inside dispatch after the bot checks, the delivery is held back if
  the task was deleted, disabled, or changed anything that shapes the delivery (prompt, trigger, binding, session,
  notifications, creator model/mode/folder, gate script, timing, signature secret ref, routing). A delivery whose input an earlier pass
  already admitted is settled from the target log before any classification.
- `schedule.test_filter` is local (`hostRoutable: false`), records nothing, and needs a calling thread: outside MCP
  clients are refused (it can call this host's model). `schedule.create` schema descriptions that repeated the guide
  were shortened, and its routing fields are type-only, to stay under the describe ratchet without loosening it.

## Review

- Delegated slices: Grok 4.7 (scheduler runtime) and Kimi 3.1 (MCP surface) both stopped on provider HTTP 429 rate
  limits after drafting their slices; the lane owner reviewed, completed and verified both.
- C-gate round 1 (Astra 6.3, high, default tier) on `a52eaa122c`: 9 P1. All fixed in `7a6f9d0373` (see Decisions) with
  regression tests (deleted and edited task during classification, earlier admission, archived target, isolation,
  body redaction, bounded rendering, unknown board field refused).
- C-gate round 2 on `b0def87fa2`: 3 P1 (post built the unbounded run prompt first; stale settings such as a removed
  gate script or a rebind during the bot checks; JSON bodies had fewer credential-name checks than forms). Fixed in
  `5cace73c15`: one renderer per delivery, a full settings snapshot compared after the classifier and again under the
  store lock that claims a post, and the webhook credential-name rule applied to JSON fields at any depth (`author`
  stays readable).
- C-gate round 3 on `5cace73c15`: 1 P1 (task and routing read in separate lock steps; dispatch only checked
  existence). Fixed in `c2aa2022cf`: task and routing read under one lock, and dispatch re-checks the delivery's snapshot
  after the bot checks and before any side effect.
- C-gate round 4 on `c2aa2022cf`: **0 P0/P1**, 2 P2 (Clippy `too_many_arguments` on the dispatch signature; an
  unreadable routing read as the default during the drift check). Both fixed in the final commit (`WebhookFiring`
  context; unreadable routing refuses).

- PR #6401 verifier (BOT-VERIFIER-ASTRA) on `83f6b0680a`: two ratchet overruns (`scheduled_tasks/mod.rs` over 1,000
  lines; one new production `.expect()`), header/query values not passed through the secret ruleset, the
  dry run not scrubbing the saved signature header, and routing merged from a copy read before the locked update.
  Fixed in a follow-up commit on top of `83f6b0680a` with red-to-green tests (the two redaction tests fail with
  the fixes disabled and pass with them).

## Merge with #6383 (inbound webhook routines, 2026-12-19)

The PR branch took one merge of `origin/goat2` (`96ba69dc85`, which includes #6383) on top of `b803849d72`, with no
rebase. Seven files conflicted. Each resolution keeps both sides:

- `ScheduleTriggerInput` and the `schedule.create` / `schedule.update` input schemas carry `captureMode` next to
  `semanticFilter` and `deliveryMode`. A trigger that sets `captureMode` is a full trigger write, so it is never
  treated as a routing-only update.
- `ScheduledTaskService` keeps the routine write guard and the gateway endpoint sync after commit (create, update),
  and keeps the routing write, its `check_routing` validation and the locked routing patch inside the same store lock.
  A webhook create returns the view read after the sync, as #6383 does.
- The webhook intake settles a prior admission first, then refuses team routines, then handles capture mode, and only
  then renders, classifies and posts or runs. A captured request is never classified, posted or run (0 LLM). For a
  `post` task the stored sample preview is the bounded, redacted post text.
- The request log #6383 stores per delivery records the post text for `post` and the run prompt for `run`, and no
  rendered text for a filtered delivery (JSON filter or semantic filter).
- `goat2-host-core` keeps `peer_schedule_webhook_refusal` from #6383 and the routing patch helpers from B-06.
- `resolve_gate_context` moved next to `resolve_new_thread_defaults` in `runner/thread_defaults.rs`, keeping
  `runner/dispatch.rs` at 875 lines after #6383 and B-07 grew it.
- Test fixtures gained the new fields (`capture_mode`, `scheme`, `request`). The signed-routine dry-run fixture now
  saves a signing secret, which #6383 requires.

New regression test: `capture_mode_skips_the_classifier_and_the_post` (scheduler). With the capture preview switched
back to the run renderer it fails, and it passes with the merge resolution. A trigger with `captureMode` is also
checked as a full trigger in `routing_only_triggers_and_patches_from_mcp_input`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-sprint-w1-b-classifier` | W1-B | B-06 | single commit on `a8a8b7db1a`, SHA in the delivery report (2026-12-18) |

## Verification Proofs

Final delivery head: one squashed commit on `origin/goat2` `a8a8b7db1a` (run 2026-12-18 on a 4-core Linux VM, Rust 1.95; the
squash only changed two synthetic test tokens to runtime-built strings and resolved one conflict with B-10's
`update_task_checked`):

- `cargo test --no-fail-fast -p goat2-host-ports -p goat2-host-scheduler -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-mcp-dispatch -p goat2-engine-claude -p goat2-engine-acp -p goat2-engine-sdk`:
  library suites goat2-host-ports 420, goat2-host-scheduler 84, goat2-host-mcp 328, goat2-host-mcp-catalog 36,
  goat2-host-mcp-dispatch 625 (1 ignored, **2 failed**), goat2-engine-claude 168; 68 binaries, 2,304 passed.
- The 2 failures (`control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift`,
  `mcp::control_extended::tests::settings_schema_matches_host_settings_and_control_allowlist`) are on the base: the same
  two fail on a clean `origin/goat2` `a8a8b7db1a` checkout (`modelFavorites` from #6344 is a `HostSettings` field missing from
  the setting descriptors and `SETTINGS_SCHEMA`). This branch changes no settings code.
- `cargo test -p goat2-host-core`: exit 0 (library 651 passed, 1 ignored).
- `cargo clippy` on the same nine crates `--all-targets -- -D warnings`: exit 0.
- `cargo fmt --all -- --check`: exit 0. `node scripts/mcp-catalog-codegen.ts --check`: in sync.
- No secret-shaped literal in `git diff origin/goat2..HEAD` (`sk-`, `ghp_`, `xox?-`, `AKIA` checked).
- NOT RUN: `pnpm` checks (no TypeScript source changed besides the generated pi read-target list, covered by the catalog
  codegen check); the workspace-wide `cargo test`; CI opt-in jobs (run after the PR opens).

## Open Gaps

- Board target for `post` (needs untrusted host-relayed board posts in `goat2-board`).
- Desktop/web UI and contracts for the routing (apps/web is another lane's).
- The semantic filter needs an isolated background model (Claude today); a Codex-only host holds events back.
- The webhook consumer handles deliveries one at a time, so a slow classifier call (up to 60 s) delays later deliveries.
- No display label for `goat_schedule_test_filter` in `packages/shared` (generic presentation is used).
