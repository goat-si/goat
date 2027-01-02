# GitHub API spend: GOAT against T3 Code (RL-C1)

> Retired: since Forge Track B Step 6B (2026-12-11) the Node forge helper (`apps/forge-helper`) and the `packages/v1/source-control-*` packages this page refers to are gone; every forge provider runs natively in `crates/goat2-host-forge/src/forge/native/`. Their paths below resolve at `82fda87602`. The figures predate RL-C2 (#4592) and RL-C4 (#4594), which landed on 2026-12-08 and 2026-12-09.

Owner goal: for the same workload GOAT must spend fewer GitHub API points than T3 Code. This page
models where GOAT's points go today and estimates T3 Code's spend for the same hour. The spend meter
this slice adds counts GOAT's real helper calls; the points each GraphQL call costs are modelled
from GitHub's documented cost formula (`apps/forge-helper/test/v1/github-cost.ts`), because no
real GitHub hour was run. Every point figure below is therefore modelled or estimated, none is
measured from GitHub. Base: `origin/goat2` `025fedd378`. T3 Code: `e4cf750abd` (read-only
checkout). RL-C2: `goat2_forge_rlc2_chip_reads` `026a140b4b`.

## Result

| GraphQL points per hour (MODELLED) | Points | Source |
|---|---|---|
| GOAT at goat2 | **~615** (~604 for metered calls + ~11 `gh` discovery) | calls counted by the meter through GOAT's real request code; points modelled from GitHub's formula; schedule derived |
| GOAT with RL-C2 as written (`026a140b4b`) | **~609** | same |
| GOAT with chips reading nothing periodically (RL-C2 as briefed) | **~309** | same |
| T3 Code | **~281** | ESTIMATE from code, not executed; points modelled with the same formula |

In this modelled hour GOAT spends about 2.2 times T3 Code's estimated points. Both sides use the
same cost model, so the comparison holds as long as the model ranks queries the way GitHub does;
the absolute numbers are not GitHub's. Almost all of the gap is one consumer:
the desktop thread chip keeps a `subscribe_pull_request` open, and the host re-reads the full PR
detail every 60 seconds for it (about 300 modelled points/hour, 49% of GOAT's spend). T3 Code paints its chip from
the thread's stored link snapshot and reads nothing for it. RL-C2 at `026a140b4b` removes the
chip's mount-time `thread_pull_request` read but keeps the subscription
(`apps/web/src/forge/V1ThreadPrChip.tsx:219` on that branch), so it saves only
6 points/hour; dropping the chip's subscription as well brings GOAT to 309. The rest of the gap is
the linked-PR sync: GOAT asks one fingerprint batch per thread (40 requests/hour), where T3 Code
batches all due pull requests in one summary request per sweep (12/hour). Batching linked threads
(RL-C4) would take GOAT from 309 to about 273, below T3 Code.

REST is a separate bucket (5,000/hour) and is not part of these points. In the hour GOAT made 87
REST calls that spend it and 88 free 304 revalidations; the largest REST spenders are the detail
read's milestone read (`readMilestone`, 71) and `GET /user` (`getRoutingIdentity`, 13), neither
of which revalidates with an ETag.

## Scenario

One quiet hour on one host and one GitHub account, nothing changes on GitHub:

- 20 threads. 10 hold one open linked PR each (head branch = thread branch), 5 hold a merged or
  closed PR and are settled, 5 have no PR and have been idle for 6 hours. No run is active and every
  thread was last updated more than 30 minutes ago.
- 15 linked PRs (10 open, 5 merged or closed). 5 of the open ones are watched.
- One desktop and one phone client, each with one open thread showing its PR chip (two different
  open PRs, checks not pending).
- The PR list is open on the desktop for 10 minutes (one project, default "All" view, no query, no
  hover prefetch, no detail pane).

## Method

The hour's call schedule is derived from the host and client scheduling constants below. Each helper
call in the schedule is then made for real, in sequence, through the helper's GitHub adapter
(`makeGitHubAdapter`) and the new spend meter, against a fake GitHub
(`apps/forge-helper/test/v1/github-spend-scenario.test.ts`). The fake answers every GraphQL
request with `rateLimit.cost` computed from the request's own query text and variables
(`apps/forge-helper/test/v1/github-cost.ts`), answers REST reads with an ETag and a repeat with a
304, and uses recorded GitHub answers for activity and review threads. The points in the tables are
what the meter counted (`quota.spend`), so they are modelled: the meter recorded the
`rateLimit.cost` in each answer, and the fake computed that number from GitHub's documented
formula. In the meter's own terms none is an "estimated" call (every answer named a cost), but no
cost came from GitHub. Run it with `SPEND_SCENARIO_OUT=<file>` to get the per-flow JSON. No real GitHub call is made.

Counted: which GraphQL and REST requests each helper call makes, through GOAT's real request code
and the meter. Modelled: the points of each GraphQL request (`github-cost.ts`). Derived: how many
calls the host and clients make per hour (constants with file:line). Estimated: `gh pr list`
discovery (the `gh` CLI's own GraphQL request, outside the helper and its meter, counted as one
point each) and all of T3 Code.

What would make it measured: one budgeted hour of this workload against real GitHub, with the
host reading GitHub's own `rateLimit.cost` per request (the helper already asks for it and the
meter records it; `host.diagnostics` `forgeQuota[].spend` and the hourly `forge_spend` log line
show it). That hour replaces the modelled GOAT column with GitHub's numbers and checks the model.
It was not run: the account's quota was exhausted when this page was written.

### GitHub's GraphQL cost formula

From GitHub's "Rate limits and query limits for the GraphQL API" (calculating a rate limit score):
add up the requests needed to fulfil each connection in the query, assuming every connection
reaches its `first`/`last` limit (a connection nested under another needs one request per parent
node, so its requests are the product of its ancestors' limits); divide by 100, round to the
nearest whole number, minimum 1. The fake treats a field with `first`/`last`, or one that selects
`nodes`, `edges`, `totalCount`, `filteredCount` or `pageInfo`, as a connection, and honours
`@include`/`@skip`. GitHub's answer is authoritative in production: the helper now adds
`goatRateLimit:rateLimit{cost}` to the query operation each request runs and records what GitHub
says. Mutations are left unchanged (GitHub's `Mutation` type has no `rateLimit` field) and count
as one-point estimates.

| Query (GOAT operation) | Connection requests | Points (modelled) |
|---|---|---|
| `PullRequestWatchBatch` (1 or 5 PRs) | 6 per PR | 1 |
| `PullRequestCore` (`getPullRequestDetail`) | 5 | 1 |
| `PullRequestAssignees`, `MergeQueueState`, `RequiredCheckContexts`, `PullRequestClosingIssues` | 0-3 | 1 each |
| `PullRequestActivity` (`getPullRequestActivity`) | 203 | 2 |
| `ReviewThreads` (`listReviewThreadComments`) | 1,408 | 14 |
| `PullRequestSearch` (`listPullRequests`) | 205 | 2 |
| `PullRequestStackMembership` | 0 | 1 |

A full detail read is 5 GraphQL requests (5 points) plus milestone and workflow-run REST reads. A
watch activity read is 17 points (`ReviewThreads` alone is 14) plus a detail core read.

### GOAT schedule (derived)

| Flow | Calls/hour | Why |
|---|---|---|
| Linked-sync fingerprints | 40 x `pr.watch_fingerprints` (1 PR) | 10 open-linked threads, quiet cadence 15 min (`crates/goat2-host-core/src/core/pr_sync/rechecks.rs:136`; active = run or updated < 30 min, `pr_sync.rs:413`); one batch per thread (`crates/goat2-host-forge/src/forge/linked_refresh.rs:91`, `:101`); unchanged, so no summary read |
| No-PR discovery | 10 x `gh pr list` (ESTIMATE 1 pt) | 5 idle threads, delay idle/12 clamped to 30 min-24 h (`rechecks.rs:15`), at most 4 per sweep; `gh_cli.rs:753` |
| Watch fingerprints | 30 x `pr.watch_fingerprints` (5 PRs) | sweep every 120 s (`crates/goat2-host-core/src/core/pr_watch.rs:45`), one batch per host |
| Watch reconciliation | 10 detail + 10 activity | unchanged fingerprints still re-read after 30 min (`pr_watch/reads.rs:33`, plan `:93-110`) |
| Desktop chip mount | 1 detail + 1 `gh pr list` | `thread_pull_request` with `refresh` on mount (`V1ThreadPrChip.tsx:207`) reads primary detail (`crates/goat2-host-forge/src/forge/host/thread_pr.rs:8`) |
| Desktop chip subscription | 60 detail | `subscribe_pull_request` (`V1ThreadPrChip.tsx:258`) polls every 60 s (`DEFAULT_OPEN_POLL`, `crates/goat2-host-forge/src/forge/host.rs:81`; `crates/goat2-host-ports/src/forge/ws.rs:1044`, `:1069`), and the detail cache lives 60 s (`crates/goat2-host-forge/src/forge/mod.rs:45`), so each poll misses it |
| Phone chip | 0 | `apps/mobile/src` never subscribes or calls `thread_pull_request`; it shows the card |
| PR list (10 min) | 3 x `pr.list` | All + authored + reviewing on open (`apps/web/src/forge/V1PullRequestsScreen.tsx:434-439`); no timer |

### GOAT points per hour by flow (calls counted, points modelled)

| Flow | GOAT goat2 | RL-C2 as written | RL-C2 as briefed |
|---|---|---|---|
| Desktop chip subscription detail | 300 | 300 | 0 |
| Watch reconciliation activity | 170 | 170 | 170 |
| Watch reconciliation detail | 50 | 50 | 50 |
| Linked-sync fingerprints | 40 | 40 | 40 |
| Watch fingerprints | 30 | 30 | 30 |
| No-PR discovery (`gh`, ESTIMATE) | 10 | 10 | 10 |
| PR list | 9 | 9 | 9 |
| Chip mount detail + discovery | 6 | 0 | 0 |
| **Total** | **615** | **609** | **309** |

Ranked by operation label (metered calls, modelled points, the hour): `listReviewThreadComments` 140,
`getPullRequestDetail` 81, `watchFingerprintBatch` 70, `assigneeCandidates` 71,
`mergeQueueState` 71, `requiredCheckContexts` 71, `getPullRequestClosingIssues` 71,
`getPullRequestActivity` 20, `listPullRequests` 6, `listPullRequestStackMemberships` 3. A detail
read's four enrichment queries together cost four times its core query.

### T3 Code (ESTIMATE, not executed)

| Flow | Points/hour | Evidence (T3 `e4cf750abd`) |
|---|---|---|
| Linked sync | 12 | quiet open PRs read every 5 min (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:52`, `isDue` `:520-545`, sweep every minute `:1035`); due reads share one summary batch (`:795-799`, `:836`); a 10-PR `PullRequestSummary` batch is 20 connection requests, 1 point (same query as GOAT's, `packages/source-control-github/src/server/pullRequestBatches.graphql.ts:165`) |
| No-PR discovery | 10 | same capped 30 min-24 h idle rechecks (GOAT lifted T3 `2a468acfed`) |
| Watch fingerprints | 30 | sweep every 2 min (`PullRequestWatchReactor.ts:58`, `:1004`), all fingerprints asked at once for batching (`:844`); same query (`pullRequestBatches.graphql.ts:412`) |
| Watch reconciliation | 220 | 30 min re-read with detail and activity (`PullRequestWatchReactor.ts:65`); costs taken equal to GOAT's modelled reads (shared v1 lineage) |
| Thread chip | 0 | chip status comes from the stored link snapshot; the detail atom is only a fallback when there is no link (`apps/web/src/components/ThreadStatusIndicators.tsx:105-127`) |
| PR list | 9 | same three list reads assumed |
| **Total** | **~281** | |

The T3 figures assume T3's detail and activity queries cost what GOAT's lifted versions cost; later
T3 commits (`596752cffe`, `110bbe6b55`) trim review-thread pages and optional reads, so T3's
watch reconciliation may cost less than 220 and the gap may be somewhat larger.

## Ranked GOAT consumers and what fixes them

1. Chip subscription detail polling, 300/hour (49%). Paint the chip from the card (RL-C2) and do not
   hold a detail subscription for a closed chip; with that, GOAT drops to 309.
2. Watch reconciliation activity, 170/hour, of which `ReviewThreads` is 140 (14 points per read:
   its nested comment pages request 1,408 connection pages). Narrow that query or re-read review
   threads only when the fingerprint's remarks changed.
3. Watch reconciliation detail, 50/hour: four optional enrichment queries per read cost four times
   the core read; a watch does not need assignees, closing issues or merge-queue state.
4. Linked-sync fingerprints, 40/hour: one request per thread. Batching due threads (RL-C4) makes it
   4/hour.
5. Watch fingerprints, 30/hour: already one batched request per sweep.

## Limits

- One quiet hour with no changes. Changes, active runs (5-minute cadence), pending checks (15-second
  detail polls) and failures all add reads.
- GOAT's ForgeService shares the 60-second detail cache between the watch and the subscription when
  they read the same PR at nearly the same moment; this hour counts both.
- Every point is modelled from GitHub's formula, `gh` discovery and all of T3 Code are estimates.
  The meter now reports GOAT's real spend per operation, with GitHub's own `rateLimit.cost`, in
  `host.diagnostics` (`forgeQuota[].spend`) and once an hour in the host log (`forge_spend`), so
  one budgeted real hour can replace both the modelled costs and the derived schedule.

