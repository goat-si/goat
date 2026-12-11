# Unused simulator and emulator disk cleaner

## Goal
Offer an opt-in, dry-run-capable cleaner for devices unused for at least 30 days, while protecting shared and running devices and treating unknown age as recent.

## Baseline & Audit Evidence
Baseline: `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`.

- Observed: `crates/goat2-host-device/src/device/operations.rs:182` defines the discovered device fields without a last-used time; `operations.rs:306` maps those fields into the public summary.
- Observed: `crates/goat2-host-device/src/device/operations.rs:220` reports incomplete discovery separately; an incomplete result cannot establish that an emulator is stopped.
- Observed: `crates/goat2-host-device/src/device/operations.rs:92` validates simulator identifiers against bulk selectors.
- Observed: `crates/goat2-host-device/src/device/mod.rs:102` configures idle shutdown for owned devices, not persistent disk cleanup.

## Plan and decisions
The operation needs trusted last-use evidence for externally launched devices on both platforms, complete running-state discovery, and a way to prevent a device starting between its final check and deletion. Unknown or incomplete evidence must fail closed. Once these boundaries are established, write fake-runner tests for the enabled and disabled paths, dry run, protected names, exact age threshold, unknown age, incomplete discovery, running devices, invalid selectors, changes before deletion, and failure followed by successful cleanup. Record a failing behavioral assertion before implementing. Keep the integration typed and opt-in; do not add a wire contract in this slice.

## Active Branches/SHAs
Branch `goat2_pr076-device-unused-emulator-cleaner`; baseline above. No implementation yet.

## Verification Proofs
`scripts/disk-preflight.sh`: passed with 257 GB free. Baseline audit is source inspection only.

NOT RUN: red-first regression, slice gate, formatting, clippy, typecheck, ratchets, i18n, discipline check, independent review, and real device commands.

## Open Gaps
The current device boundary does not provide trustworthy last-use data. The platform-specific source and its semantics for external use have not been established. Running-state checks can race independent device launches; no cross-process exclusion or platform atomic delete precondition has been identified. Do not infer safety from stale listings or filesystem modification times. Resolve these before implementing a deletion path.
