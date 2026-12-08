# Forge quota pause outliving GitHub's quota, linked PR refreshes, and forge quota diagnostics

Lane PRW-QUOTA follow-up, base `origin/goat2` `141a31f5e8` (#4427 landed). Owner report 2026-12-08: GOAT's
forge sat in a rate-limit pause almost continuously from 22:50 UTC (156-879 "forge rate limit reached" lines
per 10 minutes) while the same GitHub account had GraphQL 4948/5000 and core 2849/5000, and
`pull_request.read` failed in 0.26 s with no request (a local pause). A second spender re-read every linked
PR (53 per batch, merged ones included) about every 5 minutes.

## Which credential the host uses

`ForgeHost::resolve_credential_source` (crates/goat2-host-forge/src/forge/host.rs): a credential saved in
Settings > Source control for the origin (a token, or GOAT's GitHub App sign-in) first; else Azure DevOps or
Gitea logins for those hosts; else the CLI path (`GH_TOKEN` / `GITHUB_TOKEN`, else the gh login,
cli_credentials.rs). A GitHub App user token, a Settings token and the gh token of the same person share one
5,000-per-hour budget (GitHub docs, rate limits for the REST API), so the 4948 the gh CLI showed applied to
GOAT too: the pause was local state, not a drained separate pool. Host diagnostics now name the source.

## Why the pause outlived the quota

1. The host mirrors helper pauses for restart recovery (`Inner.pauses`, helper.rs) and `restore_frame` put
   them into every request. The helper's `GitHubQuota.restore` then overwrote both `core` and `graphql`
   with `{limit 1, remaining 0}` until the stored deadline on every request, even after it had observed a
   healthy balance. A reserve on `core` therefore also blocked GraphQL, and `remaining 0` refused even
   interactive reads (their floor is 1): the 0.26 s refusals.
2. The host mirror only extended deadlines (`max`), and the helper reported only active pauses, so a lifted
   pause never left the mirror before its old deadline.
3. A restored reserve sends no request, so no real quota header could ever replace it.

## Change

- Host (helper.rs): stored pauses go into the first request of each helper process per credential only; the
  helper's `pauses` report replaces the host's copy for that credential (an empty array lifts them); a
  cancelled call's late answer drops its pauses instead of failing the frame. The helper's value-free
  `quota` report (core/graphql limit, remaining, reset, restored) is kept per credential.
- Helper: every credentialed answer carries `pauses` (possibly empty) and, for GitHub, `quota`.
  `GitHubQuota` marks a restored reserve; any real observation replaces it (adapted v1 file, manifest
  updated). A background read refused while a restored reserve stands asks GitHub's free `GET /rate_limit`
  (at most once a minute per credential), applies the real balance and reads once more. A limit GitHub
  itself reported still stands until its reset; the 10% reserve is unchanged.
- Linked PRs (linked_refresh.rs, `thread_pull_request`, pr_sync.rs): merged and closed linked PRs are not read
  again; open ones go through the batched fingerprint (now with an `updated` digest of `updatedAt`) and are
  read only when it changed, past the summary cache; only the primary PR's detail is read (before: detail for
  every linked PR); a rate limit keeps cached summaries without a warning per PR.
- Diagnostics: `HostDiagnosticsSnapshot.forgeQuota` lists each credential's provider, origin, account,
  source (`settings` / `github-app` / `cli`), buckets with reset time, and active pauses with their end.

## Verification

Red first (each failed on `141a31f5e8` before the change):

- `a_pause_the_helper_no_longer_reports_is_cleared`: left `Some(..)`, right `None`.
- `a_stored_pause_goes_only_into_the_first_request_of_a_helper_generation`: the second request still carried
  `primary-quota-reserve`.
- `a restored reserve gives way to the real balance GitHub reports`: admit stayed `Failure`.
- `every credentialed answer reports the helper's current pauses and quota`: no `pauses` key.
- `a restored reserve is checked against GitHub's free rate_limit answer before refusing`: refused with no
  request.
- `merged_linked_prs_are_not_read_and_other_open_ones_only_when_their_fingerprint_changes`: merged and
  closed PRs read `(1, 1)`.

Review round 1 (Codex gpt-6.1-terra xhigh): two P1, three P2, all fixed here.

- P1: the linked fingerprint cache was keyed per pull request while each thread keeps its own summary, so a
  merge one thread read could stay hidden from another thread's card and its settlement. It is now keyed per
  thread and pull request (the digests are credential-scoped already); test
  `each_thread_learns_a_merge_even_after_another_thread_read_it`.
- P1: a credential was marked restored before its first request was admitted, so a refused or cancelled
  request could lose the stored pause, and a concurrent request could run without it and clear the host's copy.
  Every request now carries the stored pauses until the helper answers one with its pause report, and the
  helper's restore never replaces a balance it observed on GitHub (so repeated restores are harmless).
- P2: an explicit refresh asks about closed (never merged) linked pull requests too, so a reopen is seen; an
  explicit refresh reads the detail of a merged or closed primary; a first fingerprint is paired with a read
  past the summary cache.

Review round 2: one P1, fixed. The thread's fingerprint was recorded before its caller saved the summary
it read, so a cancelled refresh or a failed save could leave the old copy kept for good. Each entry now keeps
the summary read with its fingerprint; a matching fingerprint keeps a thread's copy only when it equals that
summary, and otherwise hands the stored summary back without a forge read (covered in
`each_thread_learns_a_merge_even_after_another_thread_read_it`). P2 from round 2: an explicit refresh now
reads every open and closed linked PR past the caches; the turn-end refresh in pr_sync stays gated. Left as is:
a merged or closed primary gets no detail read on an ordinary (non-explicit) refresh, by design.
