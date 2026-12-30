# One copy of the browser page scripts

## Goal

The direct browser engine embeds the page scripts of `packages/browser-core` itself, the browser packages are tested in
CI, and the MIT notices for Nabitab and Ovis are in place. Nothing changes for users.

## Baseline & Audit Evidence

Base `a03f630395249cb94688ba029b7a8e43661c873f`, observed on 2026-12-30.

- `crates/goat2-host-screen/src/direct_cdp/js/` held 21 files (3,277 lines), byte-identical to
  `packages/browser-core/src/page-scripts/` (`diff -r`). A script and a test kept the two folders equal.
- No workflow ran the tests of `@goat2/browser-core`, `@goat2/secret-redaction` or `@goat2/chrome-extension`.
- `scripts/ci-select-rust-crates.py` did not know `packages/browser-core/`, so a change there checked the whole workspace.
- `apps/desktop/src/screen/ScreenTabPdf.test.ts` also read the crate's copy.

## Decisions

- `scripts.rs` embeds each script once and the other modules import the constant. `SENSITIVE_TRACKER_SCRIPT` stays in
  `sensitive_redaction.rs`, where its other callers expect it. The paths are literals because
  `scripts/ci-slice-fingerprint.py` finds embedded files by reading them.
- The copy script and the byte comparison are deleted with the copies. A missing script now fails to compile. The
  settle test in `browserCore.test.ts` now runs `dom_settle.js` as well as its TypeScript twin `DOM_SETTLE_FUNCTION`.
- `scripts/lane-merge.sh` picks crates from `crates/` paths, so a page script edit would have skipped cargo once the copies
  were gone. It now selects `goat2-host-screen`.
- The three suites run as one step of Fast TypeScript checks, when their paths change on a pull request and on every
  manual run that starts that job (`lane=full`, `web` or `fast`).
- `docs/PROVENANCE.md` lists the Nabitab parts under other licenses, which stay out of GOAT 2.

## Verification Proofs

On Linux x64, with the changes of this entry:

- `cargo test --locked -p goat2-host-screen`: 1,392 passed, 2 failed, 1 ignored. The two failures,
  `a_real_headless_page_draws_webgl_and_webgl2` and
  `a_selector_does_not_reach_into_a_frame_an_observation_withholds`, fail with the same messages on the base commit on the
  same machine.
- `cargo clippy --locked -p goat2-host-screen --all-targets -- -D warnings`: passed.
- The three browser package suites: 949 tests passed, in 5 seconds together. Their typechecks passed.
- `ScreenTabPdf.test.ts`, `third-party-notices.test.ts`, `test-lane-merge.sh`, the CI selector, fingerprint, slice reuse, fast
  check, train routing, wire budget, cache policy and release tests: passed.
- The change detection step of `ci.yml`, run on scratch repositories: the browser step starts for the three paths, for an
  escalated train and for `ci:full`, and stays off for web-only and Rust-only changes. The first independent review found
  that a docs-only `ci:full` pull request asked for the step while its job was skipped. `ci:full` now starts the job.
- `node scripts/check-discipline.ts origin/goat2 HEAD` and `pnpm check:ratchets`: passed.

NOT RUN: a manual `lane=full` run, macOS and Windows builds outside CI, `cargo package` (the crate is not published).

## Open Gaps

The release notices list Nabitab from this change on, before any of its code is used. If none is taken, remove the entry.
