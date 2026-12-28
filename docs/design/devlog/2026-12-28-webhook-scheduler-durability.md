# Webhook scheduler durability

## Goal

A webhook routine runs its deliveries promptly and in order, a slow routine never delays another one,
stale or repeated events do not run, a burst runs once, and the delivery log says what happened and why.

## Baseline & Audit Evidence

Baseline `b3041628a45bc80dc4fe6f08de2b8e9972c70401` (2026-12-28). Observed by reading code and by tests that fail on it:

- `crates/goat2-host-scheduler/src/runner/webhook.rs:27-62`: one sequential loop with a 1 s sleep. A semantic filter call
  held up every other task, and an error was retried every second without end.
- `maxDeliveryAgeMinutes`, `dedupe.replayKey`, `dedupe.coalesceKey` and `dedupe.coalesceWindowSeconds` were stored and shown, and no
  code read them.
- `runner/webhook.rs:116`: `signature_verified` was true for every delivery an owner had not made, URL-token ones included.
- `runner/webhook.rs:265-282`: a delivery held back by a JSON-path filter had no reason.

## Decisions

- **The gateway outbox stays the only record of work to do.** Request bodies are not copied. A held burst keeps
  two outbox rows, the first event (whose id the run gets) and the newest one (whose request it uses).
- **One worker per task, eight in all.** A failing delivery blocks its own task until it is given up, so order holds.
- **Windows go by arrival time**, fixed from the first event as in GOAT 1, default 120 s. After an outage the same
  events fall into the same windows.
- **State file per task** under `<dataDir>/webhook-intake` (owner-only): open windows, retry counts, replay keys as
  hashes in an append-only journal. The schedule database would be the natural place, but its schema is in
  `goat2-host-ports`, outside this lane. The gateway's replay nonces are not reused: they are capped at 8192 for
  all endpoints and guard signatures.
- **Give-up limit**: 5 failed attempts (after 1, 5, 25 and 60 s) or the delivery's maximum age, 15 minutes without one.
  Waiting for another run of the same task uses up time and is not a failed attempt.
- **A key without a usable value is no key.** A missing or empty field, or a value the redaction replaced, would make
  different events look the same.
- **A failed start gives its replay keys back**, as in GOAT 1, so the sender can deliver again.
- **The semantic filter runs once per burst**, on the newest event, when the window closes.
- **The maximum age counts from the close of a window** for a burst. The setting is about requests held while the
  host was away; the configured wait is not that, and counting it would drop every burst whose window is longer.
- **Each log row keeps its own delivery's signature flag.** A burst is one run per key whatever its events' signatures;
  if a signed delivery ran with the unsigned request of a later one, its row says so.
- **Limits per task**: 256 open windows (an event past that runs alone) and 604,800 replay keys, which is seven days at the
  limit of 60 requests a minute that every routine's endpoint is registered with. An endpoint registered by hand under a
  routine's id with a higher limit could pass it; the oldest keys then go early, with a warning in the log.
- **The burst log is capped** at 20 rows per window, because the delivery log keeps 50 rows per task. The run's text
  carries the full count, the times and the newest 20 payload summaries, redacted and framed as untrusted.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `feat/webhook-scheduler-concurrency-dedupe-coalesce-and-ttl` | WEBHOOK-W2 | `goat2-host-scheduler`, delivery status in the web routine settings | see the PR |

## Verification Proofs

Listed with commands and results in the PR body, on its final head.

## Open Gaps

- The gateway sends no signal when it queues a delivery, so the first delivery after a quiet spell waits for the 1 s
  tick. `Runner::consume_webhooks` takes the signal; the gateway lane adds it.
- `contains`, `notContains`, `containsIgnoreCase` and `regex` are evaluated by name, and no routine can store them until
  `StoredWebhookFilterOp` in `goat2-host-ports` has them. `schedule.test_filter` and app event filters use the evaluator there.
- `WebhookDeliveryView::for_agent` replaces every filter reason with `filtered_by_semantic_filter`, now also for JSON-path filters.
- `webhook-intake` is not in the list of known data folder names in `goat2-host-service`, so `--purge-data` refuses a custom
  data folder that has it.
- Replay keys and burst summaries stay behind when an Auto-Hub transfer moves a routine; its held events move with it.
- One outbox row with unreadable headers makes `GatewayStore::pending_webhooks` fail for every task.
