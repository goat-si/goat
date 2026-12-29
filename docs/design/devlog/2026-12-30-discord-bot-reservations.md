# Discord automation delivery reservations

Base `0d2f7f6e829d84b0f236e141d6669e0ea294b1a1` charged a bot turn before conversation lookup and delivery. In `crates/goat2-host-channels/src/discord/manager_inbound.rs` the automation conversation key now permits its suffix and the malformed link key stays immutable.

The guard in `discord/bot_mentions.rs` reserves one bot per channel. Dropping it releases the slot on lookup errors, notices, routing errors, delivery errors or cancellation. Successful delivery and dedup persistence commit the original admission time. Sequence numbers order successful human resets against bot admissions even if delivery finishes in reverse order. The synchronous ingest path follows the same commit rule.

- `cargo check -j1 -p goat2-host-channels` passed.
- `cargo test -j1 -p goat2-host-channels --lib discord -- --test-threads=1` passed 99, failed 0, ignored 0, filtered 482. The gateway test observes the failure notice before retrying the same message. The policy test races another thread against a held reservation and drops the guard before retry.
- Changed Rust files passed rustfmt and both the follow-up and branch discipline checks reported zero findings.
- NOT RUN: full workspace, live Discord service, explicit task abort during network I/O. Cancellation coverage exercises guard drop directly.
