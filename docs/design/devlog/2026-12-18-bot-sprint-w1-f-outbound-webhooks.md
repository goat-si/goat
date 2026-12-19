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
   | Event bus / config | `outbound_webhooks/slot.rs` (the per-host `OutboundWebhooks`: production start, publish-path, routine and board feeds, shutdown) and `outbound_webhooks/http.rs` (routes) in goat2-host-gateway; `crates/goat2-host-ports/src/board/outbound_alerts.rs` (board effect listener); in host-core the slot is a field of `McpState` next to the board runtime (`core/host_mcp.rs`, with `Host::outbound_webhooks` and `Host::start_outbound_webhooks`) plus one line each in `core/host_publish.rs` and `core/host_lifecycle.rs`; `runner/dispatch.rs` in the scheduler; 2 lines in `crates/goat2-host/src/server.rs` | Publish-path tap, board effect listener, scheduler hook, start at host start, authenticated routes |
   | Tests | `outbound_webhooks/tests.rs`, `store_tests.rs`, `net_guard.rs` tests, `outbound_webhooks/http_tests.rs`, `crates/goat2-host-core/src/core/outbound_webhooks_tests.rs`, `crates/goat2-host-scheduler/src/outbound_webhook_tests.rs` | Unit and end-to-end against a loopback receiver |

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
    is unchanged; `crates/goat2-host-gateway/src/lib.rs` gets one line.
12. **Delegation.** The SSRF guard was written by a Grok 4.7 subagent and the SQLite store by a Kimi
    3.1 subagent against fixed signatures; both were reviewed and re-tested in the full crate run.
13. Host start fails if the delivery log cannot be opened, the same as the inbound gateway store.
14. **Worker lifecycle** (C-gate round 1, P1). The dispatcher owns two tasks: one persists
    published events as they arrive (so persistence and fan-out never wait behind network
    attempts), one attempts due deliveries. `Host::shutdown` calls
    `OutboundWebhooks::shutdown` after engines and merges stopped: the bus turns publishers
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

17. **Ratchets** (PR #6369 verifier, 2026-12-18). The first layout put the host glue and routes in
    host-core (`host-core-src-lines` +290, one new `Inner` field) and 6 lines in `server.rs`.
    The routes, production start and every feed moved into goat2-host-gateway, the board listener
    into goat2-host-ports, and the slot into the existing `McpState`. Measured with the ratchet
    script's own functions (`measurePartHotW4`, `measureHostFacadeLines`): host-core 91 481 /
    91 495, `Inner` fields 50 / 50, goat2-host 14 336 / 14 339. Both GET routes are classified
    `Wire::NoStore` in `crates/goat2-host-ws/tests/route_wire_classification.rs` and every API
    response carries `Cache-Control: no-store`.

18. **General thread events and `safe_generic`** (owner and GOAT2GOAT requirement for PR #6369,
    2026-12-18). New kinds `thread.completed` / `thread.failed` (a run finished with that
    outcome), `thread.needs_input` (any opened request except a usage limit) and `pr.updated` (a
    host-relayed System input whose `client_request_id` starts with `pr-watch:` and that has no
    author, sender, creation source or kind, so an agent or a person cannot spoof one; data:
    thread, input id, phase `progress` / `terminal`). They come from the same live log batches
    as the run events, so no host-core or goat2-host line changed. Every kind is OFF unless an
    enabled subscription lists it: the bus keeps a per-kind mask and refuses other kinds at
    publish, before anything is persisted or queued (events of a batch are still built while any
    subscription is enabled; the mask is zeroed once shutdown starts, which also closes the
    round-2 P2). A subscription may ask for `payload: "safe_generic"`: its deliveries carry an
    allow-list of ids, kinds and states (`GENERIC_KEYS` in `outbound_webhooks/thread_events.rs`)
    and no titles, summaries, reasons, PR watch text, board text or routine names. The mode lives
    in `outbound_webhook_payload_modes`, written in the same SQLite transaction as the
    subscription row (v3 review P1: a disabled row committed before its mode could, after a crash
    and a later re-enable, have read as full), never changed afterwards and cascade-deleted with
    it. A missing mode reads as `safe_generic` and an unreadable one fails the fan-out, so
    missing or corrupt data never widens a payload. Envelopes now name their payload (`"payload": "full"` or
    `"safe_generic"`). Red -> green: the new tests first ran against stubs (no thread events,
    generic body equal to the full body) and failed on behaviour (3 failures), then passed.


## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/bot-sprint-w1-f-outbound-webhooks` | W1-F | B-07 outbound webhooks | code `75a4d79f6` on `8c390143a`; tip in the PR (2026-12-18) |

## Verification Proofs

All on code head `75a4d79f6` (base `origin/goat2` `8c390143a`), Linux x86_64 lane VM, 2026-12-18:

- `CARGO_INCREMENTAL=0 cargo test -p goat2-host-gateway -p goat2-host-core -p goat2-host-scheduler --no-fail-fast`
  -> goat2-host-gateway 111 passed, 0 failed; goat2-host-core 653 passed, 0 failed, 1 ignored
  (pre-existing); goat2-host-scheduler 68 passed, 0 failed.
- `CARGO_INCREMENTAL=0 cargo test -p goat2-host --no-fail-fast` (with `LIBRARY_PATH` pointing at a
  scratch `libstdc++.so` link: this VM has the runtime library only, so linking failed without it)
  -> 1953 passed, 13 failed, 12 ignored across 167 test binaries. The 13 failures are environmental:
  - 12 in `part2_mcp_events_policy_sandbox`, `project_script_sandbox`, `sandbox_launch`: the
    VM's `PATH` holds a world-writable directory, which the sandbox refuses
    (`ExecHijackBlocked`), and h28 needs `goat2-sandbox-exec` built first. After
    `cargo build -p goat2-sandbox --bin goat2-sandbox-exec`, the three test binaries run with
    `PATH=/usr/bin:/bin` -> 4 + 5 + 6 passed, 0 failed.
  - 1 in `service_cli` (`service_install_is_enabled_without_opt_in`): no systemd user manager on
    the VM. NOT RUN in a working environment.
- `cargo clippy -p goat2-host-gateway -p goat2-host-core -p goat2-host-scheduler -p goat2-host --all-targets -- -D warnings` -> clean.
- `cargo fmt -p goat2-host-gateway -p goat2-host-core -p goat2-host-scheduler -p goat2-host -- --check` -> clean.
- `python3 scripts/check-layers.py --manifests` -> ok, 0 layer violations.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings; `git diff --check origin/goat2...HEAD` -> clean.
- Timing proof (AGENTS.md fake-child rule; these tests use a worker task and bounded polls): the
  outbound tests of all three crates run 50 times each from their built binaries with
  `RUST_TEST_THREADS=4` while a `goat2-host` build loaded the CPU -> 0 failures (load 6.1 on 4 cores).
- C-gate: Codex `gpt-6.3-astra`, reasoning high, service tier default. Round 1 on `889081e0e`:
  BLOCK, 2 P1 (disabled subscriptions still sent; worker outlived host shutdown), fixed in
  `75a4d79f6`. Round 2 on `75a4d79f6`: PASS, 0 P0/P1.
- NOT RUN: `pnpm check:ratchets` (no `node_modules` on this VM; the Rust ratchets were checked by
  hand: no new `todo!`, no new production `unwrap`/`expect`, every new file under 1000 lines);
  macOS and Windows runs; GOAT 1 comparison.


### v2 on `ba775f0c3` (after the PR #6369 verifier's ratchet and wire findings; `origin/goat2` `95d701015` merged once)

- `cargo test -p goat2-host-gateway -p goat2-host-ports -p goat2-host-core -p goat2-host-scheduler --no-fail-fast`
  -> gateway 113 passed; host-ports 393 + 1 passed; host-core 652 passed, 1 ignored; scheduler 71
  passed; 0 failed.
- `cargo test -p goat2-host-ws --no-fail-fast` -> `route_wire_classification` 4/4 and the other test
  binaries passed; the library had 1 failure under build load
  (`ws::tests::a_reopened_finished_thread_replays_its_latest_turns`: its 2 s frame read timed out).
  That test passes 5/5 alone, and the whole library binary then passed twice (527 passed, 1 ignored)
  at load 3.5 on 4 cores.
- `cargo test -p goat2-host --no-fail-fast` -> 1947 passed, 19 failed, 12 ignored. 14 failures are
  this VM's sandbox and systemd cases recorded above (plus
  `workflow_run_mcp_tool_enforces_workspace_sha256_and_sandbox`, the same `PATH` refusal); with
  `PATH=/usr/bin:/bin` the three sandbox binaries pass 4 + 5 + 6. Five `fork_command` worktree tests
  timed out waiting for a fork's first run while another lane built on the VM; `fork_command` alone
  then passed 45/45. `service_cli` still needs a systemd user manager: NOT RUN in a working
  environment.
- `cargo clippy -p goat2-host-gateway -p goat2-host-ports -p goat2-host-core -p goat2-host-scheduler -p goat2-host-ws -p goat2-host --all-targets -- -D warnings` -> clean.
- `cargo fmt ... -- --check`, `check-discipline` (0 findings), `git diff --check`, `check-layers` -> clean.
- Ratchets (the script's measurement functions): host-core-src-lines 91 481 / 91 495,
  host-core-inner-fields 50 / 50, goat2-host-src-lines 14 336 / 14 339.
- Timing: the outbound tests of gateway, host-core and scheduler, 50 runs each at load 5.6 -> 0 failures.


### v3 on `6814b8a6c` (general thread events and `safe_generic`; fast-forward over `54b7fa222`)

- Red -> green: the feature tests first ran against stubs (no thread events; generic body equal to
  the full body): `cargo test -p goat2-host-gateway` -> 115 passed, 3 failed on behaviour
  (`general_thread_events_come_from_live_lines`, `safe_generic_payloads_carry_ids_and_states_only`,
  `safe_generic_subscribers_receive_generic_metadata_only`). With the implementation -> all passed.
- `cargo clippy -p goat2-host-gateway -p goat2-host-ports -p goat2-host-core -p goat2-host-scheduler -p goat2-host-ws -p goat2-host --all-targets -- -D warnings` -> clean.
- `cargo test -p goat2-host-gateway -p goat2-host-ports -p goat2-host-core -p goat2-host-scheduler --no-fail-fast`
  -> gateway 122 passed; host-ports 393 + 1; host-core 652 passed, 1 ignored; scheduler 71; 0 failed.
- `cargo test -p goat2-host-ws --test route_wire_classification` -> 4 passed.
- `cargo test -p goat2-host --no-fail-fast` -> 1953 passed, 13 failed, 12 ignored: the same 13
  environmental failures as above (12 sandbox tests pass 4 + 5 + 6 with `goat2-sandbox-exec` built
  and `PATH=/usr/bin:/bin`; 1 `service_cli` test needs a systemd user manager).
- Ratchets: host-core-src-lines 91 481 / 91 495, host-core-inner-fields 50 / 50, goat2-host-src-lines
  14 336 / 14 339 (unchanged from v2: no production line changed in host-core or goat2-host; only
  `crates/goat2-host-core/src/core/outbound_webhooks_tests.rs`).
- `cargo fmt --check`, `check-discipline` (0 findings), `git diff --check`, `check-layers` -> clean;
  no new production `unwrap` / `expect`.
- Timing: outbound tests of gateway, host-core and scheduler, 50 runs each at load 7.4 -> 0 failures.
- C-gate (Astra 6.3, high, default tier) on `54b7fa222..`: round 1 BLOCK, 1 P1 (payload mode not
  committed with its subscription), fixed in `6814b8a6c` with the P2/P3 items; round 2 PASS
  (0 P0/P1), follow-ups in Open Gaps item 6.

## Open Gaps

1. No UI for subscriptions yet (`apps/web` was out of scope for this lane); the HTTP API is the
   surface. Next step: a Settings page that calls these routes.
2. Private or LAN targets (home automation) cannot be allowed in production. Next step, if wanted:
   an explicit per-subscription opt-in reviewed as its own security change.
3. SQLite calls run on the async worker (as in the inbound gateway store). Volumes are small; move
   to `spawn_blocking` if the log grows hot.
4. No manual redelivery or test-ping route yet.
5. Review round 2 follow-ups (P2/P3, fix forward): the ingest task closes the bus and then
   `try_recv`s, which can miss a sender holding a permit (use `recv` until `None`); the shutdown
   drain is synchronous and can use up its budget before the rest of host cleanup (bound it);
   a subscription change that lands after shutdown can turn the bus active again (check the stop
   flag in `refresh_active`); `server.rs` starts the worker before later fallible start steps;
   `unreachable_target_is_a_retryable_value_free_error` binds and drops a port (small reuse race).
6. v3 review round 2 follow-ups (fix forward): a subscription created by a pre-v3 build has no
   mode row and now reads as `safe_generic`, but retries it queued before v3 keep their full
   bodies until they finish (only databases from unreleased builds; backfill pre-v3 rows as
   `full` or re-project their queued bodies); `enqueue_event_bodies` takes two byte slices of the
   same type (wrap them in a typed pair).
