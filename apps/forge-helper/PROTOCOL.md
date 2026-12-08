# forge-helper private stdio protocol (v1)

`@goat2/forge-helper` is a machine-local process for the Rust forge supervisor. The bundled helper
runs on Node >=22.19 (`engines`). Its source tests, typecheck and `check-v1` script run
TypeScript directly and therefore need a Node build that includes type stripping (official builds
from 22.18 do); a distribution build compiled without it fails with `ERR_UNKNOWN_FILE_EXTENSION` or
`ERR_NO_TYPESCRIPT`, while the bundled helper still runs there.
Development and tests use the repository's pinned Node (root `package.json` `engines`, 26.12.1).
The bundle's own range is proven by `pnpm smoke` with `GOAT2_FORGE_SMOKE_NODE` naming a Node
from that range (for example a 22.x build); without it the smoke runs the bundle under the pinned
Node and proves only that.
The supervisor must launch the real Node executable, never a version-manager shim that re-spawns
Node, because it relies on its direct child being the helper.
Only trusted test fixtures inject a fake; no protocol request can enable it in production.

## Framing and lifecycle

Requests and responses are UTF-8 JSON objects separated by LF. The maximum frame is **1,048,576
UTF-8 bytes excluding LF**; a CR before LF counts toward that limit and is accepted. U+2028 and
U+2029 are ordinary string characters. Input is read as bytes: split multibyte sequences are
reassembled, malformed or incomplete UTF-8 is discarded, and an oversized frame is discarded
through the next LF. An unterminated final input frame is accepted. Empty lines are ignored.
An oversized or unserializable response becomes a small `transport` error for that id.

stdout carries responses only. Console and stray stdout writes from the production entry go to
stderr. Diagnostics emitted by the helper use fixed strings and never echo input, credentials,
provider exceptions or malformed frames; third-party stderr is untrusted. Invalid JSON or a frame
without a nonnegative safe-integer numeric id is dropped with a fixed diagnostic. Requests and
responses have closed envelopes; request fields other than `id`, `method` and optional `params`
are rejected. An invalid request with a usable id receives `bad_request`.

IDs must be distinct among outstanding calls and must never be reused within a supervisor
process generation. A duplicate outstanding id gets `bad_request` without cancelling or replacing
the original request; because the caller reused an id, both replies necessarily carry that id.
Requests may run concurrently and replies may arrive out of order. `initialize` must succeed once
before any read. Each valid request gets one `{id, result}` or `{id, error: {code, message}}`.

At most 64 helper calls (including canceled work still settling) are admitted. Additional calls get
`busy` before driver dispatch. The response writer retains at most 64 frames and 64 MiB including
LFs; overflow or a write failure ends the helper with a fixed diagnostic. The bounded writer owns
complete frames and serializes output. A `cancel` uses its own id and targets an outstanding
`issue.get`, `issue.comments`, `issue.search`, `pr.get`, `pr.detail`, `pr.activity`, `pr.list`, `pr.search`, `pr.timeline`, `pr.check_log`, `pr.workflow_runs`, `pr.deployments`, `pr.viewed_files`, `pr.diff`, `pr.diff_file_contents`,
`forge.providers`, `repository.parent` or `credential.gitlab_cli`; the helper aborts its driver and, after cleanup settles, sends the original `cancelled` once, followed by `{}` for
the cancel. An already settled or unknown target is acknowledged without changing its outcome.
Each target holds at most one waiting acknowledgement; a further `cancel` for that target while it
settles gets `busy` at once, so cancel reservations stay within the 64-call bound.
Canceled driver work remains counted until it actually settles, and a late completion emits no
second response. The supervisor must retire the process if it cannot queue a required cancellation.

On Unix each provider request has a separate process group. A fixed credential-free shell starts
an in-group watcher and a launch wrapper. The watcher acknowledges readiness over a control pipe
then waits for EOF on a lifeline whose only write end belongs to the helper. Only after readiness
does the helper send the complete command, arguments and environment on a separate launch pipe;
EOF or incomplete launch data cannot start the CLI. The launch pipe is distinct from CLI stdin.
On direct child exit, cancellation, timeout or helper death, the lifeline closes and the watcher
kills its own current process group. The helper drains output and waits boundedly for live group
members to stop before settling a request. The Rust supervisor signals the helper's own group
before reaping its leader. No provider group IDs are announced or signalled by the supervisor.

Accepted residuals: a descendant that creates its own group or session can escape; killing the
watcher independently of the helper removes the lifeline; after complete handoff the CLI may start
before the watcher handles helper death, so cleanup is eventual and does not guarantee zero provider
effect. On Windows cleanup is direct-child-only.

`shutdown` stops input, waits for accepted work and driver disposal and response flushes, returns `{}` and exits 0.
Frames already in the current input chunk after shutdown receive `bad_request`. EOF also drains,
without a shutdown response. One five-second deadline covers both work and all writes, including the
shutdown reply. At expiry, unfinished work is aborted and receives a fixed `transport` error if the
writer can accept it; a blocked writer causes exit 1 rather than an unbounded shutdown. Responses
already blocked in the operating system cannot be guaranteed delivered.

| method | params | result |
|---|---|---|
| `initialize` | `{protocol: 1, driver, fake?, settings?}` | `{protocol: 1, driver}` if an injected driver is available |
| `credential.gitlab_cli` | `{cwd, origin, account}` | `{provider: "gitlab", origin, account, sourceFingerprint}` |
| `forge.providers` | `{cwd?, credential?, pauses?}` | `ForgeProviderStatus[]` |
| `pr.get` | `{cwd, host, repository, number, credential?, pauses?}` | `PullRequestSummary` |
| `issue.get` | `{cwd, host, repository, number, credential?, pauses?}` | Bounded issue detail, restricted to the requested host and repository |
| `issue.comments` | Issue identity and `page` (0–15000; 0 requests the current last page) | `{items, hasOlder, page}`; GitHub comments in pages of at most 2, with bounded pagination and response identities checked |
| `issue.search` | Repository identity, `number`, `page` (1–1000), `state`, `query`, `labels`, `assignedToMe`, credential | `{items, hasMore, incomplete}`; GitHub search scoped to this repository and excluding pull requests, one item per page |
| `issue.capabilities` | GitHub repository and issue identity, pinned credential | `{accountId, create, comment, update, close, reopen, metadata}` from a fresh permission read |
| `issue.candidates` | GitHub repository and issue identity, pinned credential, optional bounded `query` | `{labels, assignees, truncated}`, at most 30 of each |
| `issue.create`, `issue.comment`, `issue.update`, `issue.state` | GitHub repository and issue identity, pinned credential and bounded input | `{number, url}` for create, `{}` otherwise; an indeterminate write returns `result_unknown` |
| `pr.detail` | `{cwd, host, repository, number, credential?, pauses?}` | `PullRequestDetail`; optional `mergeStateStatus` string and `behindBy` u32 when reported |

GitHub detail may include `closingIssues`: a bounded list (at most ten) and its total count. It is omitted if the separate GraphQL read is unsupported or fails; the core detail remains available.
| `pr.capabilities` | PR identity and credential | `{capabilities, viewerPermissions, accountId?, autoMergeEnabled?, autoMergeMethod?, workflowApprovalsRequired?}` |
| `pr.routing_identity` | PR identity and credential | `{accountId, viewer}` when the provider can verify a routing identity |
| `pr.merge_hold` | PR identity and credential | `{reason: null \| "draft" \| "label" \| "description"}` |
| `pr.run_action`, `pr.update`, `pr.comment`, `pr.update_comment` | PR identity, credential and the v1 input fields; `cancel-workflow-run` also requires `headSha` and positive `runId` | `{}` or `{summary}` for an action; an indeterminate cancellation returns `result_unknown` |
| `pr.submit_review`, `pr.reply_thread`, `pr.set_thread_resolution`, `pr.set_reaction`, `pr.set_file_viewed` | PR identity, credential and the v1 input fields | `{}`; viewed writes accept `{path, viewed}` and require that the path occurs in the bounded PR file read |
| `pr.reviewer_candidates`, `pr.label_candidates` | PR identity, credential and optional reviewer query | candidate list |
| `pr.base_candidates` | GitHub PR identity and credential | `{candidates: string[], truncated: boolean}`; at most 100 base repository branch names |
| `pr.request_reviewers`, `pr.set_labels` | PR identity, credential and the v1 input fields | `{}` |
| `pr.assignee_candidates` | PR identity, credential, optional `query` | `{candidates: [{id, login, name, avatarUrl, isAssigned}], truncated}` |
| `pr.set_assignees` | PR identity, credential, `{assignees: string[], assigned: boolean}` | `{}` |
| `pr.search` | `{cwd, host, scopeId, relation, state, repositories?, organizations?, query?, limit, cursor?, credential?, pauses?}` | `{scopeId, host, query, items, truncated, unresolved?, nextCursor?}`; GitHub only, cross-repository search bounded to one page (docs/design/forge-cross-repo-search.md) |
| `pr.milestone_candidates` | PR identity, credential, optional `query` (1–100 UTF-16 units) | `{candidates: [{number, title, description, dueOn, isCurrent}], truncated}` |
| `pr.set_milestone` | PR identity and credential, required `{milestone: number | null}` | `{}` |
| `pr.watch_fingerprints` | GitHub PR identity and credential, `{items: [{repository, number}]}` (1–10, same host) | `{fingerprints: ({status, remarks, updated} | null)[]}`; one aliased GraphQL request; per PR, `status` is a SHA-256 of state, mergeability, head and check counts, `remarks` a SHA-256 of comment, review and review-thread counts and newest edits, and `updated` a SHA-256 of `updatedAt` (linked PR summaries); `null` means full-read fallback; a quota refusal answers `rate_limited` |
| `pr.check_log` | `{cwd, host, repository, number, credential?, pauses?, checkUrl}` | `{log: string | null, detail: string | null}`; GitHub Actions job on the PR head only, log bounded to 4 MiB and 200 lines. Missing logs may contain bounded plain-text check output and up to 50 annotations. |
| `pr.workflow_runs` | `{cwd, host, repository, number, credential?, pauses?, runId?}` | `{runs, jobs, truncated}`; GitHub Actions runs for the current PR head (at most 30), or jobs for an admitted run (at most 50); `truncated` says more results exist |
| `pr.deployments` | PR identity and credential | `{headSha, deployments, pendingReviews, truncated}`; at most 30 deployments and reviews for the named PR head, with latest status and HTTPS environment URLs. Pending reviews include the current viewer's eligibility. |
| `pr.timeline` | `{cwd, host, repository, number, credential?, pauses?}` | v1 `PullRequestActivity` |
| `pr.viewed_files` | `{cwd, host, repository, number, credential?, pauses?}` | `{files: [{path, state: "viewed" \| "unviewed" \| "dismissed"}], truncated: boolean}`; GitHub viewer state, bounded to five pages |
| `pr.diff` | `{cwd, host, repository, number, cursor?, commit?, path?, revision?, credential?, pauses?}` | v1 `PullRequestDiffResult` |
| `pr.diff_file_contents` | `{cwd, host, repository, number, commit?, changeType, oldPath, newPath, credential?, pauses?}` | v1 `PullRequestDiffFileContentsResult` |
| `repository.parent` | `{cwd, host, repository, credential?, pauses?}` | `{repository, parent: string | null}`; the GitHub parent of the requested fork; null means a confirmed non-fork, while incomplete evidence fails the read |
| `pr.checkout_info` | `{cwd, host, repository, number, credential?, pauses?}` | Checkout identity, head branch and SHA, fork repository and provider head ref; optional values are null when unknown |
| `cancel` | `{targetId}` | `{}` |
| `quota.spend` | `{credential, pauses?}` | `{windows: [{startMs, operations: [{operation, calls, graphqlCalls, graphqlPoints, estimatedCalls, estimatedPoints, restCalls, notModified, refused, held, unanswered, routes: [{route, calls, notModified}]}]}]}`; the admitted credential's GitHub spend in the previous and current clock hour (docs/design/forge-api-spend.md) |
| `shutdown` | `{}` or omitted | `{}`, then exit |

`quota.spend` (RL-C1) answers what the helper counted for the admitted GitHub credential: per
operation label (at most 64 per hour, then `other`), GraphQL points from GitHub's own
`rateLimit.cost` (the helper adds `goatRateLimit:rateLimit{cost}` to each query it sends and strips
it from the answer), GraphQL requests without a cost counted as one-point estimates, REST calls per
route template (`GET /repos/{owner}/{repo}/pulls/{n}`, at most 16 per operation, then `other`)
with 304 revalidations counted apart, rate-limit refusals, requests held by the helper's own pause,
and requests that got no answer. Labels and templates carry no ids, paths, query strings or secrets.
The counts live only in the running helper. A helper older than this method answers it
`bad_request`; the host then shows spend as unavailable. Replies to every other method are unchanged.

`approve-deployment` and `reject-deployment` actions require the viewed `headSha`, a positive
`runId`, 1–30 unique positive `environmentIds`, and an optional `message` of at most 1024 UTF-16
units. The helper rechecks the PR head, run association, event and viewer eligibility, then re-reads
the PR head immediately before a single POST. GitHub's review endpoint has no expected-head guard,
so a head move between the final read and POST remains possible. A lost or malformed POST response
returns `result_unknown` and is never replayed.

GitHub assignee candidate IDs are opaque GraphQL user node IDs; submit those IDs unchanged when assigning or removing users.

Issue label and assignee candidates are names, bounded separately from PR candidate IDs. The host checks the configured checkout repository, fresh permissions and the displayed account, and rechecks each selected name. The helper rechecks permissions with the pinned credential, rejects PRs masquerading as issues, and sends a single mutation under the no-replay transport. A malformed or lost mutation response is an unknown outcome; it is never automatically retried.

GitHub comment deletion uses `pr.update_comment` with kind `delete-issue-comment` or
`delete-review-comment`, the comment node ID, and an empty body. GitHub review dismissal uses
`pr.run_action` with action `dismiss-review`, `reviewId`, and a nonblank `message` of at most
1024 UTF-16 code units. Both are capability-gated, verify the subject belongs to the requested
pull request, and never replay a mutation.

Milestones are GitHub-only. Candidate reads return up to 50 open repository milestones; a query
searches at most ten pages of 50 and `truncated` marks an incomplete scan or result set. An optional `pr.detail` field `milestone: {current: {number, title,
description, dueOn} | null}` reports the current milestone, including a closed one. Description and
due date are nullable. Capability and viewer-permission objects may include a boolean `milestone`.
Setting a milestone requires confirmed repository write permission and a fresh numbered repository
read proving the milestone is open and has the requested identity; clearing requires confirmed write permission. Issue reads and write responses
must identify the requested issue by its canonical API URL and number. The returned issue milestone
must match the requested value, otherwise the write outcome is unknown.

`pr.checkout_info` returns `checkout_unsupported` for providers whose pinned definition has no
PR head ref (Bitbucket, GitCafe and Cursor Origin). This is distinct from missing credentials or
an unavailable driver.
PR writes use the request's admitted credential, are dispatched independently, and are never
retried by the helper. `result_unknown` means a mutation may have been applied: it is returned
when an in-flight write is cancelled, loses transport, or cannot return a trustworthy result.
The supervisor must also report an unknown outcome when a helper dies or times out after dispatch.
The later host wiring maps `ForgeHost::is_pull_request_write_outcome_unknown` to the
non-retryable `unknown_outcome` command reason.
`write_precondition` means the helper proved a refusal before invoking the mutation; the host
maps it to an existing failed precondition rather than an unknown outcome.
The host must check current provider capabilities and viewer permissions before every write;
the private helper protocol itself is not an authorization boundary. Input fields and limits are
adapted from GOAT v1 `packages/contracts/src/pullRequest.ts:838-969`.
Mutation-scoped HTTP calls refuse redirects, including same-origin 307/308. GitLab mutation
commands use the direct bound HTTP transport instead of the read-only-probed CLI. Azure DevOps
remains unavailable until it has a credential-bound transport.

All parameter and result objects below, including nested objects, are closed. A `?` field may be
omitted but may not be null unless specifically declared nullable. The `fake` seed is valid only
for driver `fake`; `settings` is accepted only for driver `v1` and is validated by that driver.
The v1 `settings` may name `credentialContext`, an absolute folder: the host's data folder, from
which it sends reads whose thread folder is not a checkout on that machine. A GitLab read whose
`cwd` is exactly that folder is bound to its URL's host and project: glab runs in a private empty
folder behind a git ceiling, only literal `projects/<project>/...` paths and project-bound GraphQL
are allowed, and no checkout or remote is read. Writes from that folder are refused. Any other
`cwd` must still be a checkout whose fetch remotes all match the requested project.
The fake seed contains optional `pullRequests: PullRequestSummary[]` and
`failures: ["transport", ...]`. It cannot contain credentials. A fake may return `unavailable`
for status and detail. Existing credentialless fake `pr.get` requests continue to work.

`cwd`, `host` and `repository` must be nonempty strings. PR numbers
are integers in `1..=4_294_967_295`. Summary fields follow `@goat2/contracts-rs`: host, repository,
number, url, state, title, headBranch, baseBranch, isDraft, updatedAt and syncedAt are required;
updatedAt is a string or null. Optional author, counts, reviewDecision, checksState, mergeability and
rebaseRequired may be absent but not null. Author requires string login and nullable-string name and
avatarUrl, with optional boolean isBot. Counts are integers in `0..=4_294_967_295`. Unknown summary
or author fields are rejected. Open enum values remain strings, allowing future values. The helper
rejects a summary or detail whose summary host, repository or number differs from the request.
Optional `labels` contains at most 20 closed `{name, color}` objects. Names are trimmed,
nonempty, at most 512 UTF-8 bytes and have no control characters; colors are null or six hexadecimal
digits. An empty array means the provider reported no labels; absence means it did not report them.

`pr.list` accepts optional `author` (a GitHub login of 1–39 ASCII letters, digits and interior
single hyphens) and `draft` (boolean). Both are bound to the cursor scope; a cursor from a
different filter scope is invalid. Optional `review` (`approved`, `changes-requested`,
`review-required`, `none`), `checks` (`passing`, `failing`, `pending`) and `labels` (up to ten names) are also bound to
that scope. Labels are trimmed, at most 100 UTF-16 code units, and reject quotes, backslashes
and control characters before they reach GitHub search. GitHub lists apply these as search qualifiers.
When any advanced filter was applied, GitHub lists return `serverFilteredFields` naming only the
requested filters applied by the provider. Other drivers omit it. Clients can then avoid re-filtering
on incomplete summaries, such as a row whose labels were truncated to 20.

PR read results follow `packages/contracts/src/pullRequest.ts:123-206,242-250,698-764` at the
v1 pin, with closed nested objects. `cursor` and `commit` are trimmed nonempty strings, `path` is
1–4096 UTF-16 code units, `revision` is `{baseSha, headSha}`, and `changeType` is `change`,
`rename-pure`, `rename-changed`, `new`, or `deleted`; both file paths are trimmed nonempty strings.
The helper verifies that a requested commit uniquely matches a commit in this PR and that file
contents refer to a path pair in its diff. Multi-file diff pages that exceed the frame limit are
split at file boundaries and resumed with a helper cursor; the helper rereads the provider page
and refuses a continuation if the page or request scope changed. A single oversized file and
other oversized results are refused with `payload_too_large`. All three reads support `cancel`
and the same credential fence as `pr.list`.

### CredentialSnapshot

`{provider, origin, account, sourceFingerprint, credentialId?, generation?, secretKind?, value}` is supplied
with the individual request, never at helper initialization or via the helper environment. `provider`
is a lowercase ASCII letters/digits/underscore/hyphen identifier, at most 512 UTF-8 bytes. `origin`
is a normalized HTTP(S) origin, e.g. `https://example.test` or `https://example.test:8443`:
lowercase canonical host, no userinfo, path, trailing slash, default port, query or fragment.
`account` is null when unknown or a trimmed, nonempty string of at most 512 UTF-8 bytes, without
control characters. `sourceFingerprint` is an opaque, trimmed nonempty string with the same limit
and control-character restriction. Configured records provide **both** `credentialId` (canonical
lowercase UUID v4) and `generation` (positive safe integer, maximum `9_007_199_254_740_991`);
external identities omit both. `secretKind` is required for Bitbucket and is one of `accessToken`
(bearer) or `apiToken` (basic); all other providers reject it. It participates in cache identity.
`value` is a nonempty secret string. Total size remains subject to
the frame cap. For a PR read, the request `host` must equal the credential origin's authority,
including non-default port (host comparison is case-insensitive).

The alternate GitLab CLI-held form is `{provider: "gitlab", origin, account, sourceFingerprint,
source: "glab-cli"}`; it omits value, configured id, generation, and secretKind. Account is
required and the fingerprint is `glab-cli:` followed by 64 lowercase hex digits. Before cache or
flight lookup the host calls `credential.gitlab_cli` with exact normalized HTTPS origin and cwd;
the helper reads the selected glab token, verifies its account, and returns only this identity.
Immediately before credentialed child launches, the helper rereads the token and checks the
fingerprint. Missing CLI, unsafe token read, failed redirect proof or changed token fail closed.
The CLI token does not cross the Rust boundary. For this helper generation an in-memory fence retains
the most recently read CLI token for each host, all in-flight request values, and every CLI token
read by an operation until that operation actually settles, including after cancellation. A
CLI-backed request also holds all still-known CLI values for its host from admission through
settlement, including while it waits for its first reread. Every provider's successful response is checked against all these values before it leaves the helper; a
match refuses the whole response. Rotation replaces the current value but does not release a value
still held by a reader. The fence admits at most 64 current hosts and 256 value holds or reserved
reads, including admission holds; it reserves capacity before reading a token
and refuses admission or a read when full.
The retained values are discarded at shutdown. A
Rust result cached before the helper first reads a particular CLI token is not rechecked against it.

Reads without a snapshot reach the selected driver, which decides whether to allow them.
Every driver call receives an explicit request context and AbortSignal. The credential value is
non-enumerable on the admitted context to avoid ordinary object inspection or spreads; adapters must
not log, format, serialize, cache or retain it beyond its operation, nor fall back to a different
account or ambient credential. Identity, including fingerprint and configured id/generation, belongs
to that operation. Unknown account must not be guessed. An adapter may report `auth.status: "unknown"`
with null account when identity cannot be verified. Before serialization or return, every string
in a complete successful credentialed result is inspected. Any occurrence of the admitted value
refuses the whole response with fixed `transport`; no partial redacted success is sent. Provider
exception messages and child stdout/stderr are never incorporated in errors or helper diagnostics.
Real adapters must capture their own process output and avoid logging sensitive values; the production
entry currently routes stray console/stdout to stderr and cannot sanitize arbitrary third-party logs.

### PullRequestDetail

`{summary, body?, headSha?, reviewers?, checks?, mergeCapabilities?}` is private to this helper.
`summary` is the summary above. `body` is a string (including empty); `headSha` is a trimmed,
nonempty string. `reviewers` is an array of summary-shaped actors, with nullable `name` and
`avatarUrl`. `checks` is an array of closed `{name, status, description, url, required?,
placeholder?}`. `name` is a trimmed nonempty string; `status` is `pending`, `action-required`,
`success`, `failure`, `skipped`, `neutral` or `cancelled`; `description` and `url` are required
nullable strings; the optional fields are booleans. `mergeCapabilities` is a closed object with
required boolean `merge`, `squash`, `rebase` and optional boolean `fast-forward`.

### ForgeProviderStatus

`forge.providers` returns an array of closed objects
`{kind, label, executable?, status, version, installHint, detail, auth}`. `kind` is a lowercase
provider identifier, `label` and `installHint` are trimmed nonempty strings, `executable` is an
optional trimmed nonempty string, `status` is `available` or `missing`, and `version` and `detail`
are required strings or null. `auth` is closed: `{status, account, host, detail, accounts?}`;
its status is `authenticated`, `unauthenticated` or `unknown`, account and host are required
nullable trimmed nonempty strings, and detail is a required nullable string. An unknown auth status
requires a null account and no accounts (or an empty accounts array). Each optional `accounts` entry
is closed: `{host, account, active, authenticated, error?, environmentVariable?}` with trimmed
nonempty string host/account, boolean active/authenticated, and optional trimmed nonempty strings
for error/environmentVariable. These fields adapt v1 discovery's useful status and account fields;
they do not assert the helper can perform discovery without an injected driver.

Errors use only the following fixed code/message pairs:

| code | message |
|---|---|
| `bad_request` | `Invalid request` |
| `unavailable` | `Forge driver unavailable` |
| `not_found` | `Pull request not found` |
| `transport` | `Forge request failed` |
| `cancelled` | `Forge request cancelled` |
| `busy` | `Forge helper busy` |
| `rate_limited` | `Forge rate limit reached` |
| `payload_too_large` | `This GitLab list is too large to load at once; narrow it with filters` |
| `origin_viewer_unavailable` | `Cursor Origin pull request lists are unavailable until the account can be verified.` |

## Trusted integration fixtures

`test/fixtures/supervised-main.ts` injects the fake. Its optional `--config '<JSON>'` argument accepts
`eventFile`, `delayMs`, `initializeDelayMs`, `initializeReleaseFile`, `crashOnGet` (boolean or PR
number), and `holdStdoutMs`. `eventFile` receives JSONL spawn, initialize, call and cancel events with
PID; call/cancel events also carry the PR number. `initializeReleaseFile` holds the initialization
response until that file exists. `initialize.fake` can seed `pullRequests` and scripted `failures`;
these seed fields and controls never activate the fake in production.

`test/fixtures/raw-main.ts --mode '<modes>'` bypasses response validation for supervisor tests. Its
comma-separated per-call modes are `wrong_identity`, `missing_updated_at`, `null_author`,
`unknown_field`, `invalid_author`, `unknown_author`, `count_negative`, `count_fractional`,
`count_overflow`, `count_max`, `null_count`, `missing_title`, `malformed_json`, `invalid_utf8`,
`oversized`, `unknown_envelope`, `wrong_id` and `valid`; the final mode repeats. Optional
`--state-file <path>` persists the call index across fixture restarts, so an invalid response can be
followed by a valid response from a replacement process. These fixtures are trusted test executables,
not production protocol extensions.

## Reference and provenance

The LF-only framing and stdout redirection are adapted from GOAT 2
`apps/engine-helper/src/main.ts`; the LF rule also follows GOAT v1
`packages/provider-pi/src/server/rpc.ts` at `25cd07b7ba5`. This slice's stateful fake is new.
GOAT v1 `packages/source-control-testing/src/fakeSourceControlDriver.ts` at `25cd07b7ba5`, lines
26–28 and 56–70, explicitly holds nothing: its default list is empty, unsupplied reads die,
and writes succeed without storing state. Its `fakeSourceControlProvider` defaults every operation
to an unexpected-operation failure (lines 76–93). The new fake is not a port of a stateful v1 fake.
Private detail fields are adapted from `packages/contracts/src/pullRequest.ts:87-122,339-346,645-689`
and `packages/source-control-core/src/server/PullRequestProvider.ts:208-225` at
`25cd07b7ba54d311791dc9ecbb012c6f181357a0`. Provider status adapts
`packages/contracts/src/sourceControl.ts:115-166` at the same pin.

### Rate-limit recovery

`rate_limited` has the fixed message `Forge rate limit reached` and may carry a positive safe
integer `retryAt` in epoch milliseconds. Provider error text never crosses the wire.

Credentialed `pr.get`, `pr.detail` and `forge.providers` requests may carry `pauses`, a closed array
of at most two `{mechanism, until}` objects, with one entry per mechanism. `mechanism` is
`primary-quota-reserve` or `rate-limit-backoff`; `until` is a positive safe integer epoch
millisecond timestamp. The helper restores active pauses under the current request's exact credential
scope before invoking the provider. The host sends a credential's stored pauses only with the first
request of each helper process for that credential; the running helper keeps its own state after that.
A recovered reserve conservatively blocks both supported GitHub resources until its deadline or until
GitHub reports the real balance: a background read refused by a recovered reserve first asks GitHub's
free `GET /rate_limit` (at most once a minute per credential), and any real quota observation replaces
the recovered one. It does not restore provider header values or arbitrary resource text.

Successful or failed credentialed responses carry `pauses` whenever the driver reports pauses: a closed
array of at most two `{identity, mechanism, until}` objects, empty when nothing is paused. Identity
contains only `provider`, `origin`, `account`, `sourceFingerprint`, and paired optional
`credentialId`/`generation`, copied from the admitted credential. It never contains `value`. The host
checks identity against the request, rejects malformed or excess updates, and replaces that
credential's stored pauses with the reported set (an empty array lifts them), keeping at most 64 active
identity/mechanism entries. Expired entries are pruned. Updates from a retired generation cannot alter
state, and a cancelled call's late answer is dropped. If the helper dies before a response is received
the host retains the last reported pauses and invents none. No pause state survives host restart.

GitHub responses also carry `quota`, a closed array of at most two
`{resource, limit, remaining, resetAtMs, restored}` objects (`resource` is `core` or `graphql`,
numbers only, `restored` true for a recovered reserve not yet seen on GitHub). The host keeps the
last report per credential for host diagnostics (`forgeQuota`) and never persists it.
