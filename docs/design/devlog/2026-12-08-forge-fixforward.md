# Forge parity fix-forward

Initial baseline `1a31a3aaafe91f29188c1da31a32e0c3db046b17`; rebased on `9670363a95833968952bdd32eeac5ebe9db8d703`. Five landed-slice review findings are handled as separate commits.

## GH-04 plural forms

The Russian browser regression failed first for 2 and 21, then all 18 merge-state browser tests passed with locale-aware cardinal categories. All nine catalogs include the category keys.



## GH-25 cancellation events

The scheduled-event browser regression failed first because cancellation was offered without an explanation. The UI now explains why unsupported events cannot be cancelled and keeps the existing permitted events available; the combined browser suite passed including the two additional permitted-event cases.

## GH-23 fresh hold read

A fake GitHub transport regression first showed the hold read returning clear when a later read contained a full 100-label page. It now refuses an indeterminate hold state; 99 labels still proceed, and 100 refuses without an enqueue mutation.

## GH-05 rerun coverage

The browser omission-note regression and ambiguous-POST helper regression failed first, then passed. The UI counts displayed checks not linked to this repository's GitHub Actions runs and disables re-run when no shown check is eligible; the disabled-control screen test failed first and passed after the fix. The helper now marks an unconfirmed POST unknown and stops rather than issuing later writes. Negative helper cases cover stale head, foreign branch, head repository, run repository or run ID, in-progress and unsupported-event runs, forbidden reads, and invalid UTF-8 without a POST. The invalid UTF-8 and foreign run identity regressions failed before their read guards and passed after them; a real-adapter stale-head case also refuses before an Actions POST.

## GH-18 closing-issue origins

The helper regression first accepted HTTP and foreign-origin URLs. Closing-issue data is now attached only when every URL uses HTTPS on the requested pull request host, including the correct port; the focused three-test suite passed.

## Combined verification

Observed on the rebased branch: helper suite 164 + 196 tests passed; focused browser suites passed 103 tests; fake-host unit gate passed all 29 tests; `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, and `node scripts/check-web-i18n.ts` passed. The first ratchet run caught non-canonical translation ordering; the keys were sorted before the passing run. One earlier helper run hit an unrelated Git fixture timeout; that test passed alone and the full helper suite passed on rerun. A Playwright demo captured `gh-fixforward-controls.png` and the disabled state was visually inspected.

NOT RUN: contract bless and Rust checks (no host or contract changes); live GitHub mutations; independent review of the write and validation paths (no subagents were authorized).

## GH-23 review follow-up

The P1 fake-transport cases failed first for a null node in a full page, `hasNextPage`, and `totalCount` exceeding nodes. The helper now selects raw label-page metadata, requires a complete structurally valid page for both enqueue capability and the fresh hold read, and permits an exactly 100-label page only when completeness is proved. Focused tests also cover null connections, null node arrays, malformed names/colors, and structural corruption. The helper suite passed 164 + 205 tests. `check:v1` still reports the pre-existing GitHubPullRequestApi hash and tsconfig path drift; the changed lift hashes are updated.

NOT RUN: combined final checks for the partial rerun-count follow-up; live GitHub writes; independent review.
