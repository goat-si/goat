# GitHub comment deletion

## Goal
Allow authors to delete GitHub pull request comments with explicit confirmation and PR-scoped authorization.

## Baseline and audit
Baseline `dea308cda07115228b662e6b3319f64496c2c32a`. The GitHub provider's `GitHubPullRequestApi.ts` checks comment IDs against `PullRequestSubject` before editing. The vendored mutation documents contain neither deletion operation.

## Decisions
Use appended comment-update kinds and an optional capability so older hosts reject the new kinds and hide the control. Before one mutation, the pinned GitHub GraphQL client reuses the v1 subject-of-PR check, then checks the comment type, PR node ID and authenticated author's login. Fresh host capability and viewer permissions gate every write. The timeline requires a separate confirmation click.

## Active branch
`goat2_forge_gh09_delete_comment`, based on `dea308cda07115228b662e6b3319f64496c2c32a`.

## Verification
The helper delete test failed before implementation because its module was missing; the request parser test failed on the previously unsupported deletion kind. Both pass after implementation. The transport test uses a fake GitHub HTTP client and covers the public and enterprise GraphQL URLs. The host handler test failed before the contract change with an invalid request and then passed. The screen test failed before the UI change waiting for Delete, then passed with explicit confirmation.

Observed: `cargo test -p goat2-host-forge` passed 322 tests; `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated` passed 6; `cargo clippy -p goat2-host-forge -p goat2-contracts --all-targets -- -D warnings` passed; `cargo fmt --check` passed; `pnpm check:ratchets` passed; focused helper tests passed (17 plus one fake-transport test); browser suite passed 11 tests. Demo Playwright screenshot passed, with ResizeObserver warnings in the browser log.

`pnpm -r typecheck` passed. Screenshot: `gh09-delete-confirm.png` in the forge parity scratch output. No external source code was copied and no new provenance row was required.

`cargo test -p goat2-contracts` passed; the dev target contains zero `.dSYM` bundles.

## Review fix
Review found that the `pullRequest` selections on issue comments and review comments have
incompatible nullability. The helper now aliases them separately and reads only the alias for
the requested comment kind. A new `graphql` dev dependency validates the generated subject,
scope, and mutation documents against `packages/v1/source-control-github/schema/github.graphql`.
The schema test failed first with the field-conflict error and passed after the fix; the focused
scope tests cover both aliases and reject the wrong alias.

## Integration base update
Merged `origin/goat2` at `b2456a140dbf795bd76be19c178782620aff1e30` without rebasing.
The nine delete strings moved into the new per-language `pullRequestPanel.json` catalogs;
the demo host combines comment deletion with the landed viewed-files capability. The timeline
uses a translation bridge and its adapted v1 hash was updated. A demo-host test checks that
both capabilities and viewed-file reads remain available together. The initial ratchet run
identified unsorted catalogs; canonical sorting fixed it.

While the integration checks ran, `origin/goat2` advanced to
`c97010b68d1e561be9e1d0d6269843cf23f4da40`; that tip was merged as a second merge without
rewriting history. Focused GitHub and Azure DevOps helper checks cover the combined base.
The integration line advanced again to `a0578f259286a0fbae35e77e1156ae8d457e6805`;
that tip was merged as well before the final checks.
The integration tip subsequently advanced to `999b1986ac63c8ab3b6ae7eeade42b67607bc2db`
(shared client and mobile changes), which was merged without conflicts.

NOT RUN: a mutation against a live GitHub repository. GH-10 is a separate stacked change.
