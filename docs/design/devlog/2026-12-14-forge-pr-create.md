# Open PRs using the thread host

On 2026-12-14 the owner reported connector permission failures. Observed on
`goat/5b4afbc5` at `344f96a0a0f350b6954dc5b09d8d3600bc4ba80a` after fetch,
`crates/goat2-host-mcp-dispatch/src/mcp/extra_dispatch.rs:68-90` routes reads,
links and actions only. The driver exists in
`crates/goat2-host-forge/src/forge/git_actions.rs:125-209`.
GOAT 1 at `916b5ccc1b2`, `packages/source-control-github/src/server/GitHubSourceControlProvider.ts:932-958`,
posts through its resolved provider. Reuse the current pinned driver and avoid
the stacked action's push. See [the design](../forge-pr-create.md).

Observed a clean starting tree and passing disk preflight and frozen pnpm install.
NOT RUN: implementation checks and independent reviews at this design checkpoint.
