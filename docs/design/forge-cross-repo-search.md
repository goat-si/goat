# Forge: pull request search across repositories (L5)

Status: design, 2026-12-07. Lane L5 (`goat2_forge_cross_repo_search`), base `ddb7dce3885`.
Benchmark row: [forge-benchmark.md](./forge-benchmark.md) "List / Search across repositories".

## Goal

A person on the full-screen Pull requests list, or an agent through `pull_request.list`, can find pull
requests across every GitHub repository they can see, not only the repositories of the workspace's
projects: "everything that involves me", "waiting for my review", "mine", "assigned to me", narrowed by
free text and by repositories or organizations. Results page with a stable cursor, never ask GitHub for
more than one bounded page per call, honour GitHub's rate limits, and repeat reads within half a minute
come from a credential-scoped cache.

## Port sources (owner rule 2026-12-07: port, do not re-derive)

| What | Source (pinned) | Treatment |
|---|---|---|
| Search query builder (`is:pr`, state, involvement, quoted phrase, `updated:<=` cursor, `sort:updated-desc`, `repo:` list) | T3 Code `packages/source-control-github/src/server/GitHubPullRequestApi.ts:1007-1036` @ `1516df5c74d` (same code as GOAT 1 `gitHubPullRequestSearch.ts:99-121`, vendored at `apps/forge-helper/v1` pin `25cd07b7`) | adapted: adds `involves:@me`, `assignee:@me`, `org:` and explicit `(a OR b)` scope groups |
| Search pagination (`updatedBefore` + `seenAt[{repository, number}]`, read past the seen rows, short-page stop) | T3 `GitHubPullRequestApi.ts:2134-2185` | adapted into `apps/forge-helper/src/drivers/github-search.ts` |
| Search coverage (an unindexed or renamed repository answers with silence; one cached probe per silent repository, 1 h TTL, 4 at a time) | T3 `GitHubPullRequestProvider.ts:246-336` | adapted: plain Map keyed by credential fingerprint + host + repository |
| Error classification (`rate-limited` with `retryAt`, `forbidden`, `unauthenticated`) | T3 / GOAT 1 `GitHubPullRequestProvider.ts` `gitHubProviderFailure` | copied |
| Row decoding, page collector, GraphQL `PullRequestSearch` document | vendored GOAT 1 (`gitHubPullRequestJson.ts` `LenientPullRequestSearch`, `toPullRequestRows`, `pageRows`; `gitHubPullRequestPageCollector.ts`) | imported unchanged (vendored files are hash-locked by `apps/forge-helper/scripts/check-v1.ts`) |

T3 and GOAT 1 use this search only over the workspace's own repositories (`listChangeRequestsAcross`,
T3 `apps/server/src/pullRequest/PullRequestService.ts:1859-1950`). L5 keeps their query, cursor and
coverage semantics and widens the scope to viewer-relative and organization searches. Batching the
workspace list itself through search (T3's `readTogether`) is a follow-up, recorded under "Not in this slice".

## Query

Built by `crossRepositorySearchQuery` in `github-search.ts`; every user value is validated or quoted, so
no input can add a qualifier:

```text
is:pr [is:open | is:closed is:unmerged | is:merged] [involves:<viewer> | author:<viewer> | review-requested:<viewer> | assignee:<viewer>]
["free text phrase"] [updated:<=<cursor.updatedBefore>] sort:updated-desc [repo:a/b repo:c/d ...] [org:x org:y ...]
```

- `relation`: `all` | `involved` | `authored` | `review-requested` | `assigned`. `<viewer>` is the login of the pinned
  credential, read with the vendored `getViewer` (cached 10 min per credential, as T3/GOAT 1 do). `@me` is not used: checked
  2026-12-07 with an app installation token, `involves:@me` matched 1.4 M unrelated pull requests.
- **Bounded**: `relation = all` requires at least one repository or organization; GitHub-wide "every PR" is refused
  (`bad_request`).
- `repositories`: 1-25 `owner/name` (T3 `SEARCH_REPOSITORY` regex). `organizations`: 1-10 logins
  (`^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})# Forge: pull request search across repositories (L5)

Status: design, 2026-12-07. Lane L5 (`goat2_forge_cross_repo_search`), base `ddb7dce3885`.
Benchmark row: [forge-benchmark.md](./forge-benchmark.md) "List / Search across repositories".

## Goal

A person on the full-screen Pull requests list, or an agent through `pull_request.list`, can find pull
requests across every GitHub repository they can see, not only the repositories of the workspace's
projects: "everything that involves me", "waiting for my review", "mine", "assigned to me", narrowed by
free text and by repositories or organizations. Results page with a stable cursor, never ask GitHub for
more than one bounded page per call, honour GitHub's rate limits, and repeat reads within half a minute
come from a credential-scoped cache.

## Port sources (owner rule 2026-12-07: port, do not re-derive)

| What | Source (pinned) | Treatment |
|---|---|---|
| Search query builder (`is:pr`, state, involvement, quoted phrase, `updated:<=` cursor, `sort:updated-desc`, `repo:` list) | T3 Code `packages/source-control-github/src/server/GitHubPullRequestApi.ts:1007-1036` @ `1516df5c74d` (same code as GOAT 1 `gitHubPullRequestSearch.ts:99-121`, vendored at `apps/forge-helper/v1` pin `25cd07b7`) | adapted: adds `involves:@me`, `assignee:@me`, `org:` and explicit `(a OR b)` scope groups |
| Search pagination (`updatedBefore` + `seenAt[{repository, number}]`, read past the seen rows, short-page stop) | T3 `GitHubPullRequestApi.ts:2134-2185` | adapted into `apps/forge-helper/src/drivers/github-search.ts` |
| Search coverage (an unindexed or renamed repository answers with silence; one cached probe per silent repository, 1 h TTL, 4 at a time) | T3 `GitHubPullRequestProvider.ts:246-336` | adapted: plain Map keyed by credential fingerprint + host + repository |
| Error classification (`rate-limited` with `retryAt`, `forbidden`, `unauthenticated`) | T3 / GOAT 1 `GitHubPullRequestProvider.ts` `gitHubProviderFailure` | copied |
| Row decoding, page collector, GraphQL `PullRequestSearch` document | vendored GOAT 1 (`gitHubPullRequestJson.ts` `LenientPullRequestSearch`, `toPullRequestRows`, `pageRows`; `gitHubPullRequestPageCollector.ts`) | imported unchanged (vendored files are hash-locked by `apps/forge-helper/scripts/check-v1.ts`) |

T3 and GOAT 1 use this search only over the workspace's own repositories (`listChangeRequestsAcross`,
T3 `apps/server/src/pullRequest/PullRequestService.ts:1859-1950`). L5 keeps their query, cursor and
coverage semantics and widens the scope to viewer-relative and organization searches. Batching the
workspace list itself through search (T3's `readTogether`) is a follow-up, recorded under "Not in this slice".

## Query

Built by `crossRepositorySearchQuery` in `github-search.ts`; every user value is validated or quoted, so
no input can add a qualifier:

```text
is:pr [is:open | is:closed is:unmerged | is:merged] [involves:<viewer> | author:<viewer> | review-requested:<viewer> | assignee:<viewer>]
["free text phrase"] [updated:<=<cursor.updatedBefore>] sort:updated-desc [repo:a/b repo:c/d ...] [org:x org:y ...]
```

- `relation`: `all` | `involved` | `authored` | `review-requested` | `assigned`. `<viewer>` is the login of the pinned
  credential, read with the vendored `getViewer` (cached 10 min per credential, as T3/GOAT 1 do). `@me` is not used: checked
  2026-12-07 with an app installation token, `involves:@me` matched 1.4 M unrelated pull requests.
- **Bounded**: `relation = all` requires at least one repository or organization; GitHub-wide "every PR" is refused
  (`bad_request`).
- `repositories`: 1-25 `owner/name` (T3 `SEARCH_REPOSITORY` regex). `organizations`: 1-10 logins
). Repeated `repo:`/`org:` qualifiers are a union (T3/GOAT 1 form). Checked
  2026-12-07 with read-only `gh api graphql` search counts: `repo:cli/cli` 4,896 + `repo:pingdotgg/t3code` 32,902 = both
  37,798; `org:pingdotgg` 34,225 + `org:cli` 5,369 = both 39,594; `repo:cli/cli org:pingdotgg` 39,121 = 4,896 + 34,225. So
  repositories and organizations together mean "in any of these repositories or organizations".
- `query`: free text, trimmed, 1-200 chars, sent as one quoted phrase (T3 `searchPhrase`).
- `state`: `open` | `closed` | `merged` | `all` (contracts `PullRequestListState`).

## Helper RPC `pr.search`

Params (closed, every key validated in `validation.ts`, same credential and `pauses` handling as `pr.list`):

```ts
{ cwd, host, scopeId, relation, state, repositories?: string[], organizations?: string[], query?: string,
  limit: 1..50, cursor?: PullRequestSearchCursor, credential, pauses? }
PullRequestSearchCursor = { updatedBefore: RFC3339, seenAt: {repository, number}[] (<=128), scopeHash: hex64 }
```

Result (checked by the server before it leaves the helper, and again by the Rust host):

```ts
{ scopeId, host, query /* the GitHub q string actually sent, for agents */, items: PullRequestSummary[] (<= limit,
  item.host === host, any valid owner/name), truncated: boolean, unresolved?: string[] /* requested repositories search
  says nothing about */, nextCursor?: PullRequestSearchCursor }
```

- Only the GitHub adapter implements it (`ProviderAdapter.searchPullRequests`); every other provider answers
  `unavailable`.
- `scopeId` is derived by the Rust host from the execution context, the normalized host and the complete admitted
  credential identity (same derivation as `dispatch_list`), so `scopeHash` = sha256 of `[scopeId, relation, state,
  repositories (lowercased, sorted), organizations (lowercased, sorted), query]` binds a cursor to host, account, credential
  generation and filters; a cursor from another search, account or host is `bad_request`. A cursor is not secret and not
  signed: forging one only skips or repeats rows the same credential may read anyway.
- Ties: a page boundary keeps every delivered `{repository, number}` at its `updatedAt` (inclusive `updated:<=`). More than 128
  rows at one second fail with `payload_too_large` ("narrow the search"), as the repository list does (`list-cursor.ts`), instead
  of skipping or repeating rows. Each page is a fresh search, so GitHub's 1,000-row ceiling applies per page, not per search.
  Results are live: a pull request updated between pages moves to the top and is not shown again on later pages.
- One call reads at most `limit + 1 + seenAt.size` rows, in GraphQL pages of up to 100 (vendored
  `collectGitHubPages`, 100-page cap). GitHub search stops at 1,000 rows; the `updated:<=` cursor keeps paging past that.
- Coverage probes run only on the first page, only for silent requested repositories (at most 25 probes, 4 at a time),
  each a 1-row search through the same rate-limited client. Successful answers are cached 1 h per credential fingerprint +
  host + repository, at most 4,096 entries (oldest evicted); failed probes are not cached and count as "unresolved" (T3).
- Call budget per page: one viewer read (usually cached), ceil((limit + 1 + seenAt)/100) search pages (one for limit <= 50
  with a small boundary), plus at most 25 cached-or-1-row coverage probes on a first page that names repositories.
- Rate limits: every GraphQL call goes through the vendored client, which checks `SourceControlRateLimit` (paused
  scopes fail before a request) and records quota. `rate-limited` maps to `ForgeError("rate_limited", retryAt)`, which the host
  already carries as `ForgeError::RateLimited { retry_at }` and the UI shows as "try again at <time>".

## Host (Rust)

- `goat2-contracts` (`forge.rs`): `PullRequestSearchRelation`, `PullRequestSearchSeen`, `PullRequestSearchCursor`,
  `PullRequestSearchResult`. `subscribe.rs`: `ClientFrame::PullRequestSearch { reqId, clientRequestId, cwd, host?, relation,
  state, repositories?, organizations?, query?, limit, cursor?, refresh?, threadId?, machine? }` with a closed deserializer
  (`subscribe_pr.rs`) enforcing the bounds above; `CommandValue.pullRequestSearch`. Generated TS + JSON Schema.
- `goat2-host-forge`: new `forge/pr_search.rs` (`ForgeHost::pull_request_search`, host default `github.com`, same credential
  resolution as `pull_request_list`); `ForgeService` gains `RequestKey::Search`, `ForgeOperation::PullRequestSearch`,
  `ForgeRead::Search` and `read_search_scoped`. **Cache**: non-refresh reads use the existing credential-fenced flight
  and cache (`ForgeService::admit`), TTL 30 s per (request, cursor, credential identity); `refresh: true` bypasses it.
  `HelperBackend::dispatch_search` builds the frame like `dispatch_list` and validates the page.
- Routing: local WS read (`goat2-host-ports` `forge/ws.rs`), remote panel (`goat2-host-core` `ws/remote_panel`, `goat2-host-peer`
  `remote_panel.rs` allow list, thread and machine accessors, `goat2-host-ports` `ws/remote_panel.rs`), phone policy
  (`goat2-host-ws` `ws/phone.rs`), `ws/mod.rs` read dispatch and `host_status` method list, `core/commands.rs` and
  `command_lock.rs` labels, as for `pull_request_list`. MCP discovery: `PullRequestListArgs` (`goat2-host-ports`
  `mcp/extra_dispatch.rs`) and the agent-surface entry (`packages/v1/contracts/src/agentSurface/entries/pull_request.ts`).

## Agents: `pull_request.list` gains `scope` (additive)

`scope` absent or `"linked"`: today's behaviour (PRs linked to the caller's threads). `scope: "search"`: runs the
search above with `relation` (default `involved`), `query`, `repositories`, `organizations`, `host`, `states`
(at most one of open/closed/merged; absent = open), `limit` (default 20, max 50) and `cursor` (the opaque string returned as
`nextCursor`). The cwd is the caller's thread workspace. Output rows: `{url, host, repository, number, state, title,
pullRequest}` plus `query`, `truncated`, `unresolved`, `nextCursor` (base64url of the JSON cursor, at most 16 KiB).

Authorization: linked mode reads only GOAT's own links; search mode reads everything the host's forge credential can see.
Search is therefore allowed only for callers that are agent threads on this host (they already run with that credential in
their shell, default runtime `full-access`); keyed outside MCP clients with `orchestration:read` get `permission_denied` for
`scope: "search"` and keep linked mode. The cwd is the calling thread's workspace; a caller with no workspace gets
`failed_precondition`.

## Full-screen list

A two-way scope switch in the toolbar (shown only when the host answers `pull_request_search`): **Workspace** (today's
per-project lists) and **All of GitHub** (this search). In GitHub scope the involvement control maps `All -> involved`,
`Reviewing -> review-requested`, `Authored -> authored`; the search box accepts `repo:owner/name` and `org:login`
(or `owner:login`) tokens, parsed into the structured filters (`pullRequestSearch.logic.ts`), and the rest is the phrase.
With a repository or organization token, `All` lists every pull request there (`relation: all`). `assigned` is offered
to agents only. Rows reuse `V1PullRequestsRow` grouped by repository and open with the first (or filtered) project's cwd
(forge reads need only an admitted cwd). The local text filter is skipped in GitHub scope because GitHub already matched the
text against title and body. Load more follows `nextCursor`; a failure (a rate limit included) shows the host's message;
`unresolved` repositories get one line. Screen tests: `V1PullRequestsScreen.test.tsx` ("GitHub-wide search").

## Tests (no real forge)

- Helper: query builder (injection, OR groups, bounds), cursor/seenAt paging, coverage probes and cache, error mapping, and
  the server's result check, all over a fake GraphQL transport.
- Rust: contracts round trip + closed-frame rejection fixtures; `ForgeService` cache hit / refresh bypass / credential
  rotation fence for search; `dispatch_search` page validation; ws + MCP host-handler tests with the mock backend.
- Web: query token parser, screen scope switch and load-more over the fake port.

## Not in this slice

- Batching the Workspace list through search (T3 `readTogether`, 25 repositories per query) to cut requests.
- Hosts other than GitHub / GHES.
- Saved searches.


## Plan review (terra xhigh, round 1, 2026-12-07)

Four P1s, all resolved in this doc before implementation: tie overflow (fail with `payload_too_large`), cursor binding
(`scopeId` carries host and credential identity), MCP reach (search only for in-host agent threads), unverified query forms
(checked live with read-only searches; `@me` replaced by the resolved viewer login, OR groups replaced by T3's repeated
qualifiers). Coverage cache bound and failed-probe rule taken from GOAT 1. Missing wiring sites listed under Host.
