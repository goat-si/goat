# 2026-12-10 P3G-PAGING: GitLab oversized list pages

## Goal

A GitLab merge request whose diff, discussion, note or other list page is larger than the helper's
8,000,000-byte glab cap still loads, without dropping items and without unbounded memory. What cannot fit stays
a typed `payload_too_large` refusal.

## Baseline & audit evidence

Base `73fb03a564` (origin/goat2). Read from code at that commit:

- `apps/forge-helper/src/drivers/gitlab.ts`: every glab child runs with `maxOutputBytes <= RAW_LIMIT`
  (8,000,000) and `outputMode: "error"`; a stdout overflow sets `payload_too_large` for the whole read.
- v1 never uses `--paginate`: it reads one `per_page=N&page=P` page per call and derives the next cursor
  from the item count (`packages/v1/source-control-gitlab/src/server/GitLabPullRequestCli.ts`: MR diffs at 30 per
  page, commit diffs, notes, discussions at 100). So one heavy page (30 diff files near GitLab's per-file limit,
  100 commit diff files) failed pr.diff / pr.timeline / pr.detail outright, although smaller pages would fit.
- The GitLab adapter has no `listPullRequests` (registry answers `unavailable`), so the F1 "list" refusal
  in practice hit the per-page reads above, not an MR list.
- Wire framing already pages: pr.diff under the 1 MiB frame (`apps/forge-helper/src/diff-frame.ts`), pr.list and
  pr.search by cursor (`apps/forge-helper/src/server.ts`). The host side (`crates/goat2-host-forge`) maps
  `payload_too_large` and needs no change.

## Change

- `apps/forge-helper/src/drivers/gitlab-paging.ts`: `pagedPath` admits only a plain GET `api` read with one
  `per_page` (2..100) and one `page`; `readSplitPage` re-reads the same item range as aligned sub-pages
  (split by the smallest prime factor, recursing while a sub-page overflows), stops at the first short sub-page,
  and joins within 16 MiB (v1's largest GitLab allowance). One item over the cap, a joined page over budget, or a
  malformed sub-page is refused.
- `apps/forge-helper/src/drivers/gitlab.ts`: the pre-launch proof (binary fingerprint, glab-cli token re-read) is
  one reusable effect run before the original child and before every sub-page child; each sub-page path passes
  `validCommand` (and `literalApiPath` for folder-free reads). Reads v1 capped below RAW_LIMIT are not re-paged.
- Docs: F1 in `docs/parity/forge.md`, gap row P3G-PAGING closed in `docs/structure/90_gaps.md`.

## Proof

Red first: the new adapter tests in `apps/forge-helper/test/v1/gitlab.test.ts` failed on the base (12 MB diff page
gave `payload_too_large`; the single-file case made one call), then passed after the change. Unit tests in
`apps/forge-helper/test/gitlab-paging.test.ts`. Gate results are listed in the pull request.

## Review round 1 (Codex gpt-6.1-terra xhigh on `7e102178d3`): CHANGES

- P1 fixed: empty or whitespace sub-page output was parsed as `[]` and ended the list early; now it is invalid
  (`transport`). Unit test covers a full first half followed by empty output.
- P2 fixed: a sub-page with invalid UTF-8 was joined as replacement characters; now refused. The adapter test
  failed against the round-1 `gitlab.ts` and passes after.
- P2 fixed: sub-page children share one deadline of twice the original read's timeout.
- Docs: F1 names v1's 8 MiB diff page cap and that offsets can shift between requests, as in v1.

NOT RUN: a test of the shared deadline (needs a fake that stalls past v1's diff timeout); live GitLab.

## Review round 2 (same reviewer, `af96565abc`): APPROVE

No P0/P1. P2 fixed forward: the remaining budget is measured after the pre-launch proof, and F1 says the budget
limits each child's timeout (process-slot queueing can add to it) rather than a strict wall-clock bound.
