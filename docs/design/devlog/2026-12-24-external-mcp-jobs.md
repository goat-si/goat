# External MCP jobs (Phase 3 Lane 3A)

Status: built and reviewed, in #7302 together with the web half. Base `0c1534da02` (`goat2`).

## Goal

An outside MCP client (a coding agent that calls this host's MCP server with a client token) starts threads that have
no calling thread. Today they land loose in the sidebar. They are now grouped into an **external job**: a small
record with a title, an origin client and live counts. A job is not a thread. It has no `goat.jsonl`, no card, no
runtime mode, no children budget, and it grants nothing.

## Where things live

| Part | Place |
|---|---|
| Wire types | `crates/goat2-contracts/src/external_job.rs`, frames in `subscribe/*`, generated TS and schemas |
| Store (`<dataDir>/external_jobs.sqlite`) | `crates/goat2-host-ports/src/external_jobs/`, opened with `ExternalJobStore::shared(data_dir)` as `ThreadGroupStore::shared` is |
| Grouping rules, counts, detail | same module, pure functions over the store and the cards |
| MCP tools, launch binding | `crates/goat2-host-mcp-dispatch/src/mcp/external_jobs.rs` |
| Header hints, policy, initialize name | `crates/goat2-host-mcp` |
| Frames | `crates/goat2-host-ws/src/ws/external_jobs.rs` |
| CLI | `crates/goat2-host-cli` |

`crates/goat2-host-core/src` gains no production line. The card fields are written with `thread.changed`, folded in
`goat2-thread-store`. The one edit there is four strings in the test table `instructions_catalog_groups_tests.rs`: the
catalog check requires every tool path in it. The coordinator approved those four lines on 2026-12-25.

## Contract

```ts
type OriginClient = {
  key: string;            // "oc_" + 32 hex. Opaque. Compare for equality only.
  label: string;          // the token's display name
  kind: "claude_code" | "codex" | "cursor" | "gemini" | "opencode" | "other" | string; // icon only
  agentHint?: string;     // display only
  transport: "mcp" | "cli" | string;
};
type ExternalJob = {
  jobId: string;          // "job_" + 32 hex
  jobKey: string;
  grouping: "explicit" | "session" | "branch" | "default" | string;
  title: string;
  originClient: OriginClient;
  projectId?: string; repo?: string; branch?: string;
  createdAt: string; updatedAt: string; archivedAt?: string;
  active: boolean;        // runningThreads > 0 || needsYouThreads > 0
  totalThreads: number; runningThreads: number; needsYouThreads: number;
  doneThreads: number; failedThreads: number; unreadThreads: number;
  unavailableThreads?: number; // on another machine, card not held here now; only totalThreads counts them too
  prCount: number; artifactCount: number;
};
type ExternalJobDetail = {
  job: ExternalJob;
  activeThreads: ThreadCard[]; activeTruncated?: boolean;       // running or needs you, at most 200
  completedThreads: ThreadCard[]; completedNextCursor?: string; // 25 a page, newest first
  pullRequests: { threadId: string; machine?: MachineRef; pullRequest: ThreadCardPullRequest }[]; // at most 100
  artifacts: ArtifactRecord[];                                  // at most 100
};
type ExternalJobListPage = { jobs: ExternalJob[]; total: number; nextCursor?: string };
type ExternalJobActionResult = {
  jobId: string; affected: number;
  failed?: { threadId: string; machine?: MachineRef; message: string }[];
};
// ThreadCard gains two optional fields: originClient?: OriginClient; externalJobId?: string
```

`host_status.externalJobs: true` (capability `external_jobs/1`). Absent or false: send none of these frames.

| Client frame | Answer |
|---|---|
| `subscribe_external_jobs {subId}` | `external_jobs` frames, ended with `unsubscribe` |
| `external_job_list {reqId, state: "active"\|"past"\|"archived", cursor?, limit?}` | `command_result` with `value.externalJobList` (25 by default, 100 at most) |
| `external_job_detail {reqId, jobId, completedCursor?}` | `value.externalJobDetail`. With `completedCursor` only `job` and `completedThreads` are filled |
| `external_job_mark_read {reqId, clientRequestId, jobId}` | `value.externalJobAction` |
| `external_job_stop_running {reqId, clientRequestId, jobId}` | `value.externalJobAction` |
| `external_job_archive {reqId, clientRequestId, jobId, archived}` | `value.externalJobAction` |

Host frame: `external_jobs {subId, active: ExternalJob[], activeTotal, pastTotal, archivedTotal,
changedJobIds: string[]}`. Every frame replaces the last one (at most 200 active jobs, 250 ms coalescing).
`changedJobIds` tells an open dashboard or a loaded past page to ask again. It is empty on the first frame of a
subscription, so a client that reconnects asks again for everything it has open. No child card is ever in the frame.

A job with a running or waiting thread is `active`, archived or not. `past` and `archived` hold only jobs with neither.
A new launch into an archived job clears `archivedAt` in the same transaction. Archiving a job archives no thread.

`projectPage` `initial` and `next` gain `foldExternalJobs?: true`: quiet job threads are then neither sent in the first
answer nor counted in their project's page. A client that hides job threads relies on a card's `externalJobId` always
naming a job in `active`, `past` or `archived`, so a job is dropped only after its last thread is gone, and a missing record
is rebuilt from the cards.

An unknown job answers `not_found` / `job_not_found`.

Needs-you requests stay on the threads: a client reads them from `activeThreads` (`needsYou`, `openAsks`) and answers
with the existing `resolve_request` for that thread and machine. A job answers nothing.

### MCP tools

`thread.launch` gains optional `parentThreadId`, `jobId`, `jobKey`, `sessionKey`, `jobTitle`, `agent`, for outside
clients only. A thread that passes one gets `invalid_params`. The answer gains `job?: {jobId, title, grouping}`, absent for a nested thread and when the store is
unavailable, and `parentRefused?: string` (below).

- `job.create {title, clientRequestId, jobKey?, projectId?, repo?, branch?, agent?}` returns the job. The same `jobKey` returns the same job.
- `job.list {state?, cursor?, limit?}`, `job.read {jobId, completedCursor?}`: the caller's own jobs only, with threads in
  the bounded shape `thread.list` uses.
  The job's pull requests are listed; its artifacts are only counted, since a client token cannot list artifacts.
- `job.stop_running {jobId, clientRequestId}`: each running thread through the same path as `thread.interrupt`. A thread on
  another machine whose card this host does not hold is named in `failed`, here and in the app's stop.

Both writes need `clientRequestId`, the catalog's rule for a new write: a repeat answers the first result.

All four need an outside client. Reads need `orchestration:read`, writes `orchestration:operate`. They are found with
`goat_describe` and are not in the resident tool list (`prompt-budget` does not move).

### Command line

`goat2 dispatch <message> [--title] [--cwd] [--host] [--agent] [--session] [--key]` is `thread.launch` over the local
`/mcp` as the client whose token is in `GOAT_CLIENT_TOKEN` (never a flag, so it is in no process list). Without the
flags, `GOAT_CALLER_AGENT` names the agent and `GOAT_CALLER_SESSION` the session. It sends `x-goat-transport: cli`.

## Grouping (first match wins)

1. `parentThreadId`: the thread is shown under that thread with the rules of `thread.organize` reparent (the parent must
   be readable, on this machine, within the client's runtime mode ceiling; `orchestration:read` is required). It is
   checked before the thread is made, and with a remote `host` it is refused before anything is sent. The move itself runs
   after creation and before the first input. When it is refused then (the parent was archived meanwhile), the thread
   joins its automatic job, starts, and the answer says why in `parentRefused`. A nested thread has no job.
2. `jobId` (must be the caller's), else `jobKey`, else `sessionKey`.
3. The session header of a local client (`x-goat-session`), else the same token with the same repository and branch, when the
   job's last dispatch was at most 2 hours ago. The window slides.
4. The token's default job, `<label> · General`.

`grouping` is part of the unique key, so an explicit key can never name an automatic job. Selection and insert run in
one `BEGIN IMMEDIATE` transaction, so two launches at once make one job. A job is made with its first thread: a refused
launch leaves no empty job. A thread that already has a job keeps it, so a retried launch never moves.

## Security

- **Isolation.** `key = "oc_" + first 32 hex of HMAC-SHA256(secret, namespace || 0x00 || tokenId)`.
  `secret` is 32 random bytes made once per store, so the key cannot be tested against a guessed token id and differs on
  each host. `namespace` separates local tokens from Remote MCP grants. Every MCP query carries `WHERE origin_key = ?`.
  Another token's job and a job that does not exist give the same answer.
- **Hints are display only.** `agent`, `x-goat-agent` and `clientInfo.name` are clamped to 64 characters, stripped of
  control characters and scrubbed of client tokens. They are read by no authorization, origin key or grouping code.
  `agent` is left out of the launch fingerprint.
- **A job is not authority.** Launch, stop and nesting keep their present checks.
- **Pen 2.** The launch frame is unchanged, so an older peer decodes what it decodes today. The launching host keeps
  `(job, machine, thread)` for remote threads and puts the two card fields on the relayed card where every remote card
  enters (`goat2-mesh` `MachineCards::changed`). What a peer sends in them is dropped there and in relayed thread frames,
  so a card's `externalJobId` always names a job of the host that served it, and a peer cannot place a thread in a job here.
- **Limits.** 1000 jobs a token. At the limit empty jobs go first, then `job.create` and a launch with a new `jobKey` answer
  `limit_reached` before anything is made, and an automatic launch goes to the default job. A job with a thread on another
  machine counts as in use, since only that machine knows whether the thread is gone.
- A store that does not open never blocks a launch: the thread starts without a job and the host logs it. An explicit
  `jobId` or `jobKey` then answers `not_available` before anything is made.

## Tests first

(a) explicit key, session, repository and branch inside and outside the window, default bucket, two launches at once;
(b) two tokens with one `jobKey`: two jobs, no cross read, list or stop; (c) a hint naming another client, scope or mode
changes no decision; (d) a job makes no thread, folder or log; (e) detail: pull requests, artifacts, active threads, 25 a
page; (f) the Pen 2 launch frame is unchanged for an outside client, a peer's `externalJobId` is dropped, a card without
the fields decodes.

## Found while building

- The shared store map holds weak references. With nothing else holding the store, the name a client gave at `initialize`
  was gone at its launch. The names now live outside the store, and the router holds the store open.
- The launch is planned after the keyed receipt is read, so a finished launch repeated later still answers its receipt
  when its parent has been archived since. A retry whose thread exists and whose parent is refused now finishes in its
  automatic job with `parentRefused`.

## Audit

Plan and security audit, Opus 5.6 at high effort, round 1: FAIL with two P1, nine P2 and one P3 group. Token isolation and
zero host-core growth held.

| Finding | Resolution |
|---|---|
| P1 archived jobs undefined for new and active work | The rules after the frame table. `archivedTotal` added. |
| P1 `parentThreadId` with a remote host, or refused after creation | Refused before sending; otherwise the automatic job and `parentRefused`. |
| P2 card fields cross Pen 2 with the cards feed, and relayed thread frames leak a peer's value | Dropped on arrival in both paths. |
| P2 one place for the remote overlay, and a card that arrives before its binding | `MachineCards::changed`, and the held card is applied again once the binding is stored. |
| P2 new arguments change launch fingerprints | Absent arguments are not serialized; `agent` is left out. |
| P2 header hints lost on keyed calls | Carried into the spawned call with the grant. |
| P2 `clientInfo.name` is gone at launch | The last name is kept in memory for each token, for display. |
| P2 a recovered launch can change jobs | An existing binding wins. |
| P2 changes missed while disconnected | Stated for the first frame. |
| P2 counts can disagree with the detail | `unavailableThreads`. |
| P2 a Remote MCP label shows the grant id | The label is `Remote MCP`. |
| P3 key encoding, title clamp, artifact scope, MCP card shape | HMAC, clamped at 120, this machine only, `card_json`. |

## Code review

Security and code review of `752f57f6d9`, Opus 5.6 at high effort: PASS, no P0 or P1, four P2 and four P3. All are fixed on this
branch except one part of the first, which is the documented limit above.

| Finding | Resolution |
|---|---|
| P2 a new `jobKey` at the job limit lost its job without a word | Refused before the thread is made; a thread already made goes to the default job. |
| P2 a stop skipped threads of other machines whose card is not held | Named in `failed`. |
| P2 `job.read` returned artifact records the token cannot list | Only `artifactCount`. |
| P2 the feed and lists folded cold logs | Counted from the card index, in one read for all jobs. |
| P3 a peer's own `job` value reached the caller | Removed from the peer's answer. |
| P3 a bad ancestor line was found after creation | The move's own walk runs before creation too. |
| P3 the repository of a remote launch was kept as sent | Cleaned and cut like every shown text. |
| P3 missing tests, and a deferred transaction | Tests added; transactions are `IMMEDIATE`. |

The full library run then found catalog rules the targeted tests did not: the size limits of a listed tool and of a full
description, and the required key of a new write. `thread.launch` keeps one shared description for the six arguments, its guide
is shorter with the same facts, and `job.create` explains the grouping.

## Merge with descendant pages

`goat2` gained `foldDescendants` (#7292) while this was in review. Both folds can be asked for together: `foldExternalJobs`
also applies to the root pages of a `foldDescendants` subscription, and one test runs both ways. This merge came after the code
review, so the review did not read it.

## Merge with the mobile apps and newer `goat2` (2026-12-25)

- `archivedPages` (#7293), `foldDescendants` (#7292) and `foldExternalJobs` can be asked for together, and one websocket
  test does so.
- A launch with the `snapshot` workspace (#7311) is grouped with the branch of the checkout that it copies.
- The mobile apps (#7319) landed first. The iOS switches over `FfiHostFrameRouteKind` and `FfiHostFrameDomain` have the
  `external_jobs` case, the Android list of frame types names it, and both count tests expect 90. Both apps read the frame
  by its type before that router, so no screen changes.
- The origin hash is keyed once when the store opens, and a key that cannot be used is an error there. The keys are the same.
- Newer text in `thread.launch` put its full description over 7,500 B. One example that another one covers and two repeated
  sentences are gone.

### Host changes after the security review

The review read `752f57f6d9`. The difference in the job store, the job tools, the websocket handlers and the MCP policy was
read again on the merged branch. It holds the fixes of the review's own findings, the `snapshot` case and the hash above.
None of it widens what a token can read or do. This was the author's reading, and no second independent review was made.

## Known failures that are not from this change (macOS)

- `remote_launch_with_github_repo_bootstraps_bare_repo_without_project_registration` compares a `/private/var` path with a
  `/var` one.
- Seven `mcp::stdio_pool` tests use the GNU `\|` in a `sed` pattern, which the macOS `sed` does not know.
