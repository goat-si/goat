# Browser captures follow the emulated viewport

GOAT now captures a 1440 × 900 desktop and a 390 × 844 mobile layout at 2× as 1440 × 900 and 780 × 1688 pixels. A local full-access thread can save a masked PNG under its workspace or provisioned scratch directory without returning an image to the model.

## Baseline and audit

The lane started at `9c4a181538e9acfb5b6199755703c6898a3568af` and fast-forwarded to `e11229e8304d032d6f95b0ea0eec46fe815b7129` for the upstream line-budget repair. The branch has no host-core changes.

- `crates/goat2-host-skills/src/skills/builtin.rs:434` and `crates/goat2-host-skills/src/skills/builtin/guides.rs:401` let two failures justify a browser switch. The resident rule and both installed guides now route all rendering through GOAT. Both guides give the delegating agent the launch rule, tool-less handoff, macOS HOME restriction and one loopback recipe.
- `apps/desktop/src/preview/Screencast.ts:504,603,806` captured the guest surface, then resized to CSS width capped at 1280. High detail could not recover those pixels. The direct engine already produced a native frame, but `crates/goat2-host-screen/src/screen/image_ingest.rs:109` capped its auto preview. An emulated viewport now defaults to the high preview budget. Explicit auto still requests 1280.
- The independent plan audit required private creation under existing directories, an explicit native capture signal, handoff instructions and retryable script cleanup. The desktop and direct collectors originally considered only the viewport. Full-page capture now covers the document in the same verified masking path. It requires the scroll origin, refuses crop combinations and oversized frames, and never supplies clickable viewport coordinates.
- The path stays on the host. The authenticated screen run selects admitted workspace and scratch roots. Code cells, unbound REPLs and download buckets do not acquire write authority. The guarded writer rejects links and traversal, rechecks the directory chain on commit and never overwrites a file. Unix staging starts private. Windows inherits the destination ACL. File-only delivery bypasses image registration entirely.
- The browser-core mirror had 16 scripts and a 15-script test while Rust shipped 20. The source copies and manifest now match the embedded versions, including existing sensitive-value tracking. No unrelated embedded scripts changed.

## Implementation and review

`fix/goat-browser-emulate-shot-guidance` carries the initial change in `f9390c175673df65c87f226d2a82f2e53de9ff5b`, script restoration and visible fallback text fixes in `991c19f071ca0cca336fb64a0ff284bbaf9f2e5e`, script parity in `1bba6c48a1152f817fb4027c4635e29434b19e86` and takeover handling in `a6bb71f2b7ca31a633e7678a60a06d6c233d9239`.

The first independent review found three P1s. The second confirmed all three closed and identified a P1 in the host retry gate after human takeover. The desktop emulation keeper owns cleanup in that case. The host now lets the next cell claim the tab after handback. The new takeover regression passed alongside the unsupported, interrupted-reset and masked-file cases. No open findings remain. The two-round limit precluded independent sign-off on the final correction.

## Verification

- Red first. Four desktop fixture cases failed against the old guest capture and script plan. All five real screen-cell regressions failed before wiring the new arguments and preview sizing. The focused desktop and Rust runs then passed. The real desktop CDP test verified the right edge and below-fold masks, including fallback text. The test now waits for the emulated page to paint before capture.
- `cargo test --locked -p goat2-host-screen -- --test-threads=4` passed 1,239 unit tests and one doc test. The existing signed-in Aside test is ignored.
- `cargo test --locked -p goat2-screen-cell -p goat2-host-skills -p goat2-host-mcp-catalog` passed 401 tests. The existing catalog benchmark is ignored.
- `GOAT2_CONTRACTS_BLESS=1 cargo test --locked -p goat2-contracts --test generated` passed all seven checks. `pnpm --filter @goat2/browser-core check:parity` verified all 20 scripts, and the package typecheck and nine tests passed.
- `pnpm --filter @goat2/desktop typecheck` and `pnpm --filter @goat2/desktop build` passed. The Linux test fixtures used the existing browser binaries and test-only sandbox opt-out on this user-namespace-restricted host.
- `node --test --test-concurrency=1 --test-force-exit 'apps/desktop/src/screen/**/*.test.ts' 'apps/desktop/src/preview/**/*.test.ts'` after building the desktop package passed 1,202 tests with no failures or skips. Earlier parallel runs stalled on loopback navigation. The serial run used the repository's Chromium fixtures with a test-only launcher.
- `pnpm check:ratchets` passed, including 87,347 of 88,000 host-core lines and 15,124 of 15,129 resident prompt bytes. Browser and screen-code guidance was extracted from the compiled skills crate and the shared section compared byte for byte.
- `cargo fmt --all -- --check`, `node scripts/check-discipline.ts` and `cargo clippy --locked --all-targets -p goat2-contracts -p goat2-host-screen -p goat2-host-kit -p goat2-host-mcp-catalog -p goat2-host-mcp-dispatch -p goat2-host-skills -p goat2-screen-cell -- -D warnings` passed. The generated contracts package passed TypeScript checking.
- `cargo test --locked -p goat2-host-mcp-dispatch --lib screen` passed all 35 selected tests. `pnpm --filter @goat2/contracts-rs typecheck` passed.
- `cargo test --locked -p goat2-host-kit --lib data_folders` passed 48 tests. `cargo test --locked -p goat2-contracts --test generated` passed seven checks again without updating generated files.
- `cargo test --locked -p goat2-contracts --lib screen_relay` passed 12 tests.

NOT RUN: packaged macOS and Windows checks, live signed-in Aside and the ignored catalog benchmark.

## Follow-ups

The CLI needs an authenticated thread and a clear output and error contract. A workspace file URL would need containment for subresources and navigations across engines. Neither ships here. Use a local HTTP server scoped to the build output.
