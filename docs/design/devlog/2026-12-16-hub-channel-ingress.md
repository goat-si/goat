# Auto Hub channel ingress

## Plan and audit

Base `de5ec10b87c`, branch `goat/8b88a186`. Source inspection shows that
`crates/goat2-host-core/src/core/host_lifecycle.rs:51-53` starts channels on each host.
`crates/goat2-host-channels/src/unified_runtime.rs:371-380` starts enabled BYOB workers.
`crates/goat2-host-bot/src/bot/auto_hub/connectors.rs:565-575` installs the connector on
each Auto host. Only reply draining requires ownership. The original connector retains
its platform credentials and the archive records a route to an existing conversation.

- Telegram. The attachment guard at `connectors.rs:472` is permanent for the same
  route and input. The error exits `telegram/bot_api.rs:554-569` before offset commit.
  Keep the original caption and a stable omission notice on the text-only Hub route.
  Preserve local attachment handling and retry every failed admission. Test a poll batch
  across local delivery, migration, transient refusal and subsequent text.
- Discord. Check ordinary gateway delivery against interaction failure handling. Exercise
  the gateway and a failing connector with a recording API.
- No wire schema, permission, default or UI changes. Run the changed crate suite,
  strict all-target Clippy, formatting and whitespace checks.

## Telegram verification

The fixture in `crates/goat2-host-channels/src/hub_ingress_tests.rs` uses the real
poller, local database and a loopback Bot API. Its connector models the attachment
guard and a transient refusal. The Hub receives the caption with a static notice even
if file resolution changes between attempts. Local delivery still uses the original
resolution result. A missing route or an offline Hub still returns an error.

- RED on the base with the regression added. `cargo test -q -p goat2-host-channels telegram_hub_photo_retries_transient_failure_then_advances_to_text`
  failed with `Hub cannot admit a Telegram download URL` (0 passed, 1 failed).
- The focused poller test and existing attachment coverage passed together (2 passed,
  0 failed). The test checks the unchanged retry key and body, a photo without a caption,
  the next text and durable offset 505.
- NOT RUN: live Telegram, Discord or multi-machine Hub traffic.

## Discord verification

Telegram commit `aae26a126fc`. At base `de5ec10b87c`,
`crates/goat2-host-channels/src/discord/gateway.rs:593-603,674-701` resumes from
the last dispatch regardless of admission. In the same crate,
`src/unified_runtime.rs:863-866,1141-1168` ignored ordinary delivery failures and
only notified interactions. A missing leader or quorum at
`crates/goat2-host-bot/src/bot/auto_hub/connectors.rs:46-58` can trigger this.
A search of GOAT 1 `apps/server/src/channels` at `bd37d35b333` found no Telegram
or Discord implementation to compare.

For accepted ordinary BYOB gateway messages, enqueue a generic reply to the
original message using its ID in the outbox key. A lost acknowledgment can
follow successful admission, so the notice describes uncertainty. The gateway
does not replay inputs. Delivery of the notice depends on the lease, outbox and
Discord API. Interaction and managed paths are unchanged.

- RED with the new gateway test against `aae26a126fc`. The connector observed the
  expected input, then the recording API timed out with
  `missing Discord failure notice after Hub refusal` (3 passed, 1 failed).
- GREEN with `cargo test -q -p goat2-host-channels --lib hub_ingress -- --show-output`.
  Both regressions passed (2 passed, 0 failed). The Discord test checks the reply
  channel, original message reference, fixed text, absent admission receipt and
  absence of local fallback.

## Combined local checks

- `scripts/disk-preflight.sh` passed before Cargo.
- `cargo test -q -p goat2-host-channels` passed 329 unit and 4 integration
  tests, 0 failed and 0 ignored.
- `cargo clippy -p goat2-host-channels --all-targets -- -D warnings` exited 0.
- `cargo fmt --check` and `git diff --check de5ec10b87c` exited 0.
- NOT RUN: workspace-wide tests, remote CI or release checks. Local commits only.
