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
