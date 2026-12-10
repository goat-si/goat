# Forge-to-Rust Track B Step 3: native GitLab provider (2026-12-11)

Branch `goat/ee67b9f6` from `origin/goat2` @ `e47d2d89f2` (includes #5131's native seam). Class C4
(native transport for a credentialed provider and a spawned CLI). No wire schema, public contract or
default change: the helper stays the default until `GOAT2_FORGE_NATIVE` names `gitlab` or `all`.

## Goal

Answer every forge call the helper's GitLab driver answered (`apps/forge-helper/src/drivers/gitlab.ts`
over `packages/v1/source-control-gitlab`) from Rust, with the same JSON, refusals and error codes, over
GitLab's REST (`/api/v4`) and GraphQL (`/api/graphql`) APIs through `ForgeHttpClient` instead of glab.

## Research: the helper's GitLab surface

From `drivers/gitlab.ts`, `drivers/registry.ts`, `server.ts` and `pr-writes.ts`:

| RPC | helper GitLab driver | native |
|---|---|---|
| `pr.get`, `pr.detail` | v1 `getChangeRequestSummary` / `getChangeRequest` | `detail.rs`, `checks.rs` |
| `pr.checkout_info` | `drivers/pr-reads.ts` over `getChangeRequest` | `capabilities.rs` |
| `pr.timeline` | `getChangeRequestActivity` + `prReaders.timeline` | `timeline*.rs` |
| `pr.diff`, `pr.diff_file_contents` | `getMergeRequestDiff(FileContents)`, `diff-frame.ts` | `diff.rs`, `diff_frame.rs`, `contents*.rs` |
| `forge.providers` | GitLab's status entry | `status.rs` (GitLab entry only, see below) |
| `credential.gitlab_cli` | glab login (`glab auth token` + account check) | `cli_auth.rs` (`cli_credential_source`) |
| `pr.capabilities`, `pr.merge_hold` | yes | `capabilities.rs`, `capabilities_markdown.rs` |
| `pr.run_action`: merge (merge/squash/rebase, pinned sha), enable/disable auto-merge, ready, draft, close, reopen, update-branch, revert | yes; other actions refused | `actions.rs` |
| `pr.update`, `pr.label_candidates`, `pr.set_labels` | yes | `actions.rs`, `labels.rs` |
| `pr.comment`, `pr.update_comment`, `pr.reply_thread`, `pr.set_thread_resolution` | yes | `comments.rs` |
| `pr.set_reaction`, `pr.submit_review`, `pr.reviewer_candidates`, `pr.request_reviewers` | yes | `reactions.rs`, `review*.rs`, `reviewers.rs` |
| `pr.routing_identity`, `pr.base_candidates`, assignees, milestones, `pr.watch_fingerprints`, `issue.*` | refused (`unavailable`; `issue.create/comment/update/state` `bad_request`) | same codes (`write_input.rs`) |
| `pr.set_file_viewed` | refused inside the mutation path (`result_unknown`) | same (`Transport`) |
| `pr.list`, `pr.search`, `pr.activity`, `pr.check_log`, `pr.workflow_runs`, `pr.deployments`, `pr.viewed_files`, `issue.get/comments/search`, `repository.parent`, `quota.spend` | refused (`unavailable`) | trait defaults (`Unavailable`) |

v1 has more GitLab code (merge request lists, reference search, file revisions, watch fingerprints)
that no helper RPC reaches; templates and merge request creation run in the host's `git_actions`, not
the helper. Porting unreachable code would leave built-but-unwired paths, so it stays out.

## Decisions

- `crates/goat2-host-forge/src/forge/native/providers/gitlab/` replaces `providers/gitlab.rs`
  (`mod gitlab;` resolves either, so `providers.rs` is unchanged). Shared-file edits: `NativeContext`
  gains `credential_context` (`router.rs`, 3 lines) and `forge/host.rs` passes the data folder (4 lines);
  `helper::decode_pr_read` is `pub(in crate::forge)` so native answers pass the same host validation.
- Differential parity: `tests/fixtures/forge-contract/gitlab/recorder/record.ts` runs the real helper
  server (`createServer` + registry + `makeGitLabAdapter`) against a scenario-driven fake glab and a
  mocked `fetch`, and writes the helper's wire answer plus every upstream exchange (180 fixtures).
  `testkit.rs` replays them order-independently (the helper ran glab children concurrently);
  `optional: true` marks reads the helper may abandon after a sibling failed.
- Each native answer passes the host's own helper-answer checks (`validate_summary`,
  `validate_detail`, `validate_providers`, `decode_pr_read`), and the helper server's write checks
  (`parseWriteRequest`, `isWriteResult`, `containsCredential`) are ported in `write_input.rs`.
- Error taxonomy (`api.rs` `GlError::into_forge`), as the recordings show: glab prints an API failure
  as `glab: <message> (HTTP <status>)`, which v1 classifies as a plain command failure, so any HTTP
  failure (401 and 404 included) or decode failure is `transport`; a 429, an exhausted 403 or a message
  naming a rate limit (`process.ts` wording) is `rate_limited`; an oversized answer is
  `payload_too_large`. Helper `bad_request` reaches the host as `Transport`; any failure of a
  mutation method is `result_unknown` (`Transport`) except `write_precondition`.
- Checkout binding (`checkout.rs`), as `gitlab.ts` `call`: a call from the host's credential context
  folder is folder-free (reads only; writes and capability checks `unavailable`); any other folder
  must be a checkout whose every fetch remote is the requested project on the requested host. Like
  the helper, which re-read the remotes before each glab child, it is re-proved before every request.
- Credential fence: checked when the call starts and again right before every HTTP request (reads
  are not retried, as glab never retried them), including the status `GET user`. The fence API takes
  a synchronous callback while HTTP is asynchronous, so the last check precedes the request with no
  await in between; the helper's fence likewise covered its frame write, not glab's own request.
- No `QuotaGuard`: self-managed GitLab sends no `RateLimit-*` headers unless rate limits are on, and
  the guard fails closed without them. Rate limits stay reactive, as in the helper.
- glab is used only to read its stored token (`glab auth token`, scrubbed environment, spawn guard,
  no console window, 5 s, 16 KiB); the account is checked with `GET /api/v4/user` through
  `ForgeHttpClient`, which never follows redirects, so the helper's glab redirect probe has nothing
  left to prove. The `glab-cli:` fingerprint binds binary path, version, digest, host and token.
- A revert dropped after it created its branch deletes the branch from a guard (v1 `onError`).

## Known gaps (for the seam owner, Step 6)

- `forge.providers` routes by the credential's provider. The helper answered all seven providers'
  statuses; a native GitLab backend answers only GitLab's entry, so with `GOAT2_FORGE_NATIVE=gitlab` and
  a GitLab default credential the provider list shows GitLab alone. The router should merge the native
  entry into the helper's list.
- The replay matches requests in any order; dependent writes are ordered by construction in the code
  (each awaits the previous answer) and by `backend_tests` for the draft and revert paths.

## Verification

See the PR description for the command receipts. Mutation (red) checks, each restored afterwards:
removing the per-request fence fails `invalidation_between_requests_stops_the_next_one`; removing the
checkout binding fails `the_checkout_binding_refuses_before_any_request`; disarming the revert guard
fails `a_cancelled_revert_removes_its_branch`; dropping the `..` refusal fails
`a_mutation_path_with_dot_dot_is_refused_before_sending`; checking the binding only at the start
fails `a_remote_changed_mid_call_stops_the_next_request`.

## Review (Codex gpt-6.1-terra, high)

Plan/core audit: FAIL with one P1 (fence only at admission) and P2s; fixed (per-request fence, segment
path refusal, rate-limit text, key screening, optional exchanges, 401 as recorded). Final review round 1:
FAIL with two P1s (fence on every attempt; the helper's checkout and folder-free write refusals) and
P2s; P1s and the revert/`..` P2s fixed with red-checked tests.
Final review round 2: the round-1 P1s fixed; one new P1 (the checkout binding was proved once per
operation, the helper re-proved it per glab child), fixed with a red-checked test. The reviewer did not
treat the remaining gap between the synchronous fence check and the asynchronous send as a P1 (the
helper's fence also covered only its frame write). Open P2s: provider-list merge at the router, replay
order-independence. Per the two-round rule there is no third round.
