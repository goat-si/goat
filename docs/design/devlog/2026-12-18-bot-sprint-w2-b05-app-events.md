# Bot sprint W2-B05: native app event triggers (B-05)

## Goal

A routine can run when something happens in a connected app: an email reaches a relay
endpoint, a Slack, Discord or Telegram message arrives (or a Slack reaction), a GitHub
repository changes (instant through a signed gateway webhook), or a
sidecar or connector reports an event. The owner sets it up in Settings > Routines under
"When an app event happens", sends a test event and reads the recent attempts.

Stacked on lane W1-A (`bot-sprint/w1-a-webhooks`, 609bd0f3b1). `origin/goat2` was not
merged in, so the stacked diff holds this lane only.

## Baseline and audit evidence

Read at 609bd0f3b1:

- `ScheduledTaskSchedule` had Interval, FixedTime and Webhook only. Host-core had one
  exhaustive match (`crates/goat2-host-core/src/core/commands/execute_11_13.rs`
  `validate_ws_schedule`).
- `crates/goat2-host-scheduler/src/runner/webhook.rs` `accept_webhook` refused every
  delivery whose endpoint was not a routine as an orphan, so no email or GitHub delivery to
  an admin endpoint could reach a routine.
- Email triggers deduplicated in process memory only
  (`crates/goat2-host-channels/src/email_trigger.rs` `EmailTriggerAdapter`).
- `TurnProvenanceSource` had no app event source.
- Auto-Hub (`crates/goat2-host-bot/src/bot/auto_hub/archive/routines.rs`) treated gate
  scripts and webhooks as local-only, nothing else.
- Mobile reads `ScheduledTask` from `@goat2/contracts`, and its `describeSchedule` and
  `scheduleDraftForTask` narrow that union, so a new view variant would stop
  `apps/mobile` from typechecking.

Plan audit: Grok 4.7 returned HTTP 402 (balance exhausted), so the brief's fallback Terra 6.1
(high) audited in two rounds. Round 1 FAIL (6 P1, 2 P2): queue crash recovery, email
sender verification, legacy rule fallback versus validation, legacy view filtering,
transaction scope across routines, GitHub cursor semantics, call-site audit, targeted tests.
Round 2 FAIL (4 P1, 1 P2): truncated GitHub pages, live-dispatch overlap in recovery, the
firing id prefix outside `is_scheduled_firing_id`, raw email verification, web data flow.
All folded; R1-4 was partly answered with code evidence (already deployed clients map an
unknown schedule to the webhook branch and still decode). AGENTS.md caps review at two
rounds.

## Decisions

The lane made these without explicit guidance.

1. The `app_event` view variant lives in the Rust contract and `@goat2/contracts-rs` (what
   the web routines UI reads). `@goat2/contracts` exports the app event schemas and adds the
   schedule to the upsert union only, and the client-runtime legacy task list skips app
   event routines, so mobile keeps typechecking. Mobile does not show these routines yet.
2. Email and GitHub "instant" connections are gateway webhook endpoints that are not
   routines (admin endpoints); a routine's `connectionId` names the endpoint. A delivery to
   such an endpoint goes to the app event branch; routine endpoints are unchanged and an
   endpoint nobody listens on is still recorded as an orphan.
3. Sender verification: `authVerified` in email JSON counts only when the gateway verified that
   delivery with a signature scheme (HMAC, GitHub, Slack, Standard Webhooks). The gateway
   records this proof per delivery at ingress (`webhook_signature_proofs`, removed with the
   outbox row), so a later endpoint change cannot alter it; a URL token alone and raw
   `message/rfc822` mail are always unverified in this path. The legacy webhook-routine email
   path keeps its baseline rule.
4. Email rules come from the routine (`allowedSenders` and filters) or, when that is empty,
   from the legacy `<dataDir>/email-triggers/<taskId>.toml|json`. No rule rejects every
   email (`no_email_rule`).
5. One event is admitted for every listening routine in one IMMEDIATE SQLite transaction
   (dedup, queue, attempts). Text is clamped to 8,000 characters and the payload to 16 KiB;
   a batch closes at 20 events or 48,000 characters. Attempts keep the newest 200 per
   routine; dedup keys are kept 14 days.
6. Batches run as firing `appev-<batch>` (counted as scheduled, so the recursion guard and
   quiet endings apply). Claims carry a per-process epoch, and the dispatch target is recorded
   on the batch before dispatch (an empty fresh chat from an earlier attempt is reused). Only
   batches a previous process claimed are reconciled from the run records and the recorded,
   bound and fresh targets' logs; they run once only when nothing was recorded, and an
   unreadable log keeps the batch (fail closed).
7. Right before a run the host checks the routine still exists, is on, has the same trigger the
   events were admitted under (batches store it, and coalescing never crosses triggers), every
   event is still in its provider, connection, account and type, its bound chat exists, and the
   catalog still offers the connection. Otherwise the attempt is `rejected`
   (`permission_revoked_before_run` or `routine_changed_before_run`) and nothing runs. Email and
   GitHub push batches wait until the gateway is open.
8. The event reaches the prompt only inside `[UNTRUSTED_APP_EVENT nonce=...]` ...
   `[/UNTRUSTED_APP_EVENT nonce=...]`; event text that imitates a marker is rewritten, secrets
   are redacted, and the run records `TurnProvenanceSource::AppEvent`.
9. Polled GitHub is not part of Stage 1 (Fleet Hub decision 1a after C-gate round 3): instant
   GitHub through the signed gateway webhook path ships, a polled GitHub trigger is refused on
   save, the catalog lists only instant connections, and the web form neither offers nor labels
   polling. Polling waits for forge cursor paging (Open Gaps).
10. Sidecar and connector routines can be saved and tested, but this host has no live sidecar
    or connector event source yet, so the catalog lists none and their runs are rejected by
    the pre-run check. The form shows those providers disabled with a reason.
11. Slack: chat messages trigger routines only after the host's manager admission
    (`admit_event` Accepted), before the chat deduplication keys are recorded and before the Socket
    Mode ACK, so a retryable app event failure makes Slack redeliver and the redelivery is
    deduplicated by the Slack event identity. Untracked channel messages and reactions go
    through the same handoff and a read-only `authorize_app_event`. A message refused by the
    conversation's runtime ceiling triggers nothing. A message with attachments stores its app
    event before the ACK, independent of the attachment delivery that follows (Fleet Hub
    decision 2a).
12. Test events are scoped to one routine, go through the same admission (filters, dedup,
    framing), and need the routine to be on.
13. The three WS frames are local-UI-only for phones, like the webhook delivery frames.
14. Host-core grew by 5 lines (one validation arm, three frame routes, one sink install) to
    stay inside `host-core-src-lines`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-sprint-w2-b05-app-events` | Lane W2-B05 | B-05 app event triggers | stacked PR on `bot-sprint/w1-a-webhooks` (2026-12-19) |

Commits: 9e5b2fbaa0 (contracts and channel sink seam), 274942dc43 (host), 87d12fd9b5 (channel
emits), 81c6a45170 (TS and web), 67bfea37c2 and f0c3bb897e (C-gate fixes), 1cce2587f0 (devlog),
10ebc3cfd4 (Fleet Hub decisions), 8f72abcaf9 (round 4 fix), a3e175b76f (base merge), c99a10eb47
(round 5 fix), then this devlog update. Subagents: Kimi 3.1 (Slack, Discord,
Telegram emits; web form after two Terra runs stopped early), Terra 6.1 (TS contracts and
client-runtime; plan audit). Grok 4.7 was unavailable (HTTP 402).

## C-gate (Astra 6.3, high, default tier)

Round 1 on 81c6a45170: FAIL, 8 P1 (Slack emission before manager authorization and after ACK
of retryable errors, scope not persisted, signature inferred from mutable endpoint config,
recovery target, drain before gateway, GitHub truncation and seeding). Fixed in 67bfea37c2.
Round 2 on 67bfea37c2: FAIL, 6 P1 (lock held across retry, stale batch in recovery, pull request
gaps and ties, shared cutoff, signed-out polling, Slack ceiling refusal and attachments) plus
P2 (queue migration, proof read errors). Fixed in f0c3bb897e.
Round 3 on f0c3bb897e: FAIL, 5 P1. The reviewer confirmed the target locking, reconciliation,
proof error and migration fixes. Open P1s:

1. GitHub polling health is kept per forge host, so one repository's harvest result decides for
   another repository (key it per repository and gate on the batch's repository).
2. Polling activation seeds are not durable: a pause and resume inside one 5-minute tick keeps
   the old cursor and replays what happened while paused.
3. More than one page of updates inside one second is still skipped after three pages (the
   forge harvest cannot page further).
4. One GitHub item is admitted per routine in separate transactions (per-routine cursors).
5. Slack messages with attachments record chat deduplication and ACK before the app event is
   stored, so a retryable failure after the ACK is lost. Round 2 asked for the opposite order
   (no app event before the attachment delivery), so this needs a decision.

P2: merged pull requests lose their merged state in polled events; reactions in DMs report
`isDirectMessage` false.

The lane stopped here under LOOP-PESSIMIST-01: GitHub polling and the Slack attachment path
failed review in each of three rounds. Options for the hub: (a) ship without the polled GitHub
transport (instant GitHub stays) and land polling in a follow-up with forge paging; (b) accept
items 2 to 4 as documented residuals; (c) for item 5, choose "app event before the ACK,
independent of the attachment delivery" (durable) or "after the delivery, best effort" (current).

Fleet Hub decided 1a (ship without polled GitHub; Stage 2 gap) and 2a (Slack attachment
messages store the app event before the ACK). Both landed in 10ebc3cfd4 with the red-first test
`a_message_with_attachments_stores_its_app_event_before_the_ack` (failed at `unwrap_err` on the
previous head, passes after). Round 4 on 10ebc3cfd4: FAIL, 1 P1 (a stale
`repositoriesRequired` member left a web type error) plus P2 wording and a web filter for push-only
catalog items; fixed in 8f72abcaf9. The base moved (W1-A, 34 commits including a goat2 merge) and
was merged in as a3e175b76f. Round 5 on a3e175b76f: FAIL, 2 P1 merge fallouts (a duplicated
fake-host webhook union line, team routine converters reading webhook fields of an app event
schedule); fixed in c99a10eb47 together with a host-side refusal of app event triggers on team
routines. Round 6 on c99a10eb47: PASS, 0 P0 / 0 P1.

## Verification Proofs

Red first (observed): with the new branch in `runner/webhook.rs` removed,
`app_event_tests::an_email_delivery_to_a_relay_endpoint_runs_the_app_event_routine_inside_a_frame`
failed with `left: [], right: [(Started, None)]` (the delivery was dropped as an orphan); with
the branch restored it passed.

Fresh on c99a10eb47 (the merged final head), `cargo test --no-fail-fast -p <crate>`, one crate at a
time:

| Crate | Result |
|---|---|
| goat2-contracts | 916 passed, 0 failed |
| goat2-host-channels | 336 passed, 0 failed |
| goat2-host-connectors | 8 passed, 0 failed |
| goat2-host-ports | 406 passed, 0 failed |
| goat2-host-scheduler | 89 passed, 0 failed |
| goat2-host-slack | 44 passed, 0 failed |
| goat2-host-gateway | 76 passed, 0 failed |
| goat2-host-ws | 543 passed, 0 failed |
| goat2-host-bot | 345 passed, 0 failed |
| goat2-host-core | 651 passed, 0 failed |

Also: `cargo clippy --all-targets -- -D warnings` clean for every crate above (and
goat2-host-slack with `test-support`); `cargo check --workspace --all-targets` clean;
`GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` then the plain run
pass. `python3 scripts/check-layers.py --manifests`: 73 crates, 0 violations.
`node scripts/check-ratchets.ts`: pass (`host-core-src-lines` 91465 of 91495,
`rust-file-lines-over-1000` 134 of 134). `pnpm check:i18n`: 9 languages, 11830 keys, 0
missing. `pnpm lint:oxlint`: clean. `node scripts/check-discipline.ts`: 0 findings.
`pnpm -r typecheck` (web and mobile included): clean. `@goat2/contracts` 1104 tests and
`@goat2/client-runtime` 5093 tests pass. Web routines (`vitest --project unit --project
unit-compiled src/settings/routines`): routines and fake host: 13 files, 79 tests pass.

NOT RUN: the web `browser` vitest project on the lane machine (Playwright expects
chromium_headless_shell-1255 and the machine has 1259); the web subagent's own run of the
browser render test passed and produced the form screenshot used for the PR.
NOT RUN: `cargo test --workspace`, `cargo test -p goat2-host`.
NOT RUN: a live Slack, Discord, Telegram or GitHub round trip (tests use fakes and the
production gateway types).
NOT RUN: Windows, mobile builds and the simulator (no `apps/mobile` change).
NOT RUN: CI, which runs on the PR with `ci:rust-test`, `ci:rust-full` and `ci:web`.

## Pre-verification fix (2026-12-19): GitHub signature proof

An independent pre-verification on PR #6452 at c9698440d7 found one P1. A live GitHub delivery
whose gateway delivery carried no signature proof was recorded as started and queued, and the
catalog listed every gateway endpoint as a GitHub connection, token-only endpoints included.

- `decide` now rejects a live GitHub event without per-delivery signature proof with the reason
  `signature_unverified`, so it is never queued. Owner test events are built by the host and
  stay available.
- The host catalog lists a gateway endpoint as a GitHub connection only when it uses the GitHub
  signature scheme. Every endpoint is still offered as an email relay.
- Red first: both new tests in `goat2-host-scheduler/src/app_event_tests.rs` failed on
  c9698440d7 (unsigned delivery recorded as Started, token-only and Standard endpoints listed as
  GitHub) and pass after the change.
- Fresh: `cargo test -p goat2-host-ports -p goat2-host-scheduler` (exit 0), clippy with
  `-D warnings` on both crates, `cargo fmt --check`, `check-layers --manifests` (74 crates,
  0 violations), `pnpm check:ratchets` (exit 0), `git diff --check`.

### C-gate round 7 follow-up: GitHub endpoint registration

Astra 6.3 round 7 found that admin registration (POST /api/gateway/webhooks) always built a
Standard endpoint, so after the catalog change no production endpoint could feed a GitHub routine.

- Registration accepts an optional "scheme": "github". The endpoint then takes the gateway's
  GitHub signature header, prefix and encoding and keeps the caller's id, hold flag and limits.
  Omitting the field keeps the Standard endpoint. The helper lives in goat2-host-gateway
  (webhooks/registration.rs) so goat2-host-core grows by 6 lines.
- Red first: a_github_endpoint_registered_over_http_runs_a_github_routine_from_a_signed_delivery
  got HTTP 400 for the registration without the change. With it, the endpoint is listed as a GitHub
  connection, a bad signature gets 401, and a signed delivery is admitted and runs once.
- The test event assertion now checks that the test event adds a third attempt.
- Fresh: cargo test for goat2-host-ports, goat2-host-scheduler, goat2-host-core and
  goat2-host-gateway (exit 0), clippy -D warnings on the four crates, cargo fmt --check,
  check-layers (0 violations), pnpm check:ratchets (exit 0, host-core 91,471 / 91,495).
- Open (P2 from the review): batches queued before an endpoint changes carry no copy of their
  delivery proof for recovery. Admission already checked the proof, so this is not an unsigned
  admission path.

## Open Gaps

1. Mobile shows no app event routines (lane directive kept `apps/mobile` out).
2. No live sidecar or connector event source exists on the host; those providers are
   contract-, admission- and UI-ready but have nothing to listen to.
3. Email and GitHub instant connections need an admin gateway endpoint; there is no UI to
   create one yet.
4. Stage 2: polled GitHub (every 5 minutes) for repositories without a webhook. It needs forge
   cursor paging past three pages (pull requests come newest first) so ties and bursts are never
   skipped, durable per-routine activation seeds, and per-repository credential health.
5. The Telegram retry path is exercised at the channel level; a host-level fault injection
   test of a retryable SQLite error is not present.
6. Fix forward (P2 from the C-gate): Slack reactions inside a DM report `isDirectMessage` false in
   the event payload.
7. Fix forward (P2 from the C-gate): add prompt-only and schedule-only update tests for the team
   routine app event refusal (create is covered).
