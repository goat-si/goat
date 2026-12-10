# Forge-to-Rust Track B Step 3: native GitLab provider (2026-12-11)

Branch `goat/ee67b9f6` from `origin/goat2` @ `e47d2d89f2` (includes #5131's native seam). Class C3/C4
(native transport for a credentialed provider; no wire schema, public contract or default change:
the helper stays the default until `GOAT2_FORGE_NATIVE` names `gitlab` or `all`).

## Goal

Answer every forge call the helper's GitLab driver answered (`apps/forge-helper/src/drivers/gitlab.ts`
over `packages/v1/source-control-gitlab`) from Rust, with the same JSON, refusals and error codes, over
GitLab's REST (`/api/v4`) and GraphQL (`/api/graphql`) APIs through `ForgeHttpClient` instead of glab.

## Research

The helper's GitLab surface (`drivers/gitlab.ts` adapter, `registry.ts`, `server.ts`):

| RPC | helper GitLab driver |
|---|---|
| `pr.get`, `pr.detail` | yes (v1 `getChangeRequestSummary` / `getChangeRequest`) |
| `pr.checkout_info`, `pr.timeline`, `pr.diff`, `pr.diff_file_contents` | yes (`drivers/pr-reads.ts`) |
| `forge.providers` | GitLab's status entry (glab presence, version, `GET user`) |
| `credential.gitlab_cli` | glab login (`glab auth token` + account check) |
| `pr.capabilities`, `pr.merge_hold`, `pr.run_action` (merge, auto-merge on/off, ready, draft, close, reopen, update-branch, revert), `pr.update`, `pr.comment`, `pr.update_comment`, `pr.submit_review`, `pr.reply_thread`, `pr.set_thread_resolution`, `pr.set_reaction`, `pr.reviewer_candidates`, `pr.request_reviewers`, `pr.label_candidates`, `pr.set_labels` | yes |
| `pr.routing_identity`, `pr.base_candidates`, `pr.set_file_viewed`, assignees, milestones, `pr.watch_fingerprints`, `issue.*` | refused (`unavailable`, or `result_unknown` for the mutation `pr.set_file_viewed`) |
| `pr.list`, `pr.search`, `pr.activity`, `pr.check_log`, `pr.workflow_runs`, `pr.deployments`, `pr.viewed_files`, `issue.get/comments/search`, `repository.parent`, `quota.spend` | refused (`unavailable`) |

v1 has more GitLab code (merge request lists, reference search, file revisions, watch fingerprints)
that no helper RPC reaches; templates and merge request creation run in the host's `git_actions`, not
the helper. Porting unreachable code would leave built-but-unwired paths, so it stays out.

## Decisions

- Module `crates/goat2-host-forge/src/forge/native/providers/gitlab/` replaces `providers/gitlab.rs`
  (`mod gitlab;` resolves either, so `providers.rs` and `router.rs` are unchanged). Lead-owned core:
  `mod.rs` (dispatch, admission, outcome rules), `api.rs` (transport, P3G re-paging, error taxonomy),
  `model.rs` (Effect-Schema-like decoders, v1 merge request), `mapping.rs` (helper DTOs),
  `reads.rs`, `write_input.rs` (helper write parse and result checks), `testkit.rs`.
- Parity is differential: `tests/fixtures/forge-contract/gitlab/recorder/record.ts` runs the real helper
  server (`createServer` + registry + `makeGitLabAdapter`) against a scenario-driven fake glab and a
  mocked `fetch`, and writes the helper's answer plus every upstream exchange. `testkit.rs` replays
  them order-independently (the helper ran glab children concurrently) and compares JSON.
- Each native answer passes the host's own helper-answer validation (`validate_summary`,
  `validate_detail`, `validate_providers`, `helper::decode_pr_read`, now `pub(in crate::forge)`).
- Error taxonomy (`api.rs` `GlError::into_forge`), as the helper produced it and the recordings show:
  glab prints an API failure as `glab: <message> (HTTP <status>)`, which v1 classifies as a plain
  command failure, so any HTTP failure (401 and 404 included) or decode failure is `transport`; a
  message naming a rate limit (process.ts wording) is `rate_limited` whatever the status, 429 or an exhausted 403 `rate_limited`, an oversized
  answer `payload_too_large`; helper `bad_request` reaches the host as `Transport`, and any failure
  of a mutation method is `result_unknown` (`Transport`) except `write_precondition`.
- No `QuotaGuard`: self-managed GitLab sends no `RateLimit-*` headers unless rate limits are on, and
  the guard fails closed without them. Rate limits stay reactive, as in the helper.
- glab is used only to read its stored token (`glab auth token`); the account is checked with
  `GET /api/v4/user` through `ForgeHttpClient`, which never follows redirects, so the helper's glab
  redirect probe has nothing left to prove.
- The cwd remote check the helper did before each glab child (glab chose its project and
  configuration from the folder) has no counterpart: the native transport is bound to the admitted
  origin and the requested project path.

## Known seam gap (router, not this provider)

`forge.providers` routes by the credential's provider. The helper answered all seven providers'
statuses; a native GitLab backend can answer only GitLab's entry, so with `GOAT2_FORGE_NATIVE=gitlab`
and a GitLab default credential the provider list shows GitLab alone. The router (shared seam) should
merge the native entry into the helper's list; left for the seam owner (Step 6).

## W4 action and label continuation

Base `092aa376f21a6dd7f7948e4b9620966ccc57c0c9`. The helper's `validCommand` rejects the
preliminary rebase for `mergeMethod: rebase`, so the native action returns the same failure without
sending a request. `gitLabMergeRequestJson.ts` `decodeCommitsJson` skips invalid and undated commit
entries before the revert counts them; the native revert now does the same. Label reads and revert
cleanup preserve `GlError::Forge` refusals, including an invalidated credential fence.

The added `action-*` scenarios record draft variants, pinned merges, rebase refusal, unsupported
actions and revert failures. `action-revert-sole-valid` and `action-merge-rebase` failed replay before
the fixes. `cargo test -p goat2-host-forge native::providers::gitlab::actions` passed 3 tests after
the fixes; the earlier full GitLab run also identified unrelated failures in
`backend_tests::an_invalidated_fence_sends_nothing`,
`backend_tests::a_summary_read_through_forge_service_matches_the_helper`, and
`diff_tests::scoped_commits_need_timeline`.

Verification: `cargo fmt --check` and `cargo clippy -p goat2-host-forge --all-targets -- -D warnings` passed. Five runs of `cargo test -p goat2-host-forge native::providers::gitlab::actions` passed (3 tests each). Two recorder runs produced 59 byte-identical fixtures (SHA-256 comparison). Full GitLab suite: 28 passed, 3 failed as listed above.

NOT RUN: full host and workspace checks; this continuation is scoped to the GitLab action and label lane.

## W1 summary, detail and capabilities (2026-12-11)

Baseline `092aa376f21a6dd7f7948e4b9620966ccc57c0c9`. W1 ports the helper's
`getChangeRequestSummary`, `getChangeRequest`, capability and hold paths into
`crates/goat2-host-forge/src/forge/native/providers/gitlab/`. The plan is to reproduce
concurrent stats, state and permissions reads, bind pipeline IDs to the admitted project,
and check Markdown HOLD decisions against the TypeScript parser.

Observed on the W1 working tree: `cargo fmt --check` and `cargo clippy -p goat2-host-forge
--all-targets -- -D warnings` exited 0. `cargo test -p goat2-host-forge
native::providers::gitlab` ran 32 tests: 31 passed, and
`diff_tests::scoped_commits_need_timeline` failed because the separate timeline lane returns
`Unavailable`. The W1 fixture replay and 66 Markdown HOLD comparisons passed, as did the
summary service and invalidation fence tests. All 20 new fixtures were recorded twice with
matching SHA-256 hashes.

NOT RUN: full host tests, workspace check and cross-platform validation; integration owner
runs them after the other lanes are combined.
