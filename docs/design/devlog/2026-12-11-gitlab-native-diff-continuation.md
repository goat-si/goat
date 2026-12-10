# GitLab native diff continuation

Base: `092aa376f21a6dd7f7948e4b9620966ccc57c0c9`.

Plan: port `apps/forge-helper/src/diff-frame.ts` framing and scoped resume, match contents paths through the generated patch using `packages/v1/source-control-core/src/server/diffFileRevisions.ts`, and stabilize concurrent-error fixture replay. Preserve all `GlError::Forge` values.

Audit: among `contents-*` scenarios with two raw-file requests, only `contents-binary` has an error that can cancel its sibling. Marked its sibling optional and recorded twice; both outputs had SHA-256 `fa7a00e3f38b9197c43aa62755ddca3ddc6215117b7d96b0aeadcb32f04804f5`.


Check: `cargo fmt --check` and `cargo clippy -p goat2-host-forge --all-targets -- -D warnings` passed. All 25 diff/contents scenarios were recorded twice with identical SHA-256 hashes. `cargo test -p goat2-host-forge native::providers::gitlab::diff_tests::diff_and_contents_contracts` passed five consecutive runs; frame and path unit tests passed in the GitLab test run.

`cargo test -p goat2-host-forge native::providers::gitlab`: 29 passed, three failed: `diff_tests::scoped_commits_need_timeline` (timeline stub), `backend_tests::an_invalidated_fence_sends_nothing` (Unavailable rather than Invalidated), and `backend_tests::a_summary_read_through_forge_service_matches_the_helper` (Unavailable). These are integration work outside the lane's owned files.

NOT RUN: red-first reproduction on the base; cross-platform, host-wide and workspace gates. The two commit-scoped fixtures require the timeline lane before they can pass.
