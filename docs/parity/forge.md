# Forge and pull requests (Part 3, P3-G): deliberate GOAT 2 differences

P3-G runs the pinned v1 source-control drivers in a machine-wide forge helper behind the Rust host. Where
GOAT 2 behaves differently from v1 on purpose, the owner decided it; each rule below names the decision.
Every cited v1 file is byte-identical at the P3-G lift pin `25cd07b7ba5` and the parity pin `916b5ccc1b2`,
so the refs resolve against either export.

## F1. GitLab lists above 8,000,000 bytes are refused (owner 2026-11-29)

**v1.** A GitLab list read through `glab` accepts up to 16 MiB of raw output:
`packages/source-control-gitlab/src/server/GitLabPullRequestCli.ts:507`.

**GOAT 2.** Raw GitLab list output is capped at exactly 8,000,000 bytes. A larger list is never truncated; it
fails with the typed error `payload_too_large` and the message "This GitLab list is too large to load at once;
narrow it with filters". The type stays stable so a later paged transport can replace the refusal without a
contract change; that paging is a later item (structure gap row P3G-PAGING, proposed to the owner through
lane G). Exactly 8,000,000 bytes is accepted.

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

## F6. A fresh one-shot read does not refresh the cache (P3-G WP3)

**v1.** A summary read that bypasses the cache still records its result as the last good summary for stale
recovery: `apps/server/src/pullRequest/PullRequestService.ts:2708`.

**GOAT 2.** A fresh read (agent `pr_get` with `fresh`) is independent: it never joins or replaces a shared
flight and never writes the cache, so an agent's forced read cannot change what a visible surface shows.

## F7. Repository names compare exactly except on GitHub (P3-G WP3)

**v1.** Routing lowercases repository comparisons broadly and accepts canonical and alternate identities:
`apps/server/src/pullRequest/PullRequestService.ts:643-765`.

**GOAT 2.** A PR is served for a thread only when its host (case-insensitive) and repository match the thread's
project repository identity; the repository compares case-insensitively on GitHub and exactly elsewhere.
Alternate identities and v1's broader lowercasing are WP4 parity items, before production activation.

## F8. Invalidations re-read at most once per second per subscription (P3-G WP3)

**v1.** Every invalidation notifies readers, which read again: `apps/server/src/ws.ts:2621-2637`,
`apps/server/src/pullRequest/PullRequestService.ts:3318-3349`.

**GOAT 2.** An invalidation during a read asks for one more read after it; invalidation-driven reads are at
most one per second per subscription, so a burst costs at most two reads. The 60 s detail TTL (10 min merged)
is unchanged.
