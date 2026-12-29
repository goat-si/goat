# One lease coordinator for Slack, Discord and Telegram

## Goal

One machine at a time drives a channel connection, and an old holder can never send again. Slack, Discord and Telegram each had a
copy of the code that enforces this. After this change there is one copy, a new channel adds only its own names and state type, and
Telegram's lease errors say "telegram" where they used to say "slack socket lease".

## Baseline & Audit Evidence

Baseline `51d05d1650` (`origin/goat2`), 2026-12-29. Read in the code, paths under `crates/goat2-host-channels/src/`:

- `slack/lease.rs`, `telegram/lease.rs` and `discord/mod.rs:163-518` sent the same control commands and handled the same responses.
- `telegram/lease.rs:8` imported Slack's error type, so all five labelled errors named Slack. A test written against the old code
  showed it.
- `slack/mod.rs:588`, `discord/manager.rs:200` and `telegram/manager.rs:171` seed the fence floor from SQLite. They are unchanged.
- No code outside the lease files builds an error variant, so a label could be added without touching callers.

## Decisions

1. **`LeaseCoordinator<P>` in `goat2-control`** (`crates/goat2-control/src/lease_client.rs`). A platform implements `LeasePlatform`: key
   prefix, error label, default TTL, state type and its mapping. Slack maps to the wire type with `acquired_at_ms`; the others have no such field.
2. **One error enum with a label.** The coordinator sets it. `Backend` has none, because backends serve every platform.
3. **Old names stay** as type aliases and re-exports, so manager, outbox and store files have no edits (scope set by the coordinator).
4. **Differences between the copies, and what holds now:**
   - A renew below the highest fence seen is refused before it reaches the control record. Slack and Telegram did this; Discord asked
     the record, which refused it too.
   - A TTL of 0 becomes 1 everywhere. Slack's explicit TTL was not raised before; no caller passes 0.
   - After a release, `state()` reports the highest fence without a holder (Slack) and `current_state()` reports nothing (Discord).
   - An unexpected control response reads "unexpected control response to LeaseAcquire: ..." for all three. This was Slack's wording.
5. **Only the newest acquire time is kept** per connection. Slack kept one for every past fence and never removed any.
6. **Removed, no callers:** `SlackLeaseCoordinator::{renew_with_ttl, default_ttl_ms}` and `InMemoryControlLeaseBackend::snapshot`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/channel-leases-coordinator-dedup` | channel lease lane | the three lease files, `goat2-control` lease client, this file | code `964749d60c`, then one test and this file (2026-12-29) |

## Verification Proofs

Observed on macOS arm64.

- Baseline `51d05d1650`: `cargo test --locked -p goat2-control -p goat2-host-channels` -> exit 0, 841 passed.
- Platform tests on the old code: Slack and Discord passed, `telegram::lease::lease_tests::errors_name_the_platform` failed. All pass after the change.
- On `964749d60c`: the same `cargo test` -> exit 0, 854 passed. `cargo clippy --locked --all-targets` for both crates with
  `-D warnings`, `cargo fmt --all -- --check`, `cargo check --locked --all-targets -p goat2-host-slack`, `pnpm check:ratchets`,
  `python3 scripts/check-layers.py --manifests` and `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings) -> exit 0. No `.dSYM`.
- Replacement check: `rg 'Command::Lease(Acquire|Renew|Release)' crates/goat2-host-channels/src` -> no match. `verify_fence` is defined once.
- Size: production lines in the touched files went from 1274 to 792 (482 fewer).
- Plan audit (Gemini 4 Hydrogen, high): 0 blockers. C4 review of `964749d60c` by the same model in a new thread: PASS, two P3. The
  missing wrong-holder test was added. A local check for fence 0 in `renew` was not: the control record refuses it, as before.
- NOT RUN: a live takeover between two machines, full workspace tests, Linux and Windows tests.

## Open Gaps

- `telegram/manager.rs`, `telegram/manager_inbound.rs` and `telegram/turn_control.rs` still import the shared types through
  `slack::lease`. Their owner can switch them to `goat2_control::lease_client`.
- The in-memory backend fences within one process. Failover between machines still needs a replicated backend and shared outbox storage.
