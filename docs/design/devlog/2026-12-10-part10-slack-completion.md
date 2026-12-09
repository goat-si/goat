# Part 10 Slack completion: audit and request-card ledger

## Goal

Close what is still missing in Slack delivery on `goat2`: outbound attachments through
`files.uploadV2`, no duplicate Slack posts across retries, reconnects and restarts (24 h dual dedup and
the outbox single-send ledger), and no posts from a stale Slack sidecar after failover or restart.
Build only the gaps an audit of current code confirms.

## Baseline & Audit Evidence

Baseline `origin/goat2` `7e9d94acbf` (audit), rebased onto `17458910c8` before the fix (no Slack files
changed between them). Inferred from reading code unless marked observed.

| Item | State | Evidence |
|---|---|---|
| 24 h dual inbound dedup | Landed, wired | `crates/goat2-host-channels/src/slack/dedup.rs:16` (24 h TTL, `event_id` + `client_msg_id` + team/channel/ts key); fence checked first and keys recorded only after the host commits the input, `slack/manager_inbound.rs:30,59`; `safety_tests.rs:194` |
| Outbox single-send ledger | Landed, wired for replies | idempotent `(connection_id, idempotency_key)` enqueue, `slack/outbox.rs:237`; one row claimed right before each send, `slack/manager_outbox.rs:94`; crashed in-flight rows become ambiguous and are never resent, `safety_tests.rs:40`; stable keys `notice:<message>` and `notify:<thread>:<seq>`, `crates/goat2-host-core/src/channels/slack_runtime/flow.rs:215,566` |
| Sidecar to host fencing | Landed | monotonic `lease_seq`, `verify_fence` before each claim and send, `slack/lease.rs:377`, `slack/manager_outbox.rs:101`; reopen seeds the fence above the outbox's, `slack/tests.rs:944`; sidecar refuses a lower `leaseSeq` (equal only to extend the TTL), checks it before every Web API call and revokes on TTL expiry, `apps/engine-helper/src/slack/socketBridge.ts:264,418,458`, `apps/engine-helper/test/slack-review-fixes.test.ts:425` |
| `files.uploadV2` | Absent, no producer | no `files.upload`, `files.getUploadURLExternal` or `files.completeUploadExternal` anywhere; only `chat.postMessage` goes out (`apps/engine-helper/src/slack/webApi.ts:396`). Nothing produces outbound bot files: `UserNotified` has no attachments (`crates/goat2-contracts/src/log.rs:1250`), every engine sets `AssistantMessage.attachments` to `None`, and GOAT 1 at `916b5ccc1b2` has no Slack upload either |

A-Gate (Codex `gpt-6.1-terra` xhigh, read-only, `7e9d94acbf`) confirmed the dedup and upload findings and
found two more duplicate paths:

1. P2, confirmed: request cards (approvals, questions) bypass the outbox and their "posted" state lived
   only in memory (`crates/goat2-host-channels/src/slack_agent/mod.rs:159`), so the restart scan posted every
   open request's card again, beside the first card whose buttons still worked
   (`crates/goat2-host-core/src/channels/slack_runtime/agent/requests.rs:70`).
2. P1 as reported: a stream whose start or append Slack received but whose answer was lost can repeat
   the unconfirmed part through the outbox. This is the tradeoff accepted when the host runtime landed
   (`d464fc75f3c`, "after a crash the outbox may repeat one chunk rather than lose data") and documented at
   `slack/conversations.rs` `SlackStreamedText`. Left as is.

## Decisions

- No `files.uploadV2` transport now: with no producer it would be built but unwired (AGENTS.md). Choosing
  which local files a bot may upload to a third-party workspace is a product and security decision for the
  owner, and the producer path runs through `goat2-host-core` (kept net-neutral for this lane).
- Request cards get a durable ledger: table `slack_cards` in the Slack `state.sqlite`
  (`SlackConversationStore`). A card is claimed before its post (as the outbox claims a row before its send).
  Posted cards keep channel, ts, text and question, so after a restart the card is taken back, never posted
  again, and settling it still clears its buttons. The record is written before the card is kept in memory.
  A post with an unknown outcome stays claimed (never reposted). A post that surely never left releases its
  claim (retried, as before); a definite refusal, or a request without a card, releases it too, so a restart
  tries again. A scan drops the records of its thread's closed requests and clears the buttons of posted
  cards this host had not claimed since it started (requests closed while it was down); records older than
  30 days go.
- Pure card logic moved from host-core into `goat2-host-channels` (`AgentState` card claims,
  `cards::card_message`, `cards::refused_scope`, `cards::card_retry_delay`): host-core is net −6 lines.
- Cross-machine failover still starts without the previous holder's card records (the store is local, like
  the outbox).
- C-Gate (Codex `gpt-6.1-terra` xhigh, `74e8ac9ea0`): APPROVE, no P0/P1. Fixed before the PR: definite
  non-delivery no longer suppressed after a restart; cards closed while the host was down settled; the
  restart test's wait made exact (record before memory). Left as known limits below.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part10_slack_card_ledger` | Part 10 Slack lane | red test, card ledger, devlog | see PR (2026-12-10) |

## Verification Proofs

- Observed: `cargo test -p goat2-host-core an_open_requests_card_is_not_posted_again_after_a_restart` on the
  red commit (no fix) failed: `left: 2, right: 1` (second card posted after the restart). With the fix: passed.
- Observed on the audit baseline: `node --test test/slack-*.test.ts` (engine-helper) 108/108;
  `cargo test -p goat2-host-channels slack` 39/39; `cargo test -p goat2-host-core slack_runtime` 38/38.
- Observed with the fix: see the PR body for the final head's results.
- NOT RUN: live Slack workspace, cross-machine lease failover, Windows and Linux runs (fast CI covers Linux),
  `pnpm -r typecheck` (no TypeScript changed).

## Open Gaps

1. Outbound files (`files.uploadV2`): needs an owner decision on the producer (which files a bot may send,
   from which roots, size and type limits) before the transport is built.
2. Card records across a cross-machine failover: needs a replicated store or reading the previous holder's.
3. P2: a request that closes between the scan that spawned its card claim and that claim (after a restart
   whose record a later scan already dropped) gets one extra card, which the existing closed-in-flight path
   settles at once. Serializing the durable claim with the scan would close it.
4. P3: the closed-card prune runs inline on the serialized scan (one local SQLite write); moving it to a
   blocking worker must keep scan order.
5. P2, accepted earlier: a stream chunk Slack received without a confirmation may repeat once (`d464fc75f3c`).

