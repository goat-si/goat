# Web inbox and desktop bot alerts on the host's inbox and attention streams

## Goal

The desktop inbox and bot alerts read the host's own streams, as Mobile's inbox does: no per-thread
`subscribe_thread` fan-out to fill the inbox, remote-machine asks listed from the host's inbox, and
bot alerts from the host's attention events without duplicates after a reconnect or a replayed
snapshot. Backlog row: `docs/backlog/P2.md`, "Web inbox bridge and bot alerts still poll local
threads".

## Baseline & Audit Evidence

Baseline `b3a2e624eeb` (goat2, 2026-12-09). Inferred from reading code at that commit:

- `apps/web/src/inbox/InboxBridge.tsx` already subscribed to `subscribe_inbox` (B-F09) but, until
  its first snapshot, watched up to 200 local and 200 remote waiting threads with
  `subscribe_thread`, and after it still watched remote waiting threads the stream did not list.
  The backlog row's "ignores remote `card.machine` cards" was out of date.
- The host's inbox stream already carries reachable peers' asks with `machine` set
  (`crates/goat2-host-ws/src/ws/feeds_inbox.rs` `remote_inbox_items_from_cards`,
  `merge_inbox_with_remote`).
- `apps/web/src/notifications/coordinator.ts` derived every bot alert from cards; no Web client
  code sent `subscribe_attention`. The host serves it from
  `crates/goat2-host-ws/src/ws/feeds_status.rs` `attention`: pages after `afterSequence`, the
  whole kept history (500 events, 7 days) without one, no frame while nothing is new,
  `not_available` on a host without the feed.
- Attention events cover only this host's bots: a bot's own thread and its direct workers
  (`crates/goat2-host-core/src/bot/alerts.rs` `bot_for`), asks on both and finished or failed
  runs of workers (`found`). A bot's own failed run makes no event.
- The shared client runtime consumes `subscribe_inbox`
  (`packages/v1/client-runtime/src/goat2/decisionMethod.ts`) but has no `subscribe_attention`
  consumer; Mobile's bot alerts follow the cursor rule in
  `apps/mobile/src/features/agent-awareness/goatBotLocalAlerts.ts`.

## Decisions

- Inbox (lane): no thread watches while the host serves the stream. Before the first snapshot,
  waiting threads are card rows (title, machine, count, Open), the same rows the fleet-scale
  overflow uses. The capped watches remain for a refused or failed stream and for demo mode, which
  has no inbox items.
- Attention cursor (lane): `HostClient.watchAttention` keeps the newest sequence in memory and
  resubscribes with `afterSequence` after a reconnect. The coordinator also drops repeated
  `eventId`s (bounded to 2048). A subscription without a cursor replays history; the coordinator
  alerts only events whose `occurredAt` is at or after its own start, matching the card rule that
  what was already there at start never alerts.
- Split of bot alerts (lane): an event-covered card change (an ask on a local bot's thread or its
  direct worker, a direct worker's finished or failed run) no longer alerts from the card while the
  host serves the feed. Relayed bots, deeper workers, a bot's own failed run and hosts without the
  feed keep the card rules. The demo host now refuses the feed so its bots keep alerting.
- Several results in one attention frame (a resumed subscription after an outage) show one summary
  banner, as the card path does after an outage.
- Review round 1 (Grok 4.7, REQUEST_CHANGES, two P1s) fixed:
  - Resend holds and usage limits stay on the card rules, because the host writes no attention event
    for them.
  - A card alert left to the feed is held per thread until its event arrives. A refusal (which can
    come after a reconnect's card snapshot) or a gap shows it from the card if the thread still
    asks. An event heard in the last minute covers the card, so it never alerts twice.
  - The replay ends at the first frame shorter than the host's page size (50), and attention
    events skip snoozed and archived threads.
- Review round 2 (Grok 4.7, REQUEST_CHANGES, one P1) fixed: after a gap, held card alerts wait
  until the catch-up burst ends (the first frame shorter than a page), because an ask whose event
  is on a later page would otherwise alert twice. Snooze now silences attention results only; a
  fresh ask on a snoozed thread still alerts, as the card gate does. The remaining round-2 P2s are
  fix-forward items under Open Gaps.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part3_web_inbox_attention_streams` | Part 3 Web/Mobile convergence | `apps/web` inbox bridge, host client attention feed, notification coordinator, docs | see the PR head (2026-12-09) |

## Verification Proofs

Recorded in the PR description with the head SHA they ran on. Red-first: the new
`apps/web/src/v1/seam/goat2/notificationsAttention.test.ts` and the changed
`apps/web/src/inbox/InboxBridge.test.tsx` tests fail on the baseline sources (6 of 10 in those two
files) and pass with the change.

## Open Gaps

1. Mobile bot alerts: the shared client runtime does not consume `subscribe_attention` yet; Mobile
   and desktop share the inbox stream but not the attention stream.
2. The dock badge still counts host cards (`apps/web/src/notifications/needsYouBadge.ts`); they
   include relayed machines, so the count already covers remote asks.
3. The replay baseline compares the host's `occurredAt` with the client's clock for the backlog
   pages only. A Web client whose clock differs from its host's may alert or skip an event at the
   edge of the coordinator's start. With no backlog at all, the first live frame is judged the same
   way, and so is the frame after a backlog page of exactly 50 events.
4. Review round 2 P2s (fix forward):
   - `heardAt` is one timestamp per thread for 60 s, so a newer lost ask on a thread heard
     recently is not held for a gap flush.
   - A `store_error` is treated like a refusal: held asks show from cards, and the next
     connection's resend of their events can alert again.
   - A finish during snooze still alerts after the snooze ends, because the attention path does
     not use `cardSnoozedForNotification`.
   - When the newest open request on a card is a resend or usage limit, an older covered ask on the
     same card frame can alert from both paths.
