# Public webhook ingress, Stage 2 (#6402)

Stage 1 built the relay edge, the registration table and the journaled Auto-Hub transfer, but nothing carried a
delivery from the relay to a Hub: the relay served no webhook listener and the transfer's relay adapter always answered
`relay_unavailable`. Stage 2 adds that transport, an owner setting for the public address, and declared URL secrets.

## Goal

- Archetype: satisfy a fixed specification. Trigger: the Stage 2 brief for #6402.
- Outcome: a sender's `POST /v1/hooks/{token}` on a relay's own webhook listener is answered `200` only after the
  registered Hub committed it to `gateway.sqlite`.
- Not in scope: the Go relay and Go daemon (`pen/`), merging, custom-domain verification.
- Stop: every row of "Acceptance" is proven or listed on a `NOT RUN:` line. Class C4 (public ingress, secrets, wire).
- Escalate: a change that needs more lines in `goat2-host-core/src` or `goat2-host/src`, or a new dependency.

## Baseline and audit evidence

Baseline `4875288b9f` (`origin/goat2`, 2026-12-22). Read in source:

- The host drives a separate Pen daemon over its control socket. Go is the default daemon and Rust is opt-in
  (`crates/goat2-mesh/src/pen/impl_select.rs`), so live delivery needs the Rust daemon and a Rust relay.
- A relay drops an uplink that sends an unknown frame type (`room/forward.rs`, `on_uplink_frame`), and a node refuses
  one too (`MuxFrame::decode`). A Rust node ignores unknown text lines (`uplink/mux.rs`, `read_loop`).
- One relay message is at most 1 MiB (`wire::MAX_RELAY_MESSAGE`); a registration may name a 10 MiB body.
- `recover_at_boot` runs once, so a deferred journal waits for the next restart.

## Decisions

| Id | Decision | Reason |
|---|---|---|
| S1 | A relay with a webhook listener sends the text line `cap:1:webhook-ingress` after an uplink authenticates | Same pattern as `cap:1:auth-refresh`; a relay without the listener sends nothing new |
| S2 | Mux frame type 4 carries webhook control messages; `sid` is the correlation id; a node sends one only after S1, and a relay only after S3 | Neither an older relay nor an older node ever receives the type |
| S3 | A Hub is online only while its current uplink said `ready`, which the daemon sends while a host is attached | A running daemon with no host must answer `503 hub_offline` |
| S4 | One delivery is one frame. A registration over 640 KiB of body is refused on this transport, and a framed delivery over the message limit is a `413` | Stays inside one relay message; S12 keeps it out of the clients' share |
| S5 | A registration needs a live, unrevoked entitlement on the uplink, for the same account and node; without entitlement keys every registration is refused | An open relay must not become public ingress for any node |
| S6 | Node Ed25519 keys come from the authenticated uplink answer, checked against the node id | The id is derived from the key |
| S7 | The daemon passes frames between uplinks and one attached host connection (op `webhook.attach`) and stores nothing | The Hub stays the authority for secrets and commits |
| S8 | Registering the same record at the same epoch again succeeds. A Hub never registers a webhook that has a transfer fence, tombstone or open journal | The relay's table is in memory, so Hubs register again after a reconnect; an old Hub must not recreate its old binding (audit 3) |
| S9 | Recovery runs again when the relay becomes reachable. A binding the relay does not know is `relay_unavailable`, never proof of an abort | Otherwise a deferred journal waits for a restart, or a relay restart releases an export fence (audit 3) |
| S10 | An authenticated `POST /api/gateway/webhooks` may ask for a public relay route and a URL secret | Gives the registration RPCs a real caller |
| S11 | URL secrets and `whpub_` tokens live in `FileSecretStore` and are registered for redaction | Never plaintext in SQLite or logs |
| S12 | At most one webhook frame per uplink is unacknowledged. Its bytes are tracked apart from the clients' window and queue share; later deliveries wait inside the store deadline | Webhook traffic must not end client sessions with 4408 (audit 1) |
| S13 | Every RPC acts as the uplink's authenticated node and entitled account. `register`, `hold`, `release` and `revoke` come only from the bound Hub; `publish_bind_update` only from the node it names, in the same account; `binding` only within the account, and anything else reads as unknown | The table did not check the account of a new node, and a lease proof does not name its webhook, so another caller could replay it (audit 2) |
| S14 | `release` returns a held binding to active at the same epoch, in one step under the table lock. A later bind update for that move is then refused | An aborted transfer had no way to lift the hold (audit 4) |
| S15 | Routes and URL secret declarations have their own gateway table, which routine saves do not write. A transfer carries the token and URL secret sealed, each with its own associated data | A routine save rebuilds its endpoint, and the bundle carried neither (audit 5) |
| S16 | A webhook with a relay route reports its full token address as the endpoint URL, which the client already prefers over base + id. `publicWebhookBaseUrl` is for an owner's own proxy to the isolated host listener, and the Settings text says so | The relay only accepts tokens, so base + id would answer `404` there (audit 6) |
| S17 | The relay listener has its own connection caps (total and per source), a cap on requests in flight and a cap on buffered body bytes; past them it answers `503` with `Retry-After` | It faces the internet and must not use up the relay's sockets or memory (audit 7) |

Changes after audit round 2 (they replace the parts of S8, S9, S12, S14 and S15 they contradict):

| Id | Decision | Reason |
|---|---|---|
| S18 | A node sends its cumulative ACK right after each type 4 frame | It otherwise acknowledges only after 64 KiB of new data, so one small webhook would block the next until its deadline |
| S19 | The relay counts webhook bytes in the uplink's sent total, queues them under sid 0 and raises the queue's hard cap by one frame | Past that cap the queue aborts the whole uplink |
| S20 | The relay keeps its bindings in a state file (`--webhook-state`, required with the listener): webhook id, account, node, epoch, state, limits and the SHA-256 of the token | After a restart a binding must not be unknown to both Hubs of a move, epochs must not go back, and a known route answers `503` instead of `404`. No token is stored |
| S21 | An aborted export stays open in its journal until the relay confirms the release, and recovery retries it. An `Exported` transfer is never released automatically | A failed release would leave the route in `503` |
| S22 | One lock per transfer covers export, import, activation, abort and recovery. Recovery defers while the binding is `Migrating` | Recovery after a reconnect could otherwise roll back a live move |
| S23 | The web routine row shows the saved public address. A path of the form `/v1/hooks/<id>/<token>` keeps both parts | The setting had no reader, and the helper dropped the id |
| S24 | The Hub refuses a delivery for a webhook it has no route for at that epoch, and the relay checks the entitlement on every request | A stale binding or a lapsed plan must stop delivery at once |

## Work phases, in dependency order

1. Contracts and wire: `goat2-pen-proto` control frames; `HostSettings.publicWebhookBaseUrl`, validation, bindings.
2. Gateway: URL secret declaration and check, `+json` media types, public route records; `gateway/mod.rs` at <= 0 lines.
3. Relay: flags, isolated listener, `PenHubUplink`, entitlement and key checks, registration RPCs.
4. Node: uplink frame passing in `goat2-pen-net`, the `webhook.attach` op in `goat2-pen-node`.
5. Host: attach client, delivery handler, `LivePenWebhookRelayControl`; `Stage2RelayUnavailable` removed; key zeroizing.
6. Settings UI: the owner row, nine locales, browser tests, light and dark captures.
7. Independent review of the diff, fixes for P0/P1, delivery.

## Acceptance

| Behaviour | How it is triggered | Observable proof |
|---|---|---|
| No listener without the flag | serve with default options | no extra bind; no capability line on the uplink |
| Only two routes on the listener | request node, client, tunnel, push and admin paths | `404` for each |
| Commit before `200` | live relay, daemon and gateway in one test | the outbox row exists when `200` arrives |
| Hub offline | drop the uplink; detach the host | `503 hub_offline`, `Retry-After: 5` |
| Store deadline | a Hub that never answers | `504 hub_store_timeout` |
| Unentitled, expired, revoked or wrong account | register with each | refused; an existing route stops answering |
| URL secret | missing, wrong, undeclared, right | `404`, `404`, `404`, `200`; no secret in SQLite or logs |
| Relay unreachable at boot | start with a quarantined journal | journal deferred, then recovered after attach |
| Webhook burst beside a busy client | deliveries of the largest size while a client session streams | the client session stays open; no 4408 |
| Foreign caller | another account, and another node of the same account, calls each RPC | refused, and `binding` reads as unknown |
| Relay restart during a transfer | restart after the target activated; the old Hub reconnects | the old Hub does not register; its fence stays; one delivery only |
| Aborted transfer | hold, then abort | binding active at the old epoch; the late bind update is refused |
| Routine save and transfer keep the route | save the routine; move the webhook | same address and URL secret work after both |
| Listener limits | connections, requests and bytes past each cap | refused; the relay's other listener still answers |
| Setting is person-only and canonical | agent write; bad URLs | refused; error shown in the row |

## Phase A audit

Round 1 (Sonnet 5.6, high) on `d764f04521`: FAIL, no P0, seven P1. The full report could not be read from this thread
(`capability_denied`), so the lead checked each finding of its summary in source. All seven held and are answered above:

| Finding | Source | Answer |
|---|---|---|
| 1 shared uplink window | `pen-relay/src/room/forward.rs` `on_client_data` | S12 |
| 2 RPC authorization, proof replay | `webhook_ingress/registry.rs` `apply_bind_update`; `wire.rs` `LeaseRevoked::signing_bytes` | S13 |
| 3 relay restart | `webhook_transfer/recovery.rs` `recover_export` | S8, S9 |
| 4 no way out of a hold | `webhook_ingress/registry.rs` | S14 |
| 5 route and secret lost | `scheduled_tasks/gateway_sync.rs` `sync` | S15 |
| 6 address the relay refuses | `webhookAddress.ts` | S16 |
| 7 no limits on the public listener | plan S1 to S11 | S17 |

Round 2 (the last the repository allows) on the revised plan: FAIL, no P0, six P1. Findings 2, 3, 5 and 7 of round 1
were closed. The new P1s are answered by S18 and S19 (window and queue), S20 (restart deadlock), S21 (release without a
caller), S22 (unguarded recovery) and S23 (setting without a reader). No third audit was run; the diff review checks these
answers in code. Left open on purpose: mobile still shows the local address, because a change under `apps/mobile/src`
needs a simulator capture this Linux VM cannot make.

## Deviations from the plan

- `hold` names the target Hub, so only that Hub can bind next. The plan let any node of the account bind.
- A Hub registers a route on the relay whose public host the route was opened on, chosen among the connected relays.
- Peer keys come from one fresh daemon snapshot per lookup, and a signing key must derive the node id beside it.
- Three Stage 1 transfer tests changed with S21 and S22: recovery now waits while a binding is `Migrating`, and an owner's
  abort releases the relay's hold first. The fence still stays whenever the relay can not confirm that release.
- The transfer operations (export, stage, activate, abort) still have no caller outside their module and tests, as in
  Stage 1. A live host runs their recovery only, so a person can not move a webhook yet.

## Diff review

One round by the plan's reviewer (Sonnet 5.6, high) on `f88490eb91`, read only: PASS, no P0, no P1. It agreed with the
three changed tests. Fixed after it: the wire contract (`pen/protocol/CONTRACT.md`) and the test that did not reach the
4 MiB window. That test now fails without the exemption. Open, not blocking:

- P2: the relay's state file is synced but its folder is not, so a power loss could undo the last change.
- P3: queued relay answers share the delivery frames' exemption from the per-socket cap; an address shown for a routine
  never includes a separately declared URL secret; a deleted endpoint's route is revoked at the next route change or
  reconnect, and the Hub answers `404` meanwhile; a transfer request stops at the first relay that times out; no
  end-to-end test restarts the relay in the middle of a move.

## Verification proofs

On the tree merged with `goat2` (`f88490eb91` and the fixes above), `CARGO_BUILD_JOBS` at most 2, `RUST_TEST_THREADS=2`:

| Check | Result |
|---|---|
| `cargo test -p goat2-contracts` | 966 passed |
| `cargo test` of `goat2-pen-proto`, `-relay`, `-net`, `-cli` (lib and the listed integration tests) | passed, except 6 `login` tests of the CLI (below) |
| `cargo test -p goat2-pen-node --lib` | 285 passed, 1 failed (below) |
| `cargo test -p goat2-host-gateway -p goat2-secret-redaction -p goat2-mesh` | 453 passed |
| `cargo test -p goat2-host-ports -p goat2-host-ws -p goat2-host-mcp-dispatch --lib` | 1850 passed |
| `cargo test -p goat2-host-bot --lib` | 448 passed |
| `cargo test -p goat2-host-scheduler --lib gateway_routine` | 10 passed |
| `cargo check -p goat2-host --tests`, `cargo fmt --all -- --check` | exit 0 |
| `cargo clippy --all-targets -- -D warnings` on the 13 touched crates | exit 0 |
| `check-layers.py --manifests`, `pnpm check:ratchets`, `pnpm -r typecheck`, `check-web-i18n.ts` | exit 0; `host-core` 91429 of 91495, `goat2-host` 14325 of 14339 |
| `pnpm --filter @goat2/web test src/settings/`, `@goat2/client` `webhookAddress` | 1044 and 8 passed |
| Playwright `public-webhook-address`, `agent-browser-settings` | light and dark, 4 passed |

End to end, in two halves that meet at the attach messages of `goat2-pen-proto`, because no host crate may depend on
`goat2-pen-relay` (D10; `ci-select-rust-crates.test.py` enforces it, also for dev-dependencies):

- `goat2-pen-cli/tests/webhook_attach.rs` runs the served relay with real daemons and their control sockets. A sender gets
  `200` after the attached host's acknowledgement and `503` once it left, and a route moves between two daemons with signed
  proofs, after a released hold refused the late bind.
- `goat2-host-bot`'s `live_tests.rs` runs the Hub adapter and SQLite against an in-memory relay that speaks the same
  messages. A delivery is acknowledged only after the commit, shown while another connection holds SQLite's write lock, and
  a webhook moves between two Hubs with its address, after an abandoned first move.

No single test spans a sender, the real relay and SQLite.

NOT RUN: 6 `goat2-pen-cli` login tests, 1 `goat2-pen-node` account test and the Go parity suites. They build `pen/`, which
needs Go 1.26, and this machine has 1.22. None covers code changed here.
NOT RUN: `goat2-host` integration tests (type-checked only), a public listener on the internet, Windows and macOS.
NOT RUN: `scripts/disk-preflight.sh` refuses this machine because kache is not installed (239 GB free); builds ran without it.
