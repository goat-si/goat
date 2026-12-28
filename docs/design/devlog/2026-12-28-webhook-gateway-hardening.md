# Webhook gateway hardening: service presets, address checks, secret rotation, refused requests

## Goal

An owner can point Stripe, Linear, GitLab, Vercel and Slack at a webhook address and it verifies them by their own
rules. Changing a secret loses no deliveries. When a sender's deliveries do not arrive, the owner can see why.

## Baseline & Audit Evidence

Baseline `b3041628a45bc80dc4fe6f08de2b8e9972c70401` (2026-12-28). All work is in `crates/goat2-host-gateway`.

Observed there with failing tests:

- Each gateway over one store kept its own rate windows, so the isolated listener was a second budget
  (`gateway/isolated_webhook_listener.rs:142`).
- Deleting an endpoint did not notify the relay.
- Slack's `url_verification` was stored in the outbox and would have started a run.

Observed by reading: Slack, GitHub, Standard Webhooks and body HMAC already verified the received bytes. A test over HTTP
now holds that for JSON and form bodies. An accepted delivery already answered 200, the only status Linear counts as
delivered.

Sender rules: Stripe, Linear and GitLab were read in the vendors' documentation. Those of Vercel, Slack and Meta are
reported by the coordinator's research (2026-12-28).

## Decisions

- **Senders are a type of their own (`WebhookSender`), beside `WebhookAuthScheme`.** `goat2-host-bot` matches the scheme
  without a wildcard and was outside this lane; the coordinator approved it. They are stored as `standard` plus an auth
  mode, so an older build skips such an endpoint. An Auto-Hub export refuses one, because its bundle has no field for the
  sender and the target would verify by other rules.
- **Replay keys do not depend on which signature matched.** A sender that rolls its secret sends two signatures in a header
  that is not signed itself, so one can be cut out. Stripe, Linear and Vercel are keyed on the signed content. The older
  schemes keep their stored key format and record the tag under each live secret.
- **Stripe retries have a new signed time,** so the event id from the verified body is a delivery id as well, for 72 h.
- **A grace is at most 7 days.** Stripe itself keeps a rolled secret for up to 24 hours. Only one previous secret is kept.
  A save that changes the secret or the scheme ends the grace, a save that does not keeps it.
- **A replacement waits for deliveries under way** (`GatewayStore::secrets_in_use`), so nothing proven with an ended secret
  is stored after the replacement returned.
- **Refused requests: 50 per registered webhook, at most 60 writes a minute.** Header values are kept from a short list of
  names only, since a proxy may put the address with its URL token into a header of any name.
- **The listener serves one request per connection** (256 connections of at most 60 s, 32 requests at once, 20 s for a
  body). A request refused because all 32 places are taken is not recorded, or a flood would buy database work.
- **A GET check answers 404 for everything but a match,** so it does not show which webhooks exist.

## Review

Round 1 (independent, on `665d5a2db2a1`): three P1. Fixed with failing tests first: an old-secret delivery could be stored
just after an immediate rotation, and a previous secret or verify token repeated in a kept header reached the log. Not
changed: after a grace, an old delivery signed with the new secret shares no signed key with its first copy. Only the
sender can make that signature, its redeliveries carry the same delivery id, and one more key per delivery would shrink
the bounded replay cache by a third. Its P2 on a limit of 16 Stripe signatures is fixed.

Round 2 (independent, on `c1922cd35eb5`): three P1, all of one kind and fixed with a test that failed first for the
expiry and the verify token. Clearing an expired grace, deleting a webhook and changing its verify token did not wait for
requests under way. The deletion case failed as a store error instead of a late delivery, because the replay key refers to
the deleted webhook. These fixes had no further independent review.

## Verification Proofs

On `7f04fcc731b0`, the last commit that changes code:

- `cargo test --locked -p goat2-host-gateway` -> 241 passed (33 of them new)
- `cargo test --locked -p goat2-host-bot --lib webhook_transfer` -> 40 passed
- `cargo test --locked -p goat2-host-ports --lib -- webhook gateway` -> 56 passed
- `cargo test --locked -p goat2-host-scheduler --lib -- webhook gateway app_event` -> 51 passed
- `cargo clippy --locked --all-targets -p goat2-host-gateway -- -D warnings` -> clean
- `cargo fmt --all -- --check` -> clean

On an earlier head, 14 deliberate faults in the new code each made at least one test fail. Two of the 14 had to be
rewritten first (one did not compile, one also broke older code), and each of those two got a test of its own.

NOT RUN: the workspace test suite and the `goat2-host` integration tests; macOS and Windows builds; a live delivery from any
of the services; a build through kache (not installed on the lane machine).

## Open Gaps

1. The main router (`goat2-host-core`) calls `verify_delivery`, which returns a decision only. Slack's check starts no run
   there but gets no `challenge` back, and GET is not routed. It needs `receive` and `answer_get_challenge`.
2. The relay acknowledgement has no field for a body, so a check through a public relay address fails as well.
3. Nothing calls `rotate_with_grace`, `set_get_challenge_token` or `list_ingress_rejections` from a client yet. Rotate before
   the owning routine is saved with its new secret.
4. A declared URL secret (the second path segment of a signed webhook) has no grace. URL-token webhooks do.
5. An Auto-Hub move carries only the current secret: a grace ends with the move, and a verify token has to be set again.
