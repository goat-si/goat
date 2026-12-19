# Bot sprint W1-A: webhook routines end to end (B-01, B-04, B-03 backend and contracts)

## Goal

A webhook routine can be created and changed from the owner's apps (WebSocket) and from agents
(MCP). It answers at its URL as soon as it is saved and again after a restart. It verifies the
common senders (URL token, GOAT 1 body HMAC, GitHub, Slack, Standard Webhooks / Svix), drops
repeated deliveries, and can capture a sample request and list, test and replay deliveries. The UI
in `apps/web/src/settings/routines/*` belongs to lanes W1-D and W1-E and is not touched here.

## Baseline & Audit Evidence

Baseline `origin/goat2` 441e3b2f40 (2026-12-18), merged once with `origin/goat2` 0beb932af2
(2026-12-19, at the coordinator's request). Read on the baseline:

- WS create and update refused webhook routines
  (`crates/goat2-host-core/src/core/commands/execute_11_13.rs` @441e3b2f40 :123-130 and :251-259),
  as did MCP (`crates/goat2-host-mcp/src/mcp/call_pipeline/validate.rs` :737-761,
  `crates/goat2-host-ports/src/core/mcp_ops.rs` :405-437) and CLI `schedule run`
  (`crates/goat2-host-cli/src/cli/domains/schedule_cmd.rs` :170-175).
- The ingress gateway (`crates/goat2-host-core/src/gateway/mod.rs`) learned endpoints only from
  the manual admin POST `/api/gateway/webhooks`. No routine was ever registered.
- Gateway auth was HMAC only, with no URL-token mode although the contract documents one.
- Deliveries stored a summary row only, so nothing could be inspected or replayed.
- GOAT 1 (`apps/server/src/scheduledTasks`) puts the token in the path, answers 404 for a wrong
  token, and keeps redacted headers and query, a 64 KiB body and the rendered prompt per delivery
  (retention 50, plus 20 filtered).

Red first (observed). `token_mode_routine_is_live_at_its_url_without_manual_registration` in
commit 996b70a6d0 failed on the baseline behaviour with `left: 404, right: 200` and passes now.
Each review fix also has a regression that failed on the reviewed head and passes now (see below).

Plan audit by Grok 4.7 in 2 rounds. Round 1 returned FAIL with one P0 and four P1s. The P0 was that
the path token would be copied into the stored path and `{{request}}`. The P1s were that bot pause,
resume and delete bypassed the write hook, that removing the refusal also dropped the remote
refusal, that an unknown scheme string makes `production()` and so host start fail after a
downgrade (and `webhook_deliveries` needs its own column migration), and that new fields inside
`deny_unknown_fields` structs break older decoders. Round 2 resolved those, and its remaining
precision items (404 wording, NULL `auth_mode`, legacy-valid rows) were folded into the plan.

C-gate review by Astra 6.3 (high, default tier) in 3 rounds.

- Round 1 at 609bd0f3b1 returned FAIL with four P1s. Three were fixed in 6940782c34. A WS update
  that omitted `filters` dropped them. Capture could take a request queued before arming. CLI
  `schedule delete` bypassed the live gateway. The fourth (boot reconcile owning `sched_` endpoints)
  was rebutted with evidence and accepted in round 2, since the scheduler admits a delivery only for
  an existing task id.
- Round 2 at 73e06da504 returned FAIL with two P1s, both fixed in 326f1cbcdf. Dispatching another
  request moved the capture boundary, so capture now keeps a durable arming time. A W1-E team
  routine with a webhook trigger would have had its step tokens rewritten, so that combination is
  refused.
- Round 3 at 326f1cbcdf returned PASS with 0 P0 and 0 P1.

## Decisions

The lane made these without explicit guidance. Each one is visible in code and tests.

1. A routine without a signature authenticates with its URL token (path, `Authorization: Bearer`
   or `X-Webhook-Secret`). A signature selects one HMAC mode (`hmac` by default, `github`,
   `slack`, `standard_webhooks`), and HMAC modes ignore the path token. A wrong, missing or
   conflicting token and an unknown hook all answer 404, as in GOAT 1. HMAC failures keep 401.
2. Capture mode keeps the first fresh request received after it was armed (outcome `captured`,
   no run, no model call) and switches itself off in the same database transaction. The arming
   time is kept in `webhook_capture_arms`, so dispatching other requests never moves it. A
   request queued before arming, or one already admitted before a restart, runs normally.
3. Test and replay are owner actions. They skip the sender's credential check, go through the same
   durable outbox and intake as a real request, and record `signatureVerified: false`. Replay
   refuses a body that was not stored whole (over 64 KiB or not UTF-8).
4. The URL token reaches the owner's local WebSocket views only (`webhookPath`). MCP and agent JSON
   keep `webhookUrl` null with the existing reason, and phone and temporary web sockets get the
   view with `webhookPath` removed (W1-E's `strip_nonlocal_scheduled_task_fields`).
5. `scheme`, `secret` and `captureMode` are write-only inside the closed schedule shapes, because
   older decoders deny unknown fields. Views carry `webhookAuth` and `captureMode` instead. A
   schedule sent back without them keeps the stored values. An omitted `filters` or `dedupe`
   keeps the stored one and `[]` clears it, on WS as on MCP. Changing the scheme needs the
   secret again.
6. A signed routine needs its secret on create. MCP `signature.secretRef` is spent by the save,
   after the write gate, and the raw value lives only in the gateway's secret store.
7. New gateway schemes are stored as `scheme='standard'` plus a nullable `auth_mode` column with
   fields an older binary accepts, so that binary fails closed and still starts. The new loader
   skips rows it does not recognise.
8. When the gateway sync fails after a committed routine save, the save returns an error that
   asks for another save. Bulk bot lifecycle writes log each failure and go on, and boot reconcile
   repairs token-mode endpoints.
9. Team routines cannot take a webhook trigger yet. The save is refused, and a legacy row's
   delivery settles as failed before any template rendering.
10. `goat2 schedule delete` goes through the running host. It deletes in the database only when the
    host reports `host_not_running`.
11. Line budgets hold by placing the routine sync, the WS frame handlers and the webhook model in
    `goat2-host-ports` (`scheduled_tasks/gateway_sync.rs`, `ws_webhooks.rs`, `webhook_model.rs`) and
    request building in `goat2-host-gateway` (`webhooks::inbound_request`).
12. The pure helpers first proposed for `packages/goat2-client/src/shared/scheduledTaskWebhook.ts`
    were dropped, because nothing consumes them until the routines UI lands and the unwired-seams
    ratchet forbids orphan exports. In `scripts/surface-parity.json` the web, desktop and hosted
    surfaces of the four new frames are `tracked:#6343` (the W1-D webhook UI pull request).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `bot-sprint/w1-a-webhooks` | Lane W1-A | B-01, B-04, B-03 backend and contracts | PR #6383, local head after this entry (2026-12-19) |

Code commits are 996b70a6d0 (red first), be0a88fae7 (implementation), 6940782c34 (review round 1),
19668454b9 (merge of 0beb932af2), 73e06da504 (file budgets), 326f1cbcdf (review round 2) and
f39eacd0af (surface-parity classification only), then aad6992abc (two pre-merge verifier findings,
below). Subagents were Kimi 3.1 (gateway schemes, dedup
and store) and Grok 4.7 (plan audit, then TS contracts and client-runtime). The lane caught and
fixed a fail-closed bug in the delegated token compare (every token was rejected) through that
slice's own tests before committing.

## Verification Proofs

Fresh on 326f1cbcdf, run per crate with `RUST_TEST_THREADS=4 cargo test --no-fail-fast -p <crate>`.

| Crate or target | Result |
|---|---|
| goat2-contracts | 914 passed, 0 failed |
| goat2-host-gateway | 75 passed, 0 failed |
| goat2-host-ports | 395 passed, 0 failed |
| goat2-host-scheduler | 80 passed, 1 failed (pre-existing, see below) |
| goat2-host-mcp-catalog | 36 passed, 0 failed |
| goat2-host-mcp | 325 passed, 0 failed |
| goat2-host-mcp-dispatch | 624 passed, 2 failed (pre-existing on 0beb932af2, see below) |
| goat2-host-ws | 532 passed, 0 failed |
| goat2-host-cli | 123 passed, 0 failed |
| goat2-host-bot | 337 passed, 8 failed at load average 20-27. The 8 rerun by exact name with `--test-threads=1`: 8 passed |
| goat2-host-core | 649 passed, 0 failed |
| goat2-engine-acp | 1121 passed, 0 failed (`timeout_kills_grandchild_process_group` skipped, it hung under load in an earlier run and passed alone) |
| goat2-host `--test mcp_schedule` and `--test phone_ws` | 36 passed, 0 failed |

Also on 326f1cbcdf: `cargo clippy --all-targets -- -D warnings` is clean for the ten touched crates,
`pnpm -r typecheck` and `pnpm lint:oxlint` are clean, `node scripts/check-ratchets.ts` passes, and
package tests pass in full for @goat2/contracts (1102), @goat2/client-runtime (5091) and
@goat2/client (2605). On f39eacd0af `node scripts/check-surface-parity.ts` reports 0 findings and
`node scripts/check-discipline.ts 441e3b2f40 HEAD` reports 0. The generated
`packages/contracts-rs` was re-blessed after the merge (`generated` test 7 of 7).

Review regressions, red on the reviewed head and green now:
`websocket_update_keeps_omitted_filters_and_clears_them_with_an_empty_list` (red on 609bd0f3b1),
`the_sample_is_the_first_request_after_arming_even_when_both_were_queued` and
`a_team_routine_cannot_take_a_webhook_trigger` (red on 73e06da504).

Web evidence. The demo web app (`pnpm --filter @goat2/web dev`, which runs on the fake host this
lane edits) rendered with no page errors on 326f1cbcdf, and its Routines panel shows the fake
host's not-available answer.

Pre-existing and not caused by this lane:

- `cadence_tests::ticker_loop_backs_off_on_claim_error_and_empty_due_claim_and_wakes_on_notify_or_shutdown`
  fails the same way at 441e3b2f40 on this machine (shutdown took 1.6 s against a 500 ms bound).
- `control::tests::setting_descriptors_match_all_host_settings_fields_with_zero_drift` and
  `mcp::control_extended::tests::settings_schema_matches_host_settings_and_control_allowlist` fail
  the same way at 0beb932af2. `HostSettings` gained `modelFavorites` in #6344 without a matching
  setting descriptor or schema entry.

NOT RUN: `cargo test --workspace`.
NOT RUN: `cargo test -p goat2-host` beyond `mcp_schedule` and `phone_ws`.
NOT RUN: Windows, mobile builds and the simulator (no `apps/mobile` change).

### Pre-merge verifier findings (aad6992abc)

The pre-merge verifier found two more P1s on 326f1cbcdf. Both are fixed in aad6992abc.

1. `apps/web/src/__tests__/seamContracts.test.ts` failed because `list_webhook_deliveries` and
   `rotate_webhook_token` are LocalUiOnly on phones by design and were missing from its desktop-only
   set. The set now lists them, and a new check asserts that all four webhook frames (list, rotate,
   test, replay) are LocalUiOnly in `crates/goat2-host-ws/src/ws/phone_policy.rs`. Phone policy is
   unchanged. Red on 326f1cbcdf, and on aad6992abc `vitest run src/__tests__/seamContracts.test.ts`
   passes 4 of 4.
2. A task write committed under the store lock, but its gateway sync ran after the lock was
   released. Two quick signing-key updates could finish out of order and leave the gateway with the
   older key. `ScheduledTaskService` now holds one webhook write lock across each routine write and
   its gateway sync (`crates/goat2-host-ports/src/scheduled_tasks/service.rs`).
   `gateway_sync_tests::a_stale_in_flight_sync_never_overwrites_a_newer_signing_secret` pauses the
   first sync with a gate, runs a second update, then releases the first. It uses the real service,
   `GatewayRoutineSync` and both SQLite stores. It fails with the lock removed (the gateway keeps
   the old key) and passes with it.

Fresh on aad6992abc: `cargo test -p goat2-host-ports` 396 passed, 0 failed. goat2-host-scheduler
80 passed and 1 failed, the same pre-existing cadence test listed above. `cargo clippy
--all-targets -- -D warnings` on the touched crates exit 0, `node scripts/check-ratchets.ts` exit 0,
`node scripts/check-surface-parity.ts` 0 findings, `node scripts/check-discipline.ts` 0 findings.
Other crates are unchanged since 326f1cbcdf and were not rerun.

## Open Gaps

1. UI (lanes W1-D and W1-E, #6343) should show `webhookPath` joined to the host address,
   `webhookAuth`, the capture switch, deliveries, test, replay and rotate. The client methods exist
   in `packages/client-runtime/src/goat2/scheduledTasksMethods.ts`. A comment in
   `apps/web/src/settings/routines/globalSettings.ts` still cites the removed refusal.
2. There is no public URL yet. Without a GOAT Connect tunnel the sender must reach this host's own
   address, and relay delivery (signed receive time, GET/PUT/PATCH as in GOAT 1) is not wired.
3. Team routines with a webhook trigger need the webhook template applied inside each step prompt
   only, keeping `{{steps.*}}` and `{{gate.*}}` tokens.
4. Review P2s to fix forward. The task write and its capture-arming row commit separately, and a
   capture armed by an earlier unreleased head of this PR has no arming row (it falls back to
   `updated_at_ms`). CLI host discovery reports a failed `/health` as `host_not_running`, so
   `schedule delete` can still fall back to the database then. A manual
   `/api/gateway/webhooks` registration under a routine's id is replaced by the routine at the next
   boot.
5. MCP `schedule.run` still refuses webhook routines, and the stored GOAT 1 `dedupe.replayKey` and
   `coalesceKey` templates are kept but not applied.
