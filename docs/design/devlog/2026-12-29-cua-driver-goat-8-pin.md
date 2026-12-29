# CUA driver goat.8 pin and contract sync

## Goal

Bump GOAT 2's pinned `cua-driver` release from `cua-driver-rs-v0.79.2-goat.7`
(`c43afaa1323d9538b3e507ab8604fc6137b5732b`) to `cua-driver-rs-v0.79.2-goat.8`
(`9f34879f9bc3bf2ef8f33dc5b837f816fa8ef847`) and sync the vendored
`cua-driver-contract` crate.

## Base and release evidence

- Base: `origin/goat2` at `d492dfaf257ecd36ad3f4e9fb719ae9414245e80`.
- Branch: `chore/bump-cua-driver-goat-8` (delivered as local git bundle +
  `pr-body.md` + `SHA256SUMS`; not pushed).
- Source repository commit: `goat-si/goat-cu-src`
  `9f34879f9bc3bf2ef8f33dc5b837f816fa8ef847` (Wave 1 `#429` Windows
  UIPI/DWM/GDI hardening, `#430` Linux Wayland/portal/glibc 2.28, `#431`
  macOS GPU-scaled capture/overlay/grounding, `#432` two-lane SHM frame ring /
  credential pause / IPC resilience, plus `#433` Windows SHM drop fix, macOS
  TCC test gate, and `0.79.2-goat.8` bump).
- Source workflow run: `goat-ci` run `52439720137` (`push` on tag
  `cua-driver-rs-v0.79.2-goat.8`, `conclusion: success`).
- Public release: `goat-si/goat-cu` tag `cua-driver-rs-v0.79.2-goat.8`
  (`publishedAt: 2026-12-29T03:46:39Z`). `SHA256SUMS` downloaded via
  `gh release download` and verified byte-for-byte against GitHub release asset
  digests and `cua-driver-rs-0.79.2-goat.8.intoto.jsonl` SLSA subjects.
- `crates/goat2-host-core/src` untouched (`+0` lines). `docs/structure/*` and
  `scripts/ratchets.json` untouched.

## Changes

- Updated `crates/goat2-host-cua/src/cua/pin.rs` and
  `scripts/fetch-cua-driver.sh` with `GOAT_CU_COMMIT`, `RELEASE_TAG`,
  `DRIVER_VERSION`, archive names, and all five platform SHA-256 digests from
  `SHA256SUMS`.
- Synced `vendor/cua-driver-contract` (`src/lib.rs`, `src/outputs.rs`,
  `Cargo.toml`, `README.md`) to `9f34879f9bc3bf2ef8f33dc5b837f816fa8ef847`
  (additive `EscalationDisposition`, `ErrorOutcome`, and `ActionPhasesMs`
  error metadata types), preserving the local `discipline-allow` comment in
  `src/witness.rs` and the minimal one-line `Cargo.lock` version update.
- Updated `Cargo.toml` provenance comment, `docs/PROVENANCE.md`,
  `docs/parity/computer-use-engine.md`,
  `crates/goat2-host-cua/src/cua/driver/window_reads.rs` and
  `crates/goat2-host-cua/src/cua/live_frames/shm_ring.rs` doc comments (noting
  `0.79.2-goat.8` advertises `two_lane/1` and `shm_ring_8mib/1`),
  `crates/goat2-host-cua/src/cua/provision/tests.rs`, and
  `crates/goat2-host-cua/src/cua/engine/tests/screen_capture_switch_tests.rs`.

## Verification

- PASS `scripts/disk-preflight.sh` (770 GB free, kache 2.4.0 healthy).
- PASS `cargo fmt --all --check`.
- PASS `cargo test --locked -p goat2-host-cua` (1319 passed, 0 failed, 7 ignored).
- PASS `cargo clippy --locked -p goat2-host-cua --all-targets -- -D warnings`.
- PASS `cargo test --manifest-path vendor/cua-driver-contract/Cargo.toml --target-dir target`
  (122 unit + 4 integration passed, 0 failed; standalone `vendor/cua-driver-contract/Cargo.lock`
  and standalone `.dSYM` artifacts removed afterward).
- PASS `node scripts/check-discipline.ts origin/goat2` (0 findings).
- PASS `pnpm check:ratchets` (all checks pass).
- PASS `python3 scripts/check-layers.py --manifests` (80 crates, 0 violations).
- PASS `bash scripts/test-fetch-cua-driver.sh` (all cases passed).
- PASS `node --test scripts/release/cua-artifacts.test.ts` (6 passed, 0 failed).
- PASS live smoke fetch: `scripts/fetch-cua-driver.sh <temp-dir>` against
  `cua-driver-rs-v0.79.2-goat.8` (downloaded `darwin-universal`, verified
  `SHA256SUMS` + offline Sigstore SLSA attestation against `goat-si/goat-cu-src`
  commit `9f34879f9bc3bf2ef8f33dc5b837f816fa8ef847` and tag ref
  `refs/tags/cua-driver-rs-v0.79.2-goat.8`, extracted, verified
  `cua-driver --version` == `0.79.2-goat.8`, removed temp dir).
- PASS independent C4 C-Gate review (`gemini-4-neon`, high reasoning): `PASS`
  with 0 P0 / 0 P1 / 0 P2; verified all 5 archive hashes byte-for-byte against
  live `SHA256SUMS`, GitHub API digests, and SLSA bundle subjects; both P3 doc
  nits (`shm_ring.rs` comment and final devlog verification section) resolved
  and re-verified.
- NOT RUN: full workspace `cargo test --workspace` (targeted host policy on `mbp-hub`).
- NOT RUN: live `0.79.2-goat.8` driver end-to-end GUI acceptance on macOS,
  Windows, or Linux (including the 7 ignored live-driver tests in
  `goat2-host-cua`).
- NOT RUN: Windows/Linux archive downloads via `scripts/fetch-cua-driver.sh --platform ...`
  (only `darwin-universal` live-fetched; Windows/Linux hashes verified against
  `SHA256SUMS`, GitHub API digests, and SLSA attestation subjects).
