# Bot sprint W1-F: outbound webhooks dispatcher and event bus callbacks (B-07)

## Goal

A person can register an HTTPS endpoint with the live host and receive signed JSON callbacks when a
run completes or fails, a run asks for approval, a routine fires, or a board raises an alert. Every
target and redirect is checked against SSRF, every attempt is signed with HMAC-SHA256 and a
timestamp, failed deliveries retry up to five times with exponential backoff, and every attempt is
recorded in a SQLite delivery log. Secrets never appear in responses, logs, errors or SQLite.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `441e3b2f4` (2026-12-18).
- Observed: no outbound webhook dispatcher existed. The inbound gateway
  (`crates/goat2-host-gateway/src/gateway/webhooks.rs`, `store.rs`, `outbox.rs`) only receives.
  The host's live write path is `Host::publish_inner` in
  `crates/goat2-host-core/src/core/host_publish.rs` (the phone doorbell taps it the same way).
- Observed: board posts reach host listeners through `BoardEffectHub`
  (`crates/goat2-host-ports/src/board/effects.rs`), and the board's own escalation rule is
  `BoardEventKind::Emergency | Blocked` or `urgent` (`crates/goat2-board/src/wake.rs`).
- Observed: routine firings that reach their thread return `dispatch_status: "accepted"` from
  `crates/goat2-host-scheduler/src/runner/dispatch.rs` (main path and declarative team routines).
- Observed: `goat2_host_kit::channel_ssrf::is_forbidden_ip` already covers loopback, RFC1918,
  link-local and metadata, CGNAT, multicast, reserved, ULA, IPv4-mapped/compatible IPv6 and NAT64.
- GOAT 1 comparison: NOT RUN (only the `goat2` branch was cloned on this machine). The GOAT 1
  completion webhook (`CompletionWebhookSettings` in `packages/contracts/src/settings.ts`) signs
  the body only (`x-goat-signature: sha256=<hex>`) and has no delivery log or retry schedule.

## Decisions

Lane W1-F decisions, made from the brief and the code above:

1. **Four layers.**

   | Layer | Where | What |
   |---|---|---|
   | Core | `crates/goat2-host-gateway/src/gateway/outbound_webhooks.rs`, `outbound_webhooks/dispatcher.rs`, `outbound_webhooks/net_guard.rs` | Event kinds and envelope, payload builders, bus, HMAC signing, backoff, worker, SSRF guard |
   | Store / contracts | `outbound_webhooks/store.rs` | Subscriptions, deliveries and attempts in `<data dir>/outbound_webhooks.sqlite` (gateway's hardened `0o600` opener); URL and secret in the host secret store |
   | Event bus / config | `crates/goat2-host-core/src/gateway/outbound.rs`, one line each in `core/mod.rs` (+1 doc line), `core/host_open.rs`, `core/host_publish.rs`, `gateway/mod.rs`; `runner/dispatch.rs` in the scheduler; 6 lines in `crates/goat2-host/src/server.rs` | Publish-path tap, board effect listener, scheduler hook, install at host start, authenticated routes |
   | Tests | `outbound_webhooks/tests.rs`, `store_tests.rs`, `net_guard.rs` tests, `crates/goat2-host-core/src/gateway/outbound_tests.rs`, `crates/goat2-host-scheduler/src/outbound_webhook_tests.rs` | Unit and end-to-end against a loopback receiver |

2. **Events.** `run.completed` / `run.failed` come from `run.finished` lines with that outcome
   (interrupted and unknown runs send nothing). `approval.requested` comes from `request.opened` with
   kind `approval` (other request kinds send nothing). `routine.fired` is sent when a firing reached
   its thread or ran its team routine (gate skips and failures send nothing). `board.alert` is sent
   for a new (not replayed) post that is an emergency, a blocked report or typed urgent. Only live
   batches publish (`ring == true`); replays never do. The event id is derived from the event's
   identity, so the same fact published twice fans out once per subscription.
3. **Payload text** (titles, summaries, failure reasons, board text, routine names) goes through the
   host's approval value redactor and `goat2_secret_redaction::redact_text`, then is clamped to 500
   characters.
4. **Signing.** `x-goat-signature: v1=<hex HMAC-SHA256(secret, "{x-goat-timestamp}.{body}")>` with
   `x-goat-timestamp` in Unix seconds, signed per attempt; plus `x-goat-event`, `x-goat-event-id`,
   `x-goat-delivery` (stable across retries) and `x-goat-attempt`. It reuses the inbound gateway's
   `compute_webhook_signature`, so a GOAT inbound webhook with the Standard scheme verifies it.
   Secrets are 16 to 256 bytes; without one the host generates `whsec_<base64url 32 bytes>` and
   returns it once, in the create response.
5. **Retry.** One attempt plus five retries (`MAX_ATTEMPTS = 6`). Delay before retry n is
   `30 s * 2^(n-1)` (30 s, 60 s, 120 s, 240 s, 480 s), capped at 15 min, plus 0-20 % jitter. Network
   errors, timeouts, DNS failures, 408, 425, 429 and 5xx retry; other 4xx, SSRF refusals and redirect
   problems fail at once. A `Retry-After` in seconds can lengthen the wait, at most to 1 h. The
   schedule is durable: `next_attempt_at_ms` is in SQLite and deliveries a crash left in flight
   return to pending at the next start (at-least-once).
6. **SSRF.** Production policy is `NetGuard::strict()`: https only, no credentials in the URL, no
   `localhost` / `*.localhost` / `*.local` / `*.internal`, and every resolved address must pass
   `is_forbidden_ip` plus the documentation, benchmarking and IETF ranges. DNS answers are pinned
   onto the request (`resolve_to_addrs`) so a rebinding answer cannot redirect the connection, the
   client ignores proxy environment variables, and automatic redirects are off. Only 307/308 are
   followed (at most 3 hops), each re-validated and re-resolved; an https to http redirect is refused;
   other 3xx fail as `redirect_not_followed`. `NetGuard::isolated_test_loopback()` (http plus
   127.0.0.0/8 and ::1 only) exists only under `cfg(test)` or the gateway's `test-support` feature.
   Private and LAN targets are not configurable in production in this slice.
7. **Delivery log.** One delivery per event and subscription (status, attempts, next attempt, last
   status code, last value-free error code, last latency) and one row per attempt (number, start,
   latency, status code, outcome, error code). Bounds: 64 subscriptions, 10 000 queued deliveries,
   finished deliveries kept 7 days and at most 50 000. Stored errors are codes such as `http_503`,
   `timeout`, `ssrf_blocked`; never URLs, hosts, addresses or response bodies.
8. **Secrets.** The target URL (its path or query may be a credential, e.g. chat incoming-webhook
   URLs) and the signing secret are one secret-store entry `outbound-webhook-<uuid>`; SQLite and
   every response carry only the URL's origin. `Debug` of inputs, created responses and secrets is
   redacted.
9. **Bus.** `OutboundEventBus` is a bounded (1024) non-blocking queue: the publish path never waits
   on SQLite or the network, and while no subscription is enabled publishers skip building payloads.
   A full queue drops the newest event and counts it (warning at powers of two).
10. **API** (bearer UI token, like the other gateway administration routes):
    `GET/POST /api/gateway/outbound-webhooks`, `PATCH/DELETE /api/gateway/outbound-webhooks/{id}`,
    `GET /api/gateway/outbound-webhooks/{id}/deliveries?limit=`. Errors are `{"error": <code>}`.
11. **Ownership.** No inbound ingress file was touched. The gateway store files got visibility-only
    changes (`pub(super)` to `pub(in crate::gateway)` on three SQLite helpers plus one re-export)
    so the delivery log reuses the hardened opener. `crates/goat2-host-core/src/gateway/mod.rs`
    gets exactly one line (`pub mod outbound;`); `crates/goat2-host-gateway/src/lib.rs` one line.
12. **Delegation.** The SSRF guard was written by a Grok 4.7 subagent and the SQLite store by a Kimi
    3.1 subagent against fixed signatures; both were reviewed and re-tested in the full crate run.
13. Host start fails if the delivery log cannot be opened, the same as the inbound gateway store.
14. **Worker lifecycle** (C-gate round 1, P1). The dispatcher owns two tasks: one persists
    published events as they arrive (so persistence and fan-out never wait behind network
    attempts), one attempts due deliveries. `Host::shutdown` calls
    `crate::gateway::outbound::shutdown` after engines and merges stopped: the bus turns publishers
    away, accepted events are persisted, running attempts are aborted and awaited, and both tasks are
    joined (5 s budget each, then aborted). Aborted attempts stay in flight and the next start sends
    them again (at-least-once; receivers dedupe on `x-goat-delivery`).
15. **Disable means pause** (C-gate round 1, P1). Deliveries of a disabled subscription stay queued
    and are neither claimed nor counted as due; a delivery claimed just before the disable is handed
    back without an attempt. Re-enabling wakes the worker and they go out. Deleting drops them.
16. Subscription changes are serialized with the bus's active flag they refresh; an attempt whose log
    write fails is handed back for another attempt after the base backoff instead of staying in
    flight; `routine.fired` carries `trigger` `schedule`, `manual` or `webhook`; the queue
    cap refuses an event whose whole fan-out would pass it.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-sprint-w1-f-outbound-webhooks` | W1-F | B-07 outbound webhooks | see PR (2026-12-18) |

## Verification Proofs

PROOFS_PLACEHOLDER

## Open Gaps

1. No UI for subscriptions yet (`apps/web` was out of scope for this lane); the HTTP API is the
   surface. Next step: a Settings page that calls these routes.
2. Private or LAN targets (home automation) cannot be allowed in production. Next step, if wanted:
   an explicit per-subscription opt-in reviewed as its own security change.
3. SQLite calls run on the async worker (as in the inbound gateway store). Volumes are small; move
   to `spawn_blocking` if the log grows hot.
4. No manual redelivery or test-ping route yet.
