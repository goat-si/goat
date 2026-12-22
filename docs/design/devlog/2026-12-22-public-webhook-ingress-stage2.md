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
| S4 | One delivery is one frame. A registration over 640 KiB of body is refused on this transport, and a framed delivery over the message limit is a `413` | Stays inside the uplink window without a second flow-control scheme |
| S5 | A registration needs a live, unrevoked entitlement on the uplink, for the same account and node; without entitlement keys every registration is refused | An open relay must not become public ingress for any node |
| S6 | Node Ed25519 keys come from the authenticated uplink answer, checked against the node id | The id is derived from the key |
| S7 | The daemon passes frames between uplinks and one attached host connection (op `webhook.attach`) and stores nothing | The Hub stays the authority for secrets and commits |
| S8 | Registering the same record at the same epoch again succeeds | The relay's table is in memory; Hubs register again after a reconnect |
| S9 | Recovery runs again when the relay becomes reachable | Otherwise a deferred journal waits for a restart |
| S10 | An authenticated `POST /api/gateway/webhooks` may ask for a public relay route and a URL secret | Gives the registration RPCs a real caller |
| S11 | URL secrets and `whpub_` tokens live in `FileSecretStore` and are registered for redaction | Never plaintext in SQLite or logs |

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
| Setting is person-only and canonical | agent write; bad URLs | refused; error shown in the row |

## Verification proofs

NOT RUN: everything (plan stage). `scripts/disk-preflight.sh` reports 239 GB free and refuses this VM because kache is
not installed; lanes do not install shared tools, so builds here run without kache.
