# Agent attachments and artifacts over Pen 2

Status: shipped in four pull requests, 2026-12-07 to 2026-12-08 (lane AT, #4199 to #4316). "Problem" describes the
baseline `origin/goat2` 356f01d5f9, before them.

## Problem

An agent cannot hand a file to another thread. `thread.launch`, `thread.send`, `task.create` and
`origin.report` build their input with `attachments: Vec::new()` (local send
`crates/goat2-host-core/src/core/mcp_ops.rs` `thread_send`, local launch
`crates/goat2-host-core/src/mcp/remote_dispatch.rs` `thread_launch`, local `thread.start` behind
`task.create`, the receivers `execute_remote_launch`, `handle_remote_send`,
`handle_deliver_origin_report`, and the local branch of `origin_report`), and the peer ops
`LaunchThread`, `SendThread` and `DeliverOriginReport` carry no files. `workspace.read` is UTF-8
only (32 KiB) and never forwards to a host. Remote screenshots, logs, git bundles and app bundles
were moved by hand with `pen pipe` and `scp`.

The bytes path already exists for the person's composer: `remote_attachments.rs` offers a draft to
the thread's machine over the open `/mesh/rpc` stream, sends 1 MiB chunks one at a time, checks
SHA-256 on the owner, and stores the bytes through the same `AttachmentUploads::put` as an HTTP
upload. The agent paths reuse that machinery.

## What GOAT 1 did

GOAT 1 (`origin/dev` 98ff572b9c) let `thread.launch` take pending upload ids only
(`apps/server/src/mcp/ThreadLaunchMcpService.ts:309-320`, "A new thread accepts only pending
attachment uploads"), a task result could carry `resultAttachments`
(`apps/server/src/mcp/OrchestratorMcpService.ts:1104`), and `goat_thread_send_attachments` sent the
caller's own uploads to its own thread. It had no path-based attachments, no cross-machine agent
attachment transfer and no artifact pull or push. GOAT 2 keeps `attachment.prepare_upload` +
`thread.send_attachments` unchanged and adds the path form below.


## Behaviour

### 1. `attachments` on thread.launch, thread.send, task.create (thread.start) and origin.report

`attachments` is an optional array (1 to 8) of **absolute file paths on the caller's machine**.
`thread.start` takes it too, since local `task.create` runs through it. An attachment-only
message is allowed: launch and send start a run when they carry a message or attachments (GOAT 1
`ThreadLaunchMcpService.ts:309-318`). Only a GOAT thread may attach; an outside MCP client is
refused (`attachments_need_thread`).

For each path the calling host **admits** it (section "Boundary"): inside the calling thread's
boundary, reached without any symlink or reparse point, a regular non-empty file, not secret-like,
within the size cap. Images (PNG, JPEG, GIF, WebP by extension and magic bytes) go as `image` (cap
10 MB, `ATTACHMENT_IMAGE_MAX_BYTES`); everything else as `file` (cap 50 MB,
`ATTACHMENT_FILE_MAX_BYTES`) with the MIME type inferred from the extension
(`application/octet-stream` when unknown); the name is the file name. Every path is admitted
before anything moves; one refusal refuses the call and nothing is sent. Admission keeps the open
handle, and every byte hashed or sent is read from it.

#### Order and retry contract (local and remote)

1. Validate the arguments and admit every path (opens the handles, hashes them).
2. Take a per-key in-flight guard on the sending host (`agent:<callerThread>:<key>`); a second
   concurrent call with the same key answers `busy` (retryable) instead of racing.
3. Under the guard, look up the operation's key where each path already keeps it (`input_with_key`
   for a send, `launch_receipts` / the start key for launch and `thread.start`, the report receipt for
   `origin.report`). A hit moves no bytes and answers as that path answers today: a send returns the
   first input (`deduplicated`); a launch answers its receipt (`remote_dispatch.rs` `launch_receipts`;
   a local keyed launch has one too, key `local:<caller>:<clientRequestId>`), whose fingerprint covers
   every argument but the key, attachment paths included (paths, not digests, so a retry after a file
   moved still gets its first answer), and a changed retry is `idempotency_mismatch`. A keyed local
   launch reserves its receipt on disk before anything is made (`not_available` when that write
   fails) and makes its thread under an id derived from the key, so a retry after a crash, a lost
   answer or a refused first input finds that thread and finishes what is missing (its launcher
   binding, its first input) instead of making another. The report receipt also stores the ordered
   `(name, sizeBytes, sha256)` list and a different list is `idempotency_mismatch`. Remote targets
   repeat this check on the owner (`AgentAttachmentPrepare`).
4. Move the bytes (local upload or remote transfer, below), then send the input. Upload keys are
   `<scope>.<index>.<n>`, where `scope` digests the caller thread (and, remote, the Pen-proved peer),
   the operation and its key, `index` is the file's position, and `n` moves on only when an earlier
   upload's URL expired unused. No file hash is part of a key: an upload under the same scope and index
   that already holds other bytes is `idempotency_conflict`, so changed bytes under one key never
   replace attachment identity, and two identical files in one call stay two uploads.
5. Refusal handling is the person's `send_input` contract (`commands.rs` `send_with_attachments`):
   own uploads marked by a refused input are unmarked only on a passing refusal; drafts bound by an
   input are settled by the log-aware `settle_binding`. Uploads never sent are removed by the
   upload sweep (TTL a day, as today).

#### Local target

Per file the host creates an upload **of the target thread** (`AttachmentUploads::create` with the
derived key), streams the admitted handle into `AttachmentUploads::put` (skipped when that upload
already holds the same digest), then sends the input through the same resolve-with-`mark` step as
`send_with_attachments`, keeping each path's own admission: `Msg::InputWithCeiling` for
`thread.send` (under the caller fence), `Msg::Input` for launch and `thread.start`, `Msg::Wake`
for `origin.report`. The input's `attachments` are real `ChatAttachment`s whose `blob` lives in the
receiving thread's `blobs/`. Launch and `thread.start` upload into the new thread once its card
exists and before its first input.

#### Remote target

The peer must advertise `remote_dispatch.attachments/1` (`MESH_CAP_REMOTE_ATTACHMENTS`; for
`origin.report` `remote_dispatch.report_attachments/1`); otherwise the call answers
`remote_outdated` before anything is sent or any report sequence is used. On the stream that
carries the operation the sender:

1. sends `AgentAttachmentPrepare { callerThreadId, callerRuntimeMode, op, key }`, where `op` is
   `Send { threadId }`, `Launch { correlationId }` or `Report { correlationId, remoteThreadId }`
   and `key` the operation's own dedupe key. The owner authorizes the caller for exactly that
   operation (send: `remote_write_target`; launch: `authorize_bound_peer` and the launch ceiling
   checks `LaunchThread` runs; report: the `DispatchedThread` record must match peer, correlation id
   **and** remote thread id, as `handle_deliver_origin_report` checks). If the operation already
   happened (send: the key is in the thread's log; launch: a launch receipt; report: the input key
   is in the origin's log) it answers `done` and the sender skips straight to the operation, which
   deduplicates as today. Otherwise it answers a **grant**: an owner-made id bound in memory to
   (Pen-proved peer, caller thread, op, key), expiring after 10 minutes idle, at most 4 per peer.
2. offers each file under the grant (`AgentAttachmentOffer { grant, sourceId, attachment, sha256 }`)
   and streams it (`AgentAttachmentChunk { grant, attachmentId, offset, data, last }`, 1 MiB, one in
   flight), reusing `remote_attachments`'s owner-side `Receiver` (keys, part files, `IDLE`, the
   SHA-256 check). The upload is made for the op's thread (send: the target; report: the origin
   thread) or, for a launch, in the draft area; its key is `agent-<grant scope>.<index>.<n>`, where the
   grant scope digests (peer, callerThread, op, key) and the offer names its index in the grant's
   ordered manifest (`AgentAttachmentPrepare` carries the manifest of names, sizes and digests; an
   offer that does not match its manifest entry is refused).
3. sends the operation (`SendThread`, `LaunchThread`, `DeliverOriginReport`) with `grant` and
   `attachments` (the owner's ids). The owner re-checks the grant against the operation it
   receives (same peer, caller, op and key) and accepts only uploads whose key carries that grant's
   digest: an upload made under another caller, op or key, or a draft another launch staged, is
   `attachment_not_granted`. Launch then binds the drafts to the new thread with the log-aware
   settle; send and report mark the thread's own uploads.

`grant` and `attachments` are serialized only when attachments exist, so frames to older peers are
unchanged, and every sender checks the exact capability before sending the new ops or fields.

### 2. `artifact.pull` and `artifact.push`

Both need `remote_dispatch.artifacts/1` (`MESH_CAP_REMOTE_ARTIFACTS`); an older peer answers
`remote_outdated`. Directories are refused (`not_a_file`): archive first (`tar`/`zip` into the
scratch folder). Cap: 1 GiB per artifact (`ARTIFACT_MAX_BYTES`), 1 MiB chunks.

**Pull** `artifact.pull {host, threadId, path}` copies one file of a thread on a linked host into the
caller's `artifacts/` folder and answers `{path, name, sizeBytes, sha256, host, threadId}`.

- `ArtifactOpen { callerThreadId, threadId, path }` (a read): the owner authorizes as
  `handle_remote_read_options` does (`authorize_peer_thread`, else a peer with `RemoteThreads`),
  computes the roots from that authorized thread only, admits `path` with the same boundary walk,
  hashes it from the opened handle and keeps the handle in a **session** bound to (peer, caller
  thread, thread): `{session, name, sizeBytes, sha256}`. Sessions expire after 2 minutes idle, at most
  4 per peer and 16 per host; a full table answers `busy`.
- `ArtifactRead { session, offset, len }` (a read) answers bytes read at the offset from the pinned
  handle (positional read). It never reopens the path.
- The caller writes `.<sha256>.part` in its own `artifacts/` folder (anchored, no-follow, exclusive
  create) and, when the whole length arrived, checks the SHA-256 of the part against the session's
  digest before publishing (no-replace rename; a different file under the name gets `name-N`, the
  same digest answers the existing file). A mismatch (the file changed while it was read, even with
  the same size and time) removes the part and answers `artifact_changed`. A retry that finds a part
  for the same digest resumes at its length after a new `ArtifactOpen` returns that digest; another
  digest starts over. Parts older than a day are removed by the caller's sweep. Before writing, the
  caller refuses when the volume would keep less than 10 GiB free (`disk_full`).

**Push** `artifact.push {host, threadId, path}` copies one admitted local file (up to 1 GiB) into a
remote thread's `artifacts/` folder and answers the remote path and SHA-256. Nothing is sent to the
thread's conversation; a later `thread.send` can name the path.

- `ArtifactPutBegin { callerThreadId, threadId, name, sizeBytes, sha256 }` (a write): the owner
  authorizes with `remote_write_target` (as `SendThread`), validates `name` as one component (no
  separators, no `.`/`..`, no control characters, not starting with `.`, at most 255 characters),
  `sha256` as 64 lower-case hex and the size against the cap, refuses when its volume would keep
  less than 10 GiB free, and opens a **put session** bound to (peer, caller thread, thread): at most
  2 per peer and 4 per host (`busy` past that). The part file has an owner-chosen random name
  (`.agent-put-<random>`), created exclusively and without following links in the thread's
  `artifacts/` folder (anchored).
- `ArtifactPutChunk { session, offset, data, last }`: the offset must equal the bytes received; the
  sum may never pass the declared size. On `last` the owner checks the SHA-256 of the part, then
  publishes it under the validated name (no-replace; `name-N` on a clash; the same digest answers the
  existing file).
- A session idle for 60 seconds, a digest mismatch or any refusal ends it and its part is removed
  (the session's drop removes the file); host startup and the upload sweep remove leftover
  `.agent-put-*` parts older than an hour. A dropped push starts over (bounded, not resumable); a
  pull from the other side is the resumable path for large files.

As built (PR 4): both tools require `clientRequestId` (the catalog rule for new writes) and keep a
receipt on the calling machine like a keyed remote launch: a retry with the same arguments answers
the first result, other arguments under the key are `idempotency_mismatch`, and a pull that did
not finish continues from its part. A read session also ends once its last bytes were read, so a
peer's next pulls never wait for its idle expiry. Leftover parts are swept when their folder is next
used (a put session's part is removed when it ends). The free-space check is skipped where the
platform cannot measure it (Windows today). On Windows the `artifacts/` folder and its files are
checked, then opened by name (the documented residual of `files::anchored`).

### Boundary (shared by both features)

A thread's roots are:

1. Its resolved cwd (workspace or worktree), unless that is a filesystem or drive root, the user's
   home folder itself or a temp root (`/tmp`, the system temp folder): those are too broad to count (a project folder inside one counts).
2. Its own thread folder `<data>/threads/<thread>` (so `blobs/` and `artifacts/` too), except the
   host's own state at its top: `goat.jsonl` and its `goat.*` segments, `card.json`, `assets.json`,
   `uploads.json`, `uploads/`, `checkpoints/`, `terminal-sessions.json`, `store.lock` and every dot
   name (temp files and markers), compared lower-case with trailing dots and spaces dropped
   (`permission_denied` / `attachment_host_file`; on Windows checked again on the opened handle's
   real path). Fixed 2026-12-10: the refusal always said "thread folder" but only `blobs/` and
   `artifacts/` were roots, so a file copied there as told was refused.
3. Its `GOAT_SCRATCH` folder (`resolve_thread_scratch_dir`), when the thread has a worktree.

Each root is held open once per admission (Unix `files::anchored::hold_root`, Windows a directory
handle opened with `FILE_FLAG_BACKUP_SEMANTICS`) and that handle is used for the whole walk. Before
it is trusted, the held root's real location is checked: the thread folder must be exactly
`<real data>/threads/<its own id>` (a thread folder that is a link, even to a sibling thread's
folder, is dropped), the scratch folder inside the real scratch root,
and a workspace root must not be too broad (above), must not be secret-like (below) and must not lie
in a GOAT data folder (`~/.goat`, `~/.goat2`, `~/.goat2-dev`, this host's data dir) except its
managed `worktrees/`. A root that now resolves anywhere else is dropped (fail closed), so swapping a
root or one of its ancestors for a symlink before it is held cannot widen the boundary.

A raw path must be absolute, without `.`/`..` segments or control characters, and lexically inside a
root (the root's own spelling or its held real path). Then:

- **Unix**: every component below the held root is opened relative to the previous handle with `O_NOFOLLOW`
  (`open_dir_at`, `open_file_at`). Any symlink on the way is refused (`attachment_symlink`), so an
  ancestor swapped for a symlink after the check cannot redirect the open. Symlinks are never
  followed, including ones that point inside the boundary (copy the file instead).
- **Windows**: the file is opened with `FILE_FLAG_OPEN_REPARSE_POINT`; a handle that is a reparse
  point is refused; the real path of the **opened handle** (`GetFinalPathNameByHandleW`, verbatim
  prefix stripped) must lie inside a root's real path, so a junction or symlink anywhere on the way
  that leads out is refused whatever happened between the check and the open. File identity is the
  handle itself (volume serial and file index when compared).
- The opened handle must be a regular file of 1 byte or more within the cap.
- Secret-like paths are refused (`attachment_secret_path`), checked on the components below the root
  and on the handle's real path: any component `.ssh`, `.gnupg`, `.aws`, `.kube`, `.docker`,
  `.azure`, `.password-store`, `Keychains`, `keyrings`, `.git`, or `.config/gh`, `.config/gcloud`,
  `.config/git` (the clone policy's `DENIED_HOME_CREDENTIAL_STORES`, matched anywhere); file names
  `.env` and `.env.*` (except `.env.example`, `.env.sample`, `.env.template`), `.netrc`,
  `.git-credentials`, `.npmrc`, `.pypirc`, `id_rsa*`, `id_dsa*`, `id_ecdsa*`, `id_ed25519*`; and
  extensions `.pem`, `.key`, `.p12`, `.pfx`, `.jks`, `.keystore`, `.kdbx`, `.ppk`, `.keychain`,
  `.keychain-db`. Case-insensitive on macOS and Windows.
- No `\\?\` verbatim prefix ever reaches a name, a message, a log or a peer: paths are shown with
  `dunce`-style simplification. Nothing in these features spawns a process.

The boundary stops accidental leaks and stops a peer from asking for files outside the thread it
may read; it is not a sandbox against the local agent, which runs with its thread's runtime mode.

Refusals (code / reason): `invalid_params` (relative path, more than 8), `not_found` /
`attachment_not_found`, `permission_denied` / `attachment_outside_boundary`, `permission_denied` /
`attachment_host_file`, `permission_denied` /
`attachment_symlink`, `permission_denied` / `attachment_secret_path`, `invalid_request` / `not_a_file`
or `empty_file`, `invalid_request` / `payload_too_large`, `conflict` / `idempotency_conflict`,
`resource_exhausted` / `busy`, `failed_precondition` / `remote_outdated`, `permission_denied` /
`attachment_not_granted`. Messages name the file name only, never contents.

### Not in scope

- Task result attachments on `task.read` / `task.wait` (GOAT 1 `resultAttachments`,
  `OrchestratorMcpService.ts:1103-1104`): report attachments arrive on the origin thread's wake input
  and are readable there with `thread.read`; projecting them onto task results is a follow-up.
- Directories, and files above the caps.

## Contracts

- `goat2-contracts` `mcp_ops.rs`: `ThreadStartMcpInput.attachments: Option<Vec<String>>` (optional;
  TypeScript and schema regenerated).
- `goat2-host-api` `mcp_args.rs`: `attachments: Option<Vec<String>>` on `ThreadSendArgs`,
  `ThreadLaunchArgs`, `TaskCreateArgs` (PR 1) and `OriginReportArgs` (PR 3); `ArtifactPullArgs`,
  `ArtifactPushArgs` (PR 4). Additive and optional.
- `goat2-host-mcp-catalog`: `thread.send`, `thread.launch`, `task.create`, `thread.start` (PR 1) and
  `origin.report` (PR 3) gain `attachments`; `artifact.pull` and `artifact.push` (PR 4, capability
  `threads.remote`); the catalog/args parity tests cover them.
- `goat2-host-peer` `rpc.rs`: `grant: Option<String>` and `attachments: Vec<ChatAttachment>` (both
  omitted when empty) on `SendThread`, `LaunchThread` (PR 2) and `DeliverOriginReport` (PR 3); new ops
  `AgentAttachmentPrepare`, `AgentAttachmentOffer`, `AgentAttachmentChunk` (PR 2), `ArtifactOpen`,
  `ArtifactRead`, `ArtifactPutBegin`, `ArtifactPutChunk` (PR 4). In `is_agent_write`: Prepare, Offer,
  Chunk, PutBegin and PutChunk are writes; Open and Read are reads. All need `PeerCapability::RemoteDispatch` in
  `required_peer_rpc_capability`. Caps `MESH_CAP_REMOTE_ATTACHMENTS`,
  `MESH_CAP_REMOTE_REPORT_ATTACHMENTS`, `MESH_CAP_REMOTE_ARTIFACTS` join `OUR_CAPS` in the PR that lands
  their receiver, each with a host-handler test.

## Rollout

| PR | Scope | Flag |
|---|---|---|
| 1 (wp1) | admission, args, catalog, local send/launch/thread.start/task.create, docs | local only; a remote target with attachments answers `remote_outdated` |
| 2 (wp2) | prepare/offer/chunk, remote launch/send/task.create | `remote_dispatch.attachments/1` |
| 3 (wp3) | origin.report local + remote | `remote_dispatch.report_attachments/1` (separate: `DeliverOriginReport` is `deny_unknown_fields`, so a PR 2 peer is never sent the field) |
| 4 (wp4) | artifact.pull / artifact.push | `remote_dispatch.artifacts/1` |

## Tests (failing first)

- A1 `thread.send` with a PNG to a local child: the child's `InputAccepted` carries one image whose
  blob's SHA-256 equals the source file's; the same for `thread.launch` and `task.create` with a file;
  a keyed retry moves nothing and answers `deduplicated`; same key with other bytes after a refused
  send is `idempotency_conflict`.
- A2 remote `thread.launch` and `thread.send` with a file through the in-process two-host harness
  (as `remote_attachments` tests): the thread's `blobs/` holds the bytes, hash matches; a lost
  operation answer retried answers `done` at prepare and moves nothing; a draft staged under one
  caller's grant offered in another caller's `LaunchThread` is `attachment_not_granted`.
- A3 `origin.report` with a screenshot, local launcher and remote origin; a report grant with a
  wrong remote thread id is refused.
- A4 `artifact.pull` of 50 MB through the harness; a pull dropped after N chunks resumes from the
  part; a source rewritten with the same size and time during a pull answers `artifact_changed`;
  session table full answers `busy`; `artifact.push` 50 MB lands in `artifacts/`; a name with a
  separator, `..` or a leading dot is refused; a third concurrent put from one peer is `busy`; an idle
  put session's part is gone after the timeout.
- A5 refusals: outside path, a symlink component (and an ancestor swapped to a symlink between check
  and open, through the anchored walk's test seam), `.env`, `id_ed25519`, `.git/config`, over cap,
  empty file, peer without the capability (`remote_outdated`, nothing sent).
- A6 Windows: the handle-path check and verbatim stripping (`cfg(windows)` tests run on the Windows
  cross-check; a pure string test everywhere); no process is spawned.
- A7 `cargo test` of touched crates, `cargo clippy -D warnings`, `pnpm -r typecheck`,
  `pnpm check:ratchets`.
