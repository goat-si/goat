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

## Follow-up audit (2026-12-12)
On branch `goat2_pr076-r2` at `19da474b82586e0f93d687684105c241f6e05bd8`, the approved design selects last boot time for simulators and the newest file modification time for emulator folders, with unknown values kept. An independently published simulator-list JSON fixture contains an RFC 3339 `lastBootedAt` field on device rows; no matching field was found in this repository. Its provenance still needs to be recorded alongside a sanitized local test fixture before treating the simulator path as verified.

Existing Android discovery is not a safe deletion predicate: `crates/goat2-host-device/src/device/android_adb.rs:342` falls back to a serial when a running emulator's name cannot be read, and `android_adb.rs:450` skips a failed name lookup. A cleaner must instead fail the platform's discovery when any relevant running emulator cannot be identified. It must also recheck all evidence before each deletion. Even then, an externally started emulator can race the final recheck and deletion; this residual race needs explicit disclosure.

`scripts/disk-preflight.sh`: passed; 252 GB free. No implementation or regression test was written in this follow-up.

NOT RUN: red-first regression, all requested gates, independent review, and real device commands. The branch is not ready for a PR.

## Implementation (2026-12-12, branch `goat2_pr076-r3`)
The cleaner is built: `crates/goat2-host-device/src/device/emulator_disk_cleaner.rs` (rules, re-check and delete flow, `DeviceService::clean_unused_devices`), `emulator_disk_cleaner_probe.rs` (Simulator JSON, `avdmanager list avd` and emulator console parsing, RFC 3339 parsing, AVD folder inspection, the real tool runner), `emulator_disk_cleaner_tests.rs` (fakes only), wired in `device/mod.rs` and `service_build.rs`.

Decisions as implemented:
- Opt-in off by default (`UnusedDeviceCleanupRequest::default()` is `enabled: false, dry_run: true`); a disabled request runs no tool. Enabled runs are dry runs unless `dry_run: false`. Every device seen is reported with `WouldRemove`, `Removed`, `Kept`, `Skipped` or `Failed` and a typed reason; a skipped platform carries its reason.
- Simulators: `simctl list devices --json`; only state `Shutdown` with a parseable RFC 3339 `lastBootedAt` at least 30 days before the injected clock (inclusive) is eligible. Missing, non-string or unparseable timestamps keep the device. UDIDs must pass `validate_simulator_uuid`. A row without UDID, name or state, a duplicate UDID or unreadable JSON skips the platform. The provenance gap noted in the follow-up audit is handled by failing closed: the parser needs no field beyond `udid`, `name`, `state` and an optional `lastBootedAt`, and the tests use synthetic fixtures.
- AVDs: names and folders come from `avdmanager list avd` (the tool that also deletes), so the folder inspected is the one the tool deletes. Rows the tool could not load are kept. Age is the newest file modification time in the folder (directories and symlink targets excluded, symlinks not followed); no file means unknown and the AVD is kept; any unreadable entry keeps it; any `*.lock` entry (file or directory) keeps it.
- Running emulators: `adb devices`, then `adb -s <serial> emu avd name` for each emulator serial (and loopback TCP serials). A failed adb listing, or any emulator whose name cannot be read (failed command, `KO`, no name), skips the whole Android platform before any folder is read. This replaces the serial fallback in `android_adb.rs` for this purpose.
- Protected: names starting with `GOAT Dev` and `goat-dev` on both platforms.
- Before each delete the platform is listed again and every rule re-applied (Simulator row unchanged; AVD row, running set, lock entries and folder snapshot unchanged). A changed device is skipped. A failed re-check stops deletion on that platform for the rest of the run. A refused or failed delete is reported and never retried. One run at a time (`run_lock`).
- Residual race (also in the module doc comment and PR body): a device started by another program or another GOAT action between the final re-check and the delete is not caught. Simulators rely on the Simulator tool refusing to delete a device that is not shut down; `avdmanager` has no such guard, so an emulator launched in that short window can lose its AVD.
- Reachability: typed API `DeviceService::clean_unused_devices(UnusedDeviceCleanupRequest) -> UnusedDeviceCleanupReport` with a service-level test. No host setting, RPC or UI carries the opt-in yet; making it user-reachable needs a persisted opt-in setting, a host RPC or route that calls this method with the person's `dry_run` choice, its contract types, and a Settings surface that shows the report before a person confirms deletion. No wire contract is added in this slice.

## Verification Proofs (implementation)
RED at `3c929d2156f` (typed API and wiring, empty cleaner bodies): `cargo test -p goat2-host-device emulator_disk_cleaner` -> `test result: FAILED. 2 passed; 17 failed`. The two passing tests check the protected-name predicate and the opt-in-off default, which the type layer already provides. Failures were assertions such as `emulator_disk_cleaner_tests.rs:216:28` (no report entry), `:273` (no would-remove list), `:805` (RFC 3339 parse), `:778` (AVD list), `:864` (folder inspection), `:894` (service run reports no platforms).

GREEN gate results are recorded in the PR body and in the lane report for the pushed head.

Pre-existing failures reproduced on base `907259c81ed` with this branch's changes absent: `device::tests::erase_and_shutdown_reject_bulk_simctl_selectors_and_undiscovered_uuids` (`mod_tests.rs:90`, expects an error from `erase_device` on an unknown UDID and gets `Ok` on this machine) and `cargo clippy -p goat2-host-device --all-targets -- -D warnings` stopping in `crates/goat2-host-kit/src/appearance_theme_set.rs:82`. The crate's own lints pass with `--no-deps`.

NOT RUN: real `xcrun simctl`, `adb` or `avdmanager` against real devices (forbidden by the lane rules; the real runner is a thin wrapper over `run_direct_command`), Windows and Linux runs, independent review.

## Open Gaps (after implementation)
User reachability (setting, RPC, UI) is the next slice. The residual race above remains by design.
