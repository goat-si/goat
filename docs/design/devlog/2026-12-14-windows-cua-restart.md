# Windows computer use restart and bound reads

Base `3d207004354c61500655ca3f7f38ad836afaf75c`. Scope is `crates/goat2-host-cua/src/cua/`.

## Plan and audit

- #4090 described GOAT 1 helper verification. GOAT 2 checks permissions via MCP stdio and normally starts an embedded daemon for app calls. Test Windows initialization EOF recovery inside the original deadline, stop confirmation, permanent failure and the first pipe connection after restart. Preserve the pin and all grant and job checks.
- #5972. The pinned Windows archive matched `pin.rs`. Its `describe get_window_state` includes max_elements but omits screenshot_fit, screenshot_format and screenshot_quality. Keep the first request and retry only a rejected capture with those options removed.
- #5973. Retire stale references on unsupported tree reads, keep trusted geometry, deliver static guidance through the public error mapper. No implicit capture or wire change.
- Check fake driver and native Windows paths, crate tests, fmt, Clippy, ratchets, layers and discipline. Independent Astra and Grok reviews before delivery. No merge.

## Implementation and proof

- GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510`, `apps/desktop/src/cua/verificationRestart.ts:142-160`, bounded restart after a confirmed stop. `apps/server/src/screenCode/DesktopObserveLatency.ts:519-557` retires failed reads.
- `42e79caad98dd2e24e4a028339153bbccc1adcd2` added a single direct Windows MCP initialize EOF retry after job exit, readiness cache recovery, scoped screenshot compatibility and static tree guidance. The existing embedded metadata loop already retries unavailable endpoints. No post-delivery transport retry was added.
- `066422ac60637d18af4a5179567c7327520faf34` addressed the Astra review findings on echoed IDs and possible-commit markers. A manifest rejection uses the admission message, never a screenshot suggestion. #5977 overlaps the same read path and should be reconciled before landing.
- Native Windows RED runs reproduced one startup instead of two, cached failure, invalid screenshot options, missing unsupported guidance, echoed IDs misreported as a missing target, possible-commit replay and generic manifest denial. GREEN `cargo test -p goat2-host-cua --lib -- resilience windows_restart` passed 8/8.
- Temporary integration harness `cargo test -p goat2-host-cua --lib local_live` passed 2/2 using .13. Three permission checks, daemon starts, calls and confirmed job shutdowns passed. At 150% scale an isolated Electron 45 window produced invalid_arguments, then an image with bounds after downgrade and a valid UIA tree. The harness and scratch app were removed.
- Windows `cargo test -p goat2-host-cua` had 715 passed, 3 failed, 8 ignored. Unchanged Unix absolute paths in `desktop/guards/open_file.rs:636,742` and `desktop/launch.rs:888` fail on Windows. These guards are outside this lane.
- `cargo clippy -p goat2-host-cua --all-targets -- -D warnings` passed. `cargo fmt --check` hit Windows error 206, then passed in batches of up to eight packages across all 65 crates, with a final crate check. `pnpm check:ratchets`, `py -3 scripts/check-layers.py --manifests` and `node scripts/check-discipline.ts origin/goat2 HEAD` passed using Node 22 type stripping. Zero dSYM bundles, zero host-core changes.
- NOT RUN: original GOAT 1 Nightly, packaged client workflow, live .14 (release unavailable), Linux runtime. The unsupported tree and modern first-call success are scripted cases.
