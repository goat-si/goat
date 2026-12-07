# Forge list filters, GH-21 and GH-22

- Base inspected: `350c90e2fd249f66b91e80411d05fa74cdc5e0d2`; GH-20: `32ef773ec469ba1d390e8a0a4a93e14d9ed878f3`.
- Source inspected: T3 Code `1516df5c74da`, `packages/source-control-github/src/server/GitHubPullRequestApi.ts:941-983`.
- In progress: helper cursor scope, request validation and GitHub search routing for review, checks and label filters, host and web wiring. Final schema regeneration and browser validation remain outstanding; do not ship this state.
- `node --test test/list-cursor.test.ts` in `apps/forge-helper`: 4 passed after the cursor regression failed before the change.
- Focused fake-transport GitHub qualifier test: 1 passed after enabling the search path. An earlier attempt could not load dependencies; after installation the test failed in the pre-search-path state.
- `scripts/disk-preflight.sh`: passed; `pnpm install --frozen-lockfile`: passed.
- Contract generation: 6 passed before the final schema regex change; regeneration is still needed.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `cargo check -p goat2-host --tests`: passed before the latest contract test/schema edits. Focused web unit tests: 30 passed.
- NOT RUN: current-schema contract generation, formatting check, Clippy, host tests, full helper and browser tests, screenshots. GH-22 is not started.
