# Browser live control regression audit

Base: `98e812109617c6062d5fc239b0f620223381e074`; class C3.

Plan: trace WebSocket navigation and release through the browser live-control table to the
relay and capture gate. For each reported regression, run a targeted failing test on the
unmodified production code, then make the smallest fix and rerun it. Preserve new-tab
opening, typed refusals, per-tab cleanup ordering, and capture fencing. Run the requested
screen and WebSocket suites, formatting, clippy, and discipline check; report any unrun gates.

Finding 1: `cargo test -p goat2-host-screen navigate_existing_tab_requires_ready_lease -- --nocapture`
failed on the base with `existing tab must refuse navigation without a ready lease: Ok(...)`.
The fix refuses existing-tab navigation without the caller's ready lease; opening an absent
tab remains supported. The targeted test passed after the first implementation.

Finding 2: with base production files, `cargo test -p goat2-host-screen
release_control_revokes_during_slow_navigation -- --nocapture` failed with `release waited
for an in-flight navigation` after the in-process fake signaled navigation had started.
Release now revokes synchronously and queues serialized browser cleanup. The targeted test
passes and verifies old cleanup precedes the next takeover.

Finding 3: NOT CONFIRMED. A temporary regression test on the base opened the helper fallback,
subscribed to the old tab and observed an actual `LiveFrame` request with
`allow_human_owner: false`; `fallback_open_clears_old_takeover_capture_gate` reported
`1 passed; 0 failed`. The existing `notify_revoked_leases` call clears the takeover flag.
No production change was made for this claim.

Verification on the changed code: `cargo fmt --check` and
`cargo clippy -p goat2-host-screen -p goat2-host-ws --all-targets -- -D warnings` passed;
`cargo test -p goat2-host-screen live_control` passed 9 tests and
`cargo test -p goat2-host-ws live_view` passed 8 tests;
`node scripts/check-discipline.ts 98e812109617c6062d5fc239b0f620223381e074 HEAD`
reported 0 findings. Disk preflight passed with 374 GB free.

The additional `cargo test -p goat2-host` was interrupted during compilation after `du -sh
target` reached 25 GB, beyond the 15 GB lane budget. The lead owns target cleanup.

NOT RUN: full host suite (interrupted), `cargo check --workspace --all-targets --locked`
(target already exceeds the lane budget), independent review (delegation excluded by the
brief), cross-platform host run.
