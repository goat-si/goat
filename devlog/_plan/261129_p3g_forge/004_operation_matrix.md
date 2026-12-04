# 004 — Every forge operation has a producer, consumer and proof

WP2 supplies the real driver registry, provider status, `pr.get` and real `pr.detail`. WP3 adds fake-backend-only summary/detail-read,
link/watch and one-shot MCP-read wiring. WP4 adds every remaining operation below before WP5 mounts
its UI. “One-shot lease” means one admitted operation, which may make the provider calls that
operation requires; it never grants polling.

| Operation | Helper/host result and Rust cache | Consumer | Activation proof |
|---|---|---|---|
| `forge.providers` | `ForgeProviderStatus[]`; coalesce identical status reads, no cross-account cache | WP5 settings | installed/auth/CLI-missing states; concurrent accounts |
| `forge.connect/disconnect` | provider status; rotate generation and invalidate every scoped entry | WP5 settings | secret bypasses generic dedupe/debug; disconnect tombstones generation |
| `pr.get` | `PullRequestSummary`; 60 s, merged 10 min | chip, stored snapshots | TTL, stale invalidation; helper protocol remains additive |
| `pr.detail` / MCP `read` | `PullRequestDetail`; UI 60 s/merged 10 min; MCP bypasses cache and existing flights | Summary; MCP read | UI TTL, fresh MCP read, detail fields, one-shot lease |
| `pr.list` | `PullRequestListResult`; 30 s, full filter/page key | WP5 list | TTL, concurrent equal/different pages and filters; Origin viewer gate below |
| MCP `list` | stored linked summaries; local read, provider refresh only by admitted policy | MCP list, chip | multiple links/order/state filter without hidden network |
| `pr.checks` / MCP `checks` | `PullRequestChecks`; UI 15 s; MCP bypasses cache and existing flights | chip/Summary; MCP | UI TTL, fresh MCP read, passing/failing/pending and head SHA key |
| `pr.activity` / MCP `activity` | `PullRequestActivity`; 60 s with detail generation | Timeline; MCP | comments/reviews/commits; truncation/omission metadata |
| `pr.reviewThread` / MCP `review_thread` | `ReviewThreadPage`; 60 s keyed by thread + both cursors | Timeline; MCP | next-page and UTF-8-safe budget behavior |
| `pr.file` / MCP `file` | `PullRequestFile`/revision content; 60 s keyed by path/revision | P3-D Code; MCP | old/new path, revision mismatch and size refusal |
| `pr.diff` | `ProviderDiffSlice` with patch/cursor/omitted files/revision; 60 s keyed by cursor/commit/path/revision | P3-D Code | deferred patch pages, rename and 10,000,000-byte boundary |
| `pr.diffPaths` | `ProviderDiffFilePaths` old/new path page; 60 s keyed by cursor/commit | P3-D Code tree/list | multi-file path listing before file reads, renames and pagination |
| `pr.fileRevisions` | `ProviderFileRevisions`; 60 s keyed by sorted paths/head | P3-D Code | stale file revision refusal after head/content change |
| `pr.search` / MCP `search` | `PullRequestListResult`; 30 s keyed by all filters/cursors | list; MCP | repository fan-out, cursor continuation, clipped rows; Origin list-backed search viewer gate |
| `pr.stats` / MCP `stats` | `PullRequestListStatsResult`; 60 s keyed by identities | list; MCP | per-repository counts and partial errors |
| `pr.filterOptions` / MCP `filter_options` | `PullRequestFilterOptions`; 60 s keyed by repository/account | list filters; MCP | 100-entry cap and truncation |
| `pr.stack` | `PullRequestStack` or null; 60 s keyed by head/identity | PR stack header/layers | layer order, head changes and unsupported provider |
| `pr.guide.read` / MCP guide read | `{guide, run, currentHeadSha}` with guide thread/run link; current head read fresh | Guide; MCP | stored guide, running/failed state and outdated indicator |
| `pr.filesViewed.get` | `PullRequestFilesViewed`; 15 s keyed by head/account | Code | viewed map follows the correct reviewed head |
| `pr.filesViewed.set` | `void`; invalidate viewed/detail/head entries | Code | viewed state survives reread without leaking accounts |
| `pr.update` | `PullRequestWriteResult`; invalidate detail/list | Summary; MCP update | title/body edit and uncertain read-back |
| `pr.comment` | write result + observed activity; invalidate activity | Timeline; MCP comment | exactly one comment, failure reconciliation |
| `pr.commentUpdate` | write result; invalidate activity | Timeline; MCP comment_update | edit own comment and stale-id refusal |
| `pr.reviewSubmit` | write result; invalidate activity/review/checks | Code review; MCP review_submit | review body/comments/verdict and head binding |
| `pr.threadReply` | write result; invalidate activity/thread | Timeline/Code; MCP thread_reply | correct thread and no duplicate after timeout |
| `pr.threadResolve` | write result; invalidate activity/thread | Code; MCP thread_resolve | resolve/unresolve state and permission failure |
| `pr.react` | write result; invalidate activity | Timeline; MCP react | reaction toggle and exact target |
| `pr.labels` / `pr.reviewers` | write result; invalidate detail/list | Summary; MCP labels/reviewers | additions/removals and provider capability refusal |
| `pr.action/merge/close` | dock-bound write result; invalidate all PR scopes | panel; MCP action/merge/close | every missing/mismatched/replayed decision makes zero calls |
| `pr.guide.generate` (MCP guide update) | `started|running|failed` per PR; start/join a head-bound real coding-provider run | Guide; MCP guide update | ownership, same-head join, head-change supersede, normalized output, persistence and cleanup |
| `pr.guide.cancel` | stops the admitted guide thread/run and clears its claim | Guide | cancel settles the real run, preserves last guide and cleans scratch |
| `pr.link/linkMany/unlink/unlinkMany` | canonical stored `ThreadPullRequestLink[]`; local log/fold | MCP, chip, thread index | multiple/stack links, idempotency, restart/checkpoint |
| `pr.watch/unwatch` | stored watch state + baseline/watermarks; independent link | MCP and wake queue | v1 policy, atomic wake/progress append, stale queue removal and restart recovery |
| automatic watch creation | created/agent link starts an automatic watch when project policy allows | WP4 create/link host path | policy on/off plus archive/settled/subagent/Stop guards; automatic does not hold Working |
| `git.commit` | `GitActionResult` with commit phase/head | WP5 toolbar | staging, hooks, detached/default guards |
| `git.push` | push phase + remote/head; invalidate and targeted refresh | WP5 toolbar, post-turn host | upstream/pushRemote/fork, unknown push reconciliation |
| `pr.create` | create phase + created/existing summary; link immediately | WP5 toolbar | base/head/fork/existing and partial success |
| `repository.clone` | `SourceControlRepositoryInfo`; no shared cache | source-control/project UI | protocol/destination/path guards and already-exists |
| `repository.publish` | repository + push phase; invalidate provider/repo state | source-control/project UI | visibility, empty/new repo and push failure |

All remote read results cross the helper's runtime validator and Rust serde contract. All list,
checks and other cache keys include execution context, normalized provider authority, canonical
repository, operation, query/filter/page/revision/head and the credential identity below. Failures
have zero TTL; identical in-flight operations coalesce. Relevant writes, push, credential rotation,
disconnect and repository identity changes invalidate their scopes, and stale completions cannot
refill them.

Origin list and list-backed MCP search require a supported viewer producer bound to the exact admitted
credential snapshot, with the email semantics of Origin's authored query, for **all**, **reviewing**
and **authored** involvement. Without it they return typed `origin_viewer_unavailable`: “Cursor Origin
pull request lists are unavailable until the account can be verified.” Make no Origin list request.
Keep the Origin provider row visible with that reason; mixed-provider results retain other providers
and mark Origin unreadable. A mixed MCP search returns readable providers' entries plus Origin's
typed per-provider reason; only an Origin-only request/search returns the top-level typed refusal
with provider context rather than a successful empty list. Local MCP linked-PR listing and snapshot-bound
summary/detail are independent. Origin's declared search capability remains false; the MCP gate
covers any list-backed implementation rather than advertising native search.

The negative tests cover all three involvement modes, mixed/Origin-only lists and both mixed/
Origin-only MCP searches, visible reason, preserved other-provider entries and zero Origin list calls,
plus continuing summary/detail/local-link success. A positive
activation test requires an established production viewer source, not merely an injected test viewer:
run the actual driver with two bound accounts and verify matching `author=<viewer>`, pagination,
account isolation, token rotation and stale/mismatched-viewer refusal. A test-only viewer can exercise
aggregation but cannot open this gate. Record missing viewer-backed Origin list behavior and avatars
in docs/parity/forge.md and the outstanding producer in docs/gaps.md. If no safe producer is
established, WP4/WP6 cannot claim complete Origin list/filter parity; an exception needs the owner.

Every MCP write, including ordinary comments/reviews/labels and guide generation, first passes the
v1 caller policy. A **thread caller** needs the server-issued live active run, writable scope and
default (not plan) interaction. An **outside client** is refused before reservation, dock/log or
provider effects with `capability_denied`: “Outside MCP clients get PR writes with accounts and
client sessions, Part 10.” This owner-approved Part 3 difference is recorded in docs/parity; no
external session issuer or action route is built. UI person commands do not impersonate an agent.
Merge/close/action additionally require their exact dock binding; all refusal cases prove zero calls.

Agent-thread action continuation uses an action-specific MCP reservation, not generic whole-argument
comparison or first-result replay. Only decisionId is excluded from canonical comparison; operation,
target and every other argument must match. Caller policy runs before pending observation, execution
or result replay. An outside caller never reaches this reservation path.

## Byte budgets are measured after UTF-8/JSON encoding

- WP1 changes framing to count UTF-8 bytes, not UTF-16 code units. **WP1 caps each frame at 1 MiB**;
  WP2 keeps that temporary 1 MiB limit for its controlled vertical and claims no larger detail.
  WP4 raises the outer helper request and
  response cap to **64 MiB each**, with a bounded accumulator on both Rust and Node. A frame over
  the cap is refused/discarded by rule; no truncated JSON is parsed.
- Raw provider body accepts v1's 4,000,000 bytes; GitLab list/raw CLI output accepts 8,000,000
  bytes; P3-D diff input retains the PRD's exact **10,000,000-byte** cap. The 64 MiB outer cap accommodates worst-case JSON
  escaping of those supported raw payloads. Operation validators apply lower field/item limits where
  v1 defines them.
  GitLab overflow is typed payload_too_large with “This GitLab list is too large to load at once;
  narrow it with filters,” an owner-approved difference from v1's 16 MiB request. docs/parity/forge.md
  records it and docs/gaps.md carries later paged transport.
  The helper/Rust/host allowlists propagate that code and exact message to list UI and MCP, with
  exact-boundary and next-byte end-to-end tests. A known credential echoed in any successful result
  string causes fixed refusal before host/model output or caching; no partial content is returned.
- MCP output uses v1's **256 KiB after-read** budget. It clips text/arrays at UTF-8 boundaries,
  preserves identifiers/cursors and reports omitted counts. An oversized provider response is read
  before this projection; the plan does not falsely claim to reject it before provider dispatch.
- Tests cover exactly-at/over-cap ASCII, multi-byte characters and worst-case escapes on input and
  output, malformed frames after an oversized frame, and MCP cursors/omitted counts after clipping.
