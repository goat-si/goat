# Sidecar pins: cua-driver goat.9 and agent-iphone alpha.11 (2026-12-09)

Bumps both bundled sidecars for the Nightly `.3` cut (G2-2), on `origin/goat2` `0f2ef3390c9c2e879f71c85a43dcc381badf6a6e`.

- cua-driver: `cua-driver-rs-v0.73.1-goat.8` -> `cua-driver-rs-v0.73.1-goat.9` (goat-cu `f03270e10f3668acc1d148281f6a202a6e21289b`, goat-ci release run `48297673682`). Includes goat-cu #340 (Windows save panel P0), #373 (GC-1), #374 (GC-2) and #375 (release bump).
- agent-iphone: `v0.1.0-alpha.10` -> `v0.1.0-alpha.11` (agent-iphone Wave 1 #37-#40: Z-order/OCR fusion, parallel Simulator PID probe and openApp pinning, AX-only observe with opt-in Vision OCR, physical iOS fast FillText and push lifecycle). The binary still reports `agent-iphone 0.1.0`, so `SIDECAR_VERSION` is unchanged.

## Pin locations

- `crates/goat2-host-cua/src/cua/pin.rs`: commit, tag, run id, version, five archives and SHA-256s.
- `scripts/fetch-cua-driver.sh`: tag, version, commit, five SHA-256s.
- `Cargo.toml` comment and `cua-driver-contract` rev; `Cargo.lock` contract entry only (version and source lines; `cargo metadata --locked` resolves with no other change).
- `crates/goat2-phone/src/pin.rs` and `crates/goat2-phone/src/sidecar_tests.rs`: tag, five archives, `classes.dex` and their SHA-256s.

## Verification

- Hashes taken by exact string replacement from the releases' own `SHA256SUMS` assets (`curl -fsSL .../SHA256SUMS`), which match the hashes in the G2-2 brief for all eleven assets.
- Downloaded darwin archives and `classes.dex` re-hashed locally and match; `cua-driver --version` prints `cua-driver 0.73.1-goat.9`, `agent-iphone --version` prints `agent-iphone 0.1.0`.
- `gh attestation verify` of the goat.9 darwin archive with `--source-digest f03270e1...` and `--signer-workflow goat-si/goat-cu/.github/workflows/goat-ci.yml`: exit 0.
- `git ls-remote` confirms tag `cua-driver-rs-v0.73.1-goat.9` is `f03270e10f3668acc1d148281f6a202a6e21289b`.
