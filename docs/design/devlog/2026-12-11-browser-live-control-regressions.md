# Browser live control regression audit

Base: `98e812109617c6062d5fc239b0f620223381e074`; class C3.

Plan: trace WebSocket navigation and release through the browser live-control table to the
relay and capture gate. For each reported regression, run a targeted failing test on the
unmodified production code, then make the smallest fix and rerun it. Preserve new-tab
opening, typed refusals, per-tab cleanup ordering, and capture fencing. Run the requested
screen and WebSocket suites, formatting, clippy, and discipline check; report any unrun gates.

NOT RUN: regression proofs and verification are in progress.

Finding 1: `cargo test -p goat2-host-screen navigate_existing_tab_requires_ready_lease -- --nocapture`
failed on the base with `existing tab must refuse navigation without a ready lease: Ok(...)`.
The fix refuses existing-tab navigation without the caller's ready lease; opening an absent
tab remains supported. The targeted test passed after the first implementation.
