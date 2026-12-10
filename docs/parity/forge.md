# Forge and pull requests (Part 3, P3-G): deliberate GOAT 2 differences

Forge providers run in the Rust host. The P3-G descriptions below record the earlier implementation and
its parity decisions; native-provider behavior must be checked against the current host before relying on
the implementation details. Where GOAT 2 differs from v1 on purpose, each rule names the decision.
Every cited v1 file is byte-identical at the P3-G lift pin `25cd07b7ba5` and the parity pin `916b5ccc1b2`,
so the refs resolve against either export.

## F1. One glab read is capped at 8,000,000 bytes; oversized list pages are re-read in smaller pages (owner 2026-11-29, paging 2026-12-10)

**v1.** A GitLab list read through `glab` accepts up to 16 MiB of raw output:
`packages/source-control-gitlab/src/server/GitLabPullRequestCli.ts:507`; a merge request or commit diff page up to
8 MiB (`GitLabPullRequestCli.ts:144`, `:596`), and a larger diff page fails.

**GOAT 2.** The raw output of one `glab` child is capped at exactly 8,000,000 bytes (exactly 8,000,000 is
accepted). When a GET list page (`per_page=N&page=P`, N from 2 to 100) goes over the cap, the helper reads
the same item range again as aligned smaller pages (N/k items each, pages (P-1)k+1 to Pk, splitting again
while a sub-page still overflows) and gives v1 the joined page, so v1's cursors and "more pages" checks are
unchanged (P3G-PAGING, `apps/forge-helper/src/drivers/gitlab-paging.ts` @ `82fda87602`). Every sub-page child passes the same
command check, binary proof and CLI-token re-read as the original call. Each child's timeout is cut to what is
left of one budget of twice the original read's timeout (measured when it launches, so queueing for a process
slot can add to it), and no child starts once the budget is spent. Like v1's own page-by-page reads, an item added or removed on GitLab between
two requests can shift the offsets. A diff page therefore loads up to 16 MiB, where v1 stops at 8 MiB. Nothing
is ever truncated: a single item above 8,000,000 bytes, a joined page above 16 MiB (v1's largest GitLab
allowance), a read v1 itself capped lower, and an unpaged read (one merge request, GraphQL, the pre-15.7
`/changes` diff) still fail with the typed error `payload_too_large` and the message "This GitLab list is too
large to load at once; narrow it with filters". A sub-page that is empty, not a JSON array, or not valid UTF-8 is
refused as `transport`.

## F2. A cross-origin redirect is refused before any request reaches it (threat model)

**v1.** GitHub's HTTP client follows a cross-origin redirect for a request without a body after removing
credentials: `packages/source-control-github/src/server/GitHubHttpClient.ts:59-79`, expected by
`packages/source-control-github/src/server/GitHubRest.test.ts:289-291`.

**GOAT 2.** Every provider transport, ordinary HTTP, the `gh` socket path and each enabled `glab` command,
handles redirects itself and refuses a cross-origin redirect before sending anything to that origin. A
provider whose transport cannot prove this stays unavailable.

## F3. Cursor Origin shows no avatars and gates lists on a verified viewer (owner 2026-11-29)

**v1.** Origin reads the signed-in account with `origin auth status` and avatars with `origin pr view` /
`origin pr list` through the CLI's own login (`packages/source-control-cursor-origin/src/server/OriginCli.ts:386-387`,
`packages/source-control-cursor-origin/src/server/OriginPullRequestProvider.ts:411-468`), and the pull
request list needs that viewer (`apps/server/src/pullRequest/PullRequestService.ts:981-1018`).

**GOAT 2.** Those CLI reads cannot be bound to the credential the host admitted for a request, so they are
removed. Actors carry `avatarUrl: null`. Origin summary and detail work; Origin list and list-backed search
return `origin_viewer_unavailable` ("Cursor Origin pull request lists are unavailable until the account can be
verified.") until a viewer source bound to the admitted credential exists. A mixed list keeps the other
providers' results and marks Origin unreadable.

## F4. Review guides only read, and never ask (owner 2026-11-29, lane E rule)

**v1.** A review guide is produced by a text-generation call inside the server:
`apps/server/src/pullRequest/PullRequestReviewGuideService.ts:456-549`.

**GOAT 2.** A guide is an internal ReviewGuide thread run through normal admission, read-only with a
never-approve runtime and no GOAT MCP access. Any approval or question the engine raises is refused at once,
the run ends failed, and the PR view shows "The guide run asked for permission; guides only read. Try again
or write the guide by hand" with a View log link. It never opens a dock request.

## F5. Outside MCP clients cannot write pull requests in Part 3 (owner 2026-11-29)

**v1.** An outside client with a granted `source-control:write` scope and live reauthorization may write:
`apps/server/src/mcp/threadAccess.ts:89-101`, `apps/server/src/mcp/toolkits/pullRequests/writeHandlers.ts:34-54`.

**GOAT 2.** Every PR write from an outside MCP client answers `capability_denied` with "Outside MCP clients
get PR writes with accounts and client sessions, Part 10" before any reservation, dock request, log entry or
provider call. UI writes and agent-thread writes are complete.
