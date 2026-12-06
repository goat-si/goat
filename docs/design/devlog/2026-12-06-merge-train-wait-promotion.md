# Wait and promotion merge train

## Goal and baseline

Reconcile the memory grounding, wait-until and in-flight promotion lanes with `goat2` for the batch train. The observed integration baseline is `e22604bc5b88235029eeda063dccb87a9942b4c6`.

## Decisions and evidence

At `3dfef60e73f15b5c4c0a2112027cffe9124372bc`, preserve the appended wait-until and SSE/session-limit tests in `crates/goat2-host-mcp/src/mcp/tests.rs`. At `d37d6a9a73af0f1d187d1b537b5337aa8a6be6d2`, preserve both independent tests in `crates/goat2-host-core/src/bot/pool_brain_tests.rs`.

Observed: a detached checkout of the baseline accepted squash merges of B3 `c08b5638a901628cf2b9febc71eb66695eb4590d`, B4 `3dfef60e73f15b5c4c0a2112027cffe9124372bc`, and B5 `d37d6a9a73af0f1d187d1b537b5337aa8a6be6d2` in order; the resulting tree matched B5.

## Verification and remaining work

Observed on `f69cc39664`: `cargo fmt --all --check`, `cargo check --workspace --all-targets --locked`, `cargo clippy -p goat2-host-core -p goat2-host-mcp --all-targets -- -D warnings`, and `pnpm check:ratchets` passed. `RUST_TEST_THREADS=4 cargo test -p goat2-host-mcp -p goat2-host-core` passed: host-core 1,176 passed, zero failed, two ignored; host-mcp 174 passed, zero failed, zero ignored.

NOT RUN: branch pushes at the time of this entry. Publish only fast-forward updates after the gates.

## Stop stops promoted waits (train 2b, 2026-12-06)

The train gate on cc-09 went red on `goat2-host` `core_behaviour`
`stop_holds_queue_stops_wait_children_and_keeps_async_children` (timeout "wait child stopped"), only with this
branch: the person's follow-up promoted the wait, so the child left the run's wait mode and Stop no longer reached it.
Coordinator decision (2026-12-06): Stop wins. A wait child promoted only because a person queued a follow-up is still
the run's work; Stop stops it like an un-promoted wait, and only children started async on purpose survive Stop.

Change: `Host::detach_wait_mode_child` keeps the caller's own promoted children (started in wait mode by the run, or
its direct children it waited on; never peers or remote threads) in a per-run `promoted_waits` set.
`stop_wait_children_with_hold` stops those still running and records their interrupted report without a wake. A
normal run end forgets the set. A person's interrupting message also forgets it first, so SOTA-1's
`wait_run_end_and_reply_wait_promote_on_human_message_but_ignore_system_or_child_input` (promoted children survive an
interrupt message) keeps passing. In the old test only the wait-call assertion changed, `cancelled` to
`promoted_to_background`, because the follow-up answers that call before Stop; every Stop assertion is kept. New test
`stop_stops_a_promoted_wait_child_and_keeps_async_children`.

Observed on cc-10: both tests red without the host-core change (timeouts "wait child stopped" and "promoted wait
child stopped"), green 3/3 with it; `cargo test -p goat2-host-core --lib` 1187 passed, 0 failed, 2 ignored;
`cargo test -p goat2-host --test core_behaviour --test bot_runtime` 294 and 99 passed; clippy `-D warnings` on
goat2-host-core and goat2-host and `cargo fmt --all --check` clean.
