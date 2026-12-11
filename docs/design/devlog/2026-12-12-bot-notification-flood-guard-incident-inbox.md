# Bot notification flood guard and incident inbox

## Goal

Coalesce bursts per source without silently losing their count, and show incidents separately in the Inbox.

## Baseline & Audit Evidence

Observed at `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`:

- `crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_actions.rs:48` appends bot `user.send` messages directly to the thread log. They do not pass through the work ledger outbox.
- `crates/goat2-host-ports/src/bot/watchdog.rs:293` queues watchdog notices in the work ledger; `crates/goat2-host-bot/src/bot/watchdog.rs:625` delivers and retries them.
- `crates/goat2-host-core/src/bot/decisions.rs:183` projects open requests; `crates/goat2-host-core/src/bot/decisions.rs:584` reads only cards requiring attention. The Inbox feed is a list of decisions (`crates/goat2-host-ports/src/core/inbox_feed.rs:12`), not a notification feed.
- `apps/web/src/inbox/feed.ts:52` filters for open decision items, so an incident requires an explicit projection and delivery path.

## Decisions

An implementation must cover the actual notification ingress and publish incidents to the Inbox without changing the meaning of bot conversation messages or losing retried notices. No implementation decision has been made yet.

## Active Branches/SHAs

| Branch | Scope | Baseline |
| --- | --- | --- |
| `goat2_pr080-bot-flood-guard-incident-inbox` | Flood guard and incident inbox | `907259c81ed82b48ed37a3d7e320ff3aecd95ab2` |

## Verification Proofs

`scripts/disk-preflight.sh`: passed, 256 GB free.

NOT RUN: RED regression, slice gate, formatting, clippy, typecheck, ratchets, i18n, discipline check, screenshots. No behavior has been implemented.

## Open Gaps

Trace and design a common ingress for bot notifications, including retries and restart recovery; define incident publication and older-client behavior; write and run deterministic failing tests before implementation. Implement the host and UI, then run the requested gates and capture both themes.

## Status: Deferred (coordinator decision, 2026-12-12)

Removed from the Wave 5 gap batch before any implementation. It will be scheduled as a dedicated wire-contract (C4)
slice. Options weighed in this wave:

- Guard the bot send path, add an incident item to the Inbox list contract, then the web bucket (recommended for
  the dedicated slice; touches files outside this batch's set).
- Web-only grouping of bursts of existing Inbox items from one source (does not stop a flood at its source).

Open design questions for that slice: where the guard sits so that bot conversation messages keep their meaning and
retried watchdog notices are never lost; how an incident persists and resets; and how older clients that only know
decision items read the Inbox.

NOT RUN: any implementation, tests, slice gate, screenshots (no code in this wave).
