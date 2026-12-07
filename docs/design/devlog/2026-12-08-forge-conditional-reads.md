# GitHub conditional REST reads (GH-37)

Base `5a255201c254e9f3234f3010942a524443da7a6f`; GOAT 1 `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84`; T3 Code `1516df5c74da`; helper lift pin `25cd07b7ba54d311791dc9ecbb012c6f181357a0`.

The fake transport measurement exercises the actual helper adapter. An open PR detail adds one `GET /repos/{owner}/{repo}/actions/runs?head_sha=...&per_page=100` via `GitHubPullRequestProvider.ts`'s `listUnfinishedWorkflowRuns`; the watch activity in `github.ts` makes one `GET /repos/{owner}/{repo}/commits/{head}/check-runs?per_page=100&page=1` for the captured short page, with additional pages for full pages. Opening `WorkflowRuns.tsx` through `V1PullRequestDetailSurface.tsx` makes one detail read and one `actions/runs?...&per_page=30`; expanding a run makes a detail read, a run read, and `actions/runs/{id}/jobs?per_page=50`. These panel requests occur on opening the controls, not on a timer. GraphQL POST requests are outside this mechanism. Stack reads in the lifted API also use its existing conditional path when called; they are not part of this measurement.

Each adapter's direct REST cache and lifted API cache have separate limits of 128 entries and 4 MiB accounted bytes, with LRU eviction. Keys bind normalized host, repository, PR number, URL path and query, plus the credential fingerprint (which includes account and credential value); direct calls also bind account explicitly. Cached headers are reduced to the ETag. Only complete 200 responses with a bounded validator are cached. Each admitted PR write invalidates all credential scopes for that PR before and after dispatch, and a per-PR generation fence prevents a concurrent old read from repopulating or reusing a validator. Flight tracking is capped at 512 active PRs and keys, with overflow reads uncached; records are released on completion or cancellation. Invalidated 304s retry once unconditionally, while request versions prevent older responses from replacing newer entries. Conditional requests refuse redirects and continue through the existing quota, concurrency and backoff policy. GitHub's reported quota headers remain authoritative; the quota implementation does not locally debit a 304.

The fake transport detail-read invalidation regression failed against the existing cache and passed after routing it through the bounded cache. Tests cover 304 reuse, separate credentials and accounts, successful write invalidation, stale in-flight 304, entry and byte eviction, 404/500/302, and watch and panel request counts.

On code head `f0eb0e5717ff718a0ae7496e03b76c144e0f2ec6`, helper typecheck, `pnpm -r typecheck`, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check`, and the full helper suite (174 + 232 tests) passed. The first full helper run had one GitLab simultaneous-account fixture return unavailable while running alongside other gates; the complete suite passed on a subsequent run without concurrent gates. `check:v1` reports pre-existing drift in `gitHubPullRequestSearch.ts` and `tsconfig.v1.json` paths; the changed lift's manifest hash is updated.

NOT RUN: live GitHub requests; Rust gates (no Rust changes).

## GH-37 review follow-up

Three concurrency regressions failed first: a write to another PR broke an in-flight 304, an invalidated 304 failed instead of retrying, and overlapping 200/304 responses collided. They pass with per-PR fencing, one unconditional retry, and versioned in-flight publication; tests cover changed and matching validators and the flight bound. The lifted detail path also has a fake-transport write/304 race regression.

On code head `ba768636a71ba44d93529e3747eb5d23b96f4b85` rebased on `d5c2eec39a4b0828a91abc107efc15af71a4fbec`, helper typecheck, full helper suite (179 + 233 tests), workspace typecheck, ratchets and v1-lift passed.

NOT RUN: live GitHub requests; Rust gates (no Rust changes).
