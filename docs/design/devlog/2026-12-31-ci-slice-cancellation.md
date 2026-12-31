# CI slice reuse after a cancelled PR edit

## Goal and evidence

Base `bb7743ebc17a5aca5dfbb3517fb565afcf903f06`, code `9513ffd3a94514f3f73c07ba8d3de603ade9a856` on `goat/8c124c06`.
Run 52971164733 on #8121 was cancelled at `315c466b7d2`. Job 164009634313 on
`45a8f52b118d` reported `failed_prev` for Fast Rust, Windows, Clippy and macOS.
The earlier run 52952298647 did have genuine host-crate and browser failures.

## Decisions

- Keep `edited`. GOAT 1 at `916b5ccc1b2:.github/workflows/goat-ci.yml:31-39`
  filtered body edits. GOAT 2 consumes the train manifest and waivers from the
  body at `bb7743ebc17a:.github/workflows/ci.yml:820,1106,1211`.
- In `scripts/ci-slice-reuse.py:863-903`, check real job failures first,
  verify the guarded files at a cancelled head, then keep searching for a
  complete proof on the same PR. Leave pagination and retroactive checks intact.
- At the base, `.github/workflows/ci.yml:2921-2937` typechecks web and desktop,
  tests desktop and builds web. Repo policy runs independently. Keep the frozen
  baselines, web inputs and desktop reads of the OAuth contract, CDP test data
  and release public key in `scripts/ci-slice-fingerprint.py:320-335`.
- `crates/goat2-engine-acp/tests/layer_invariants.rs:75-94` reads root and crate
  manifests. `crates/goat2-engine-api/src/vault_fence/own_device_tests.rs:31-64`
  walks every crate's Rust sources. Include those sources when testing API
  itself. Continue hashing each selected crate's complete dependency tree.

## Checks

Before the fix, cancellation and matrix cases failed in `scripts/ci-slice-reuse.test.py`.
Both modes in `scripts/ci-slice-fingerprint.test.py` changed desktop and ACP
fingerprints on a screen-only source change. Both suites passed after the fix.
Replaying the two train trees locally selected only ACP for engines. The new
desktop and engine fingerprints matched across all three changed CDP files.
Fast Rust, Windows, Clippy, macOS and wire budget still changed as expected.

The broad script sweep reproduced unrelated baseline failures in cache pruning,
SQLite, Korean and Russian pairing text, signing preflight, lane cleanup and
Linux-only zigbuild setup. The SQLite suite passed with Homebrew SQLite.
NOT RUN: a new Stage 2 train or release. Final head checks belong in the PR.
