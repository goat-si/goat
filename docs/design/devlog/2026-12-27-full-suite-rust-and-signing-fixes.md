# Full suite: Rust, Windows Pen and macOS signing failures

## Goal

The full suite passes on the goat2 tip again. Base: 0635d14af2c, where run 52165371260 failed.

## Baseline & Audit Evidence

- Rust tests (core), reported by CI: `goat2-pen-testkit` built `goat2-pen-rust` with `--target goat-ci-target`. The runner makes the
  target folder before cargo runs, and cargo adds `CACHEDIR.TAG` only to a folder it makes itself.
- Observed with cargo 1.95 in a scratch crate:

  | File | Target folder cargo made | Target folder made before | Triple's folder in either |
  |---|---|---|---|
  | `.rustc_info.json` | yes | yes | no |
  | `CACHEDIR.TAG` | yes | no | yes |
  | `.cargo-lock` | in the profile folder | in the profile folder | in the profile folder |

  So the old rule also misread every `--target` run: it took the triple's folder for the target folder.
- Rust tests (host-it-2-of-3), reproduced: `fleet_updater_ws.rs` expected 7 diagnosed providers. #7610 took Cursor out of
  `PROVIDER_CLIS`, which has 6.
- Windows Pen tests, reported by CI: #7588 renamed `pen_links::transport::impl_tests` to `pen_links::transport::tests`, and the
  workflow kept the old filter.
- Web & Desktop, reported by CI: the job was cancelled at its limit of 30 minutes. Its web tests alone took 25m48s.
- macOS lint & tests, reported by CI: `pen/scripts/build.sh` tried only the `openssl` on PATH, which is LibreSSL on macOS, and then
  a `python3` without `cryptography`.

## Decisions

- `layout()` takes a folder for the target folder when it holds `.rustc_info.json` or is CARGO_TARGET_DIR. A tag counts only one
  folder above the profile's parent. A folder nothing speaks for is the target folder, never a triple.
- The fleet test compares the provider names, so the next change of the list says which one moved.
- `build.sh` tries `openssl` on PATH, then Homebrew's `openssl@3` for Apple silicon and Intel, then Python. Each must say it is
  OpenSSL 3 or later. There is no new setting. The test runs a copy of the script with the two Homebrew folders moved.
- Web & Desktop gets 45 minutes.

## Verification Proofs

- Before the fixes: the 6 layout tests, the fleet test (6 against 7) and the new signing test (CI's message) failed.
- After: `cargo test --locked` passes for `goat2-pen-testkit` (10 tests), `goat2-host --test fleet_updater_ws` (2) and
  `goat2-host-mesh` (483, 1 ignored). `pen-install-trust.test.ts` passes (4).
- Tests matched on Linux by the workflow's goat2-host-mesh filters: `pen_dial` 20, `pen_node` 51, `pen_links::transport::tests` 2.
  One of the last two is Unix-only, so Windows runs the other.
- `cargo test --locked -p goat2-pen-net`, which builds the Pen binary through `pen_binary()`, passes in a target folder without
  `CACHEDIR.TAG`, with and without CARGO_TARGET_DIR, and with `--target x86_64-unknown-linux-gnu`.

NOT RUN: the full suite, the Windows and macOS jobs, and signing with a real Homebrew OpenSSL.

## Open Gaps

- The macOS job still fails if its runner has no `openssl@3` from Homebrew and no Python with `cryptography`.
- 45 minutes is room for the load seen in that run. The web tests are not faster.
