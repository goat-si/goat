# PART_HOT W3-2: split the large goat2-host-assets files

## Goal
Bring every non-test file in `crates/goat2-host-assets/src` over 1,000 lines under that limit as
private submodules, with no behavior change, every public and crate item at its old path, the same
tracing targets and the same test names.

## Baseline & Audit Evidence
Baseline `origin/goat2` 9a7c49acb2. Observed sizes: `assets/mod.rs` 3,087, `assets/uploads.rs` 2,868,
`files/file_io.rs` 2,023, `assets/app_icons.rs` 1,615, `html_render/browser_capture.rs` 1,193.
`files/tests.rs` (3,249) and `html_render/browser_capture_tests.rs` (1,021) are test files and stay as
they are. `apps/web/src/artifacts/artifactShell.test.ts` reads `HTML_CSP` from `assets/mod.rs` by
path, so that constant stays there. No script, ratchet, `include_str!` or `#[path]` names the split
files otherwise; `scripts/ratchets.json` and `scripts/lib/ratchets.ts` are untouched.

## Decisions
- Types and struct definitions stay in the parent file; functions and `impl` blocks move. Each child
  starts with `use super::*;`, so names resolve exactly as they did in the original file scope.
- `assets/`: `storage.rs` (owner-only files, blob files, content types), `service.rs` (construction,
  icons, index, thread blobs), `serve.rs` (mint and open), `http.rs` (routers), `tests.rs`.
- `assets/uploads/`: `create.rs` (create, discard, put, publish), `send.rs` (resolve, bind, settle,
  test hooks), `sweep.rs`, `tests.rs`; `forward.rs` unchanged.
- `files/file_io/`: `read_file.rs`, `write_file.rs`; `publish_hook` and `device_name_tests` stay inline.
- `assets/app_icons/`: `icon.rs` (locate and convert icons, PNG/ICNS), `plist.rs`, `tests.rs` (still
  `pub mod tests` under `cfg(any(test, feature = "test-support"))`).
- `html_render/browser_capture/cdp.rs`: `impl Cdp` and its helpers; the `Cdp` struct stays in the parent
  because the tests read its fields.
- Visibility: moved private items and the methods other files call are `pub(super)`; the parent
  re-exports each moved item at its original visibility, under `#[cfg]` where it exists only there
  (test-only names under `#[cfg(test)]`).
- Moved `tracing::warn!` calls name their old target (`goat2_host_assets::assets` or
  `goat2_host_assets::assets::uploads`), so `GOAT2_LOG` filters match as before.
- `super::` paths in moved code became `crate::assets::`, `crate::files::` or `crate::html_render::`.
- `assets/tests.rs` was 1,010 lines after the move; three tests that built the same thread through the
  same `EngineConfig` and `ThreadCreated` values (only the title differed) now call one
  `create_test_thread` helper. Test names and bodies otherwise unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-split-host-assets | W3-2 lane | this split | see the PR (2026-12-10), pushed, PR opened by the coordinator |

## Verification Proofs
On 7758a102e1 (observed; later commits are this devlog only): `cargo test -p goat2-host-assets`
187 + 11 + 6 passed, 0 failed; `cargo clippy -p goat2-host-assets --tests -- -D warnings` clean;
`cargo check --workspace --all-targets --locked` clean; `cargo fmt --all --check` clean;
`pnpm check:ratchets` pass; `python3 scripts/v1-lift.py --check` 0 problems;
`node scripts/check-discipline.ts 9a7c49acb2 HEAD` 0 findings (9a7c49acb2 is the merge base).
Review (reported, Codex gpt-6.1-terra xhigh): C-Gate PASS on 9609eccd5f, no P0/P1; its two P2s (the
two crate paths above) are fixed in 7758a102e1. A line-multiset comparison against
the baseline (whitespace, imports, `pub(super)`, `super::` rewrites and log targets normalized) shows
only rustfmt reflow and the test helper; the test-name lists of each split file match the baseline.
Rustdoc with private items reports no broken intra-doc links; its ten warnings predate the split.
NOT RUN: full CI (`scripts/ci-full.sh`), macOS and Windows builds (cfg-gated re-exports were checked
by reading each gated item's users).
