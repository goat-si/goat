# Forge: pull request search across repositories (lane L5)

## Goal

People on the full-screen Pull requests list and agents through `pull_request.list` can find pull requests across every
GitHub repository the host's account can see (involving me, authored, review requested, assigned; text; repo/org filters),
bounded, paged, rate-limit aware and cached. Design: [forge-cross-repo-search.md](../forge-cross-repo-search.md).

## Baseline & Audit Evidence

- Base `ddb7dce3885` (origin/goat2, 2026-12-07). Benchmark row "Search across repositories": repository-scoped list only.
- Port sources (owner rule 2026-12-07): T3 Code `1516df5c74d` `GitHubPullRequestApi.ts:1007-1036,2134-2185`,
  `GitHubPullRequestProvider.ts:246-336`; GOAT 1 copy vendored at `apps/forge-helper/v1` (hash-locked, not edited).
- Observed 2026-12-07 with read-only `gh api graphql` search counts: repeated `repo:`/`org:` qualifiers are a union
  (4,896 + 32,902 = 37,798; 34,225 + 5,369 = 39,594; 4,896 + 34,225 = 39,121); `involves:@me` with an app installation
  token matched 1.4 M unrelated pull requests, so the viewer login is resolved instead.

## Plan review

terra xhigh (task thr_f8450f9c7f880b6760e7029b62f3882c): four P1s (tie overflow, cursor binding, MCP reach, unverified
query forms), all resolved in the design doc before implementation.

## Changes

Helper `pr.search` (`search-request.ts`, `drivers/github-search.ts`); contracts `PullRequestSearch` frame and types;
host `ForgeService` search read (30 s cache, refresh bypass, invalidated by PR writes on the host), `HelperBackend`
dispatch and answer check; WS/remote/phone routing; MCP `pull_request.list` `scope: "search"` (agent threads only; outside
clients refused); PR screen "All of GitHub" scope.

## Verification (on the branch, this VM)

- `node --test` helper suites: 117 + 120 passed (8 new in `test/v1/github-search.test.ts`, fake HTTP only).
- `pnpm --filter @goat2/forge-helper typecheck`, `apps/web` `tsc --noEmit`: clean.
- `vitest run V1PullRequestsScreen.test.tsx pullRequestSearch.logic.test.ts`: 18 passed (3 new screen tests, 1 logic file).
- `cargo test -p goat2-host --test forge_wiring cross_repository_search`: 1 passed (cache hit, refresh, unbounded refused).
- `cargo test -p goat2-contracts`: passed after regenerating artifacts. `cargo test -p goat2-host-forge`: 301 passed, 1 failed
  under parallel load (`a_rejected_token_and_an_unreachable_host_are_told_apart`, untouched); it passes alone.
- `cargo test -p goat2-host-ports`, `goat2-host-mcp`: passed; new `outside_clients_cannot_search_the_forge_through_pull_request_list`.

## Review

terra xhigh full review (task thr_84f7860f6fd1bce90206b8772d1ca7b6) on 3b9d05000dd: APPROVE, no P0/P1. P2s fixed on the
branch: a partial state union in MCP search is refused instead of widened to all; search rows carry their own repository
label and skip the project filter; the truncated notice follows the search page. Not taken: T3 stack badges in search
(github.com only, a separate batched read here) and GOAT 1 list filters (draft/review/checks/labels) in search.

## Final gate (rebased on origin/goat2, this VM)

- `cargo fmt --check`; `cargo test -p goat2-contracts` (generated artifacts current); `cargo clippy -p goat2-contracts -p
  goat2-host-forge -p goat2-host-ports -p goat2-host-core -p goat2-host-mcp -p goat2-host-peer -p goat2-host-ws -p goat2-host
  --all-targets -D warnings`: clean.
- `RUST_TEST_THREADS=2 cargo test -p goat2-host-forge -p goat2-host-ports -p goat2-host-mcp`: no failures;
  `goat2-host-core` search tests 4 passed; `forge_wiring` 64 passed; `mcp_client_tokens` 12 passed.
- Rust/TS scope hash parity: one golden vector checked in `helper_pr_search.rs` and `github-search.test.ts`.
- `pnpm check:ratchets`: pass. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Web: `tsc --noEmit` clean; vitest 18 passed; Chromium browser tests 2 passed (screenshots taken there, attached to the PR).
- NOT RUN: `cargo test --workspace`, the macOS post-merge run, Windows check, live GitHub search through the app (tests use
  fake transports only; the qualifier semantics were checked with read-only `gh api graphql` counts).

## Open

- Batching the Workspace list through search (T3 `readTogether`); hosts other than GitHub/GHES; saved searches.
