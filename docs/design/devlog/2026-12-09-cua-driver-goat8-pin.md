# cua-driver goat.8 pin (2026-12-09)

Pins the goat-cu driver release `cua-driver-rs-v0.73.1-goat.8` (goat-cu `b72c2585d99fab4ace7c8a4f1ecf618cb70b262e`, goat-ci release run `48225964973`).

## What the release changes for computer use (macOS)

- Clicks on controls of a remote Open/Save panel shown as a sheet bind on the first sample instead of waiting out the 5 s actionability budget.
- Nested sheets (Go to Folder on a Save sheet) are accepted as sheets of their window for set_value, keys and clicks; a focused sheet is the key target.
- `invoke_menu` without a window resolves a windowless app once only AppKit's off-screen helper windows remain.
- App-modal alerts: an alert that the app's AXWindows lists as a modal dialog (or its on-screen surface) can be brought to the front and is listed once.

## Pin locations

- `crates/goat2-host-cua/src/cua/pin.rs`: commit, tag, run id, version, five archives and SHA-256s.
- `scripts/fetch-cua-driver.sh`: tag, version, commit, five SHA-256s.
- `Cargo.toml` comment and `cua-driver-contract` rev; `Cargo.lock` contract entry only.

## Verification

- Release assets: `shasum -a 256 -c SHA256SUMS` OK for all five; `gh attestation verify --source-digest b72c2585... --signer-workflow goat-si/goat-cu/.github/workflows/goat-ci.yml` OK for all five; darwin binary reports `cua-driver 0.73.1-goat.8`.
- `scripts/fetch-cua-driver.sh <dest>`: downloaded, verified and returned the executable.
- `cargo test --locked -p goat2-host-cua`: 706 passed, 0 failed.

NOT RUN: `cargo test --workspace`, live desktop dogfood through the packaged app.
