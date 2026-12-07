# Forge list filters, GH-21 and GH-22

- Base rebased: `e2769af4fadbf86faa89385a31b9f4fdebc2de20`; GH-20: `32ef773ec469ba1d390e8a0a4a93e14d9ed878f3`.
- Source inspected: T3 Code `1516df5c74da`, `packages/source-control-github/src/server/GitHubPullRequestApi.ts:941-983`.
- In progress: helper cursor scope, request validation and GitHub search routing for review, checks and label filters, host and web wiring. Final schema regeneration and browser validation remain outstanding; do not ship this state.
- `node --test test/list-cursor.test.ts` in `apps/forge-helper`: 4 passed after the cursor regression failed before the change.
- Focused fake-transport GitHub qualifier test: 1 passed after enabling the search path. An earlier attempt could not load dependencies; after installation the test failed in the pre-search-path state.
- `scripts/disk-preflight.sh`: passed; `pnpm install --frozen-lockfile`: passed.
- Contract generation: 6 passed after the schema regex change and rebase.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo check -p goat2-host --tests`: passed before the latest contract test/schema edits. Focused web unit tests: 30 passed.
- `cargo fmt --check`: passed after rebase.
- Pending checks: the focused GitHub transport test failed first because the query used `status:failure`, then passed with `status:pending`. Contract generation passed 6 tests and the workspace typecheck passed after this change; browser and host verification remain outstanding.
- Multi-label filter: fake-transport test failed before the change and passed afterward. Up to ten names are sent as separate AND qualifiers; the capability is `pull_request_list_advanced_filters_v2` so a host from the earlier single-label checkpoint is treated as unsupported.
- Truncated labels: a web regression first failed because locally filtering a GitHub result discarded a server match whose label was beyond the summary's 20-label cap. GitHub now reports the advanced fields it applied; helper and host validate the markers against the request, and the screen retains the corresponding filter values with each page. The focused regression passes; non-GitHub pages still filter locally.
- `cd apps/web && pnpm exec vitest run --project unit src/host/fakeHost`: 28 passed, 1 failed in the unchanged hard-coded actions-list test (`fakeHost.pullRequest.test.ts:40`); the baseline includes the pre-existing rerun-check actions. FCI-1208 owns that assertion.
- NOT RUN: Clippy, host tests, full helper and browser tests, screenshots. GH-22 is not started.
