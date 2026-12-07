# Agent attachments and artifacts over Pen 2 (lane AT)

## Goal
Agents attach local files and images to `thread.launch`, `thread.send`, `task.create` and
`origin.report`, on this machine and on linked machines, and pull or push artifacts between linked
hosts, without SSH or scp. Design: [agent-attachments.md](../agent-attachments.md).

## Baseline & Audit Evidence
Baseline `origin/goat2` 356f01d5f9 (2026-12-07). Inferred from reading code at that SHA:
- Every agent input builder passes `attachments: Vec::new()`: `crates/goat2-host-core/src/core/mcp_ops.rs`
  `thread_send` and `thread_start`; `crates/goat2-host-core/src/mcp/remote_dispatch.rs` `thread_launch`,
  `origin_report` (local branch), `execute_remote_launch`, `handle_remote_send`,
  `handle_deliver_origin_report`.
- `crates/goat2-host-peer/src/rpc.rs` `LaunchThread`, `SendThread` and `DeliverOriginReport` carry no
  files and are `deny_unknown_fields` (a new field needs a capability flag).
- The person's composer path already moves bytes between machines:
  `crates/goat2-host-core/src/mcp/remote_attachments.rs` (offer, 1 MiB chunks, SHA-256, `Receiver`), gated
  by `ui_thread_control.attachments/1` and `PeerCapability::ControlThreads` (full peers only).
- GOAT 1 (`origin/dev` 98ff572b9c): `thread.launch` took pending upload ids only
  (`apps/server/src/mcp/ThreadLaunchMcpService.ts:309-320`); no path attachments, no artifact transfer.

## Decisions
- Paths, not upload ids: the calling host admits each path against the calling thread's boundary
  (workspace or worktree, its `blobs/` and `artifacts/`, its `GOAT_SCRATCH`), refuses secret-like files and
  over-cap sizes, and reads every byte from one no-follow handle.
- Local targets bind through `AttachmentUploads` exactly as the person's `send_input` does.
- Remote targets use new agent ops (`AgentAttachmentOffer`/`Chunk`, `RemoteDispatch` capability) over the
  existing `Receiver`; remote launch stages drafts. Flags: `remote_dispatch.attachments/1`,
  `remote_dispatch.report_attachments/1`, `remote_dispatch.artifacts/1`.
- Four PRs: local + contract; remote launch/send/task; origin.report; artifact pull/push.
- Lane OW (`goat2_origin_wake_noise`) also edits `remote_dispatch.rs`; hunks agreed 2026-12-07, the second
  lander rebases.

## Branches & Commits
- `goat2_agent_attachments` from 356f01d5f9, rebased on 68f5a78de6 before code.
- PR 1 (wp1): admission module `crates/goat2-host-assets/src/assets/agent_files.rs`; host side
  `crates/goat2-host-core/src/mcp/agent_attachments.rs`; `commands.rs` `send_with_agent_attachments`;
  wiring in `mcp_ops.rs` (`thread_send`, `thread_start`) and `remote_dispatch.rs` (`thread_launch`,
  `task_create`); `ThreadStartMcpInput.attachments` (contracts + regenerated TS/schema); args and catalog.

## Verification (PR 1, observed 2026-12-07 on the branch)
- `cargo test -p goat2-host-assets --lib agent_files`: 9 passed (boundary, link at/below the root,
  root swapped for a link before it is held, secrets, empty, cap, image sniffing, verbatim prefixes).
- `cargo test -p goat2-host --test core_behaviour agent_attachments`: 3 passed (A1 image sha256 match and
  keyed retry, thread.start and attachment-only launch, A5 refusals). Failing first: with the uploads
  withheld from the send, A1 failed (`left: 0, right: 1`).
- `cargo test -p goat2-contracts -p goat2-host-api -p goat2-host-mcp-catalog -p goat2-host-mcp
  -p goat2-host-assets`: green after adding `attachments` to the registry/struct parity test.

## Audit
- Terra plan review r1 FAIL (5 P1, 3 P2) and r2 FAIL (1 P1, 2 P2), all folded into the design: held-root validation and component-wise no-follow open, owner grants bound to peer/caller/op/key with a file manifest, pinned read sessions for pull, bounded put sessions for push, guard-then-dedupe retry order. The PR 1 code review re-checks the r2 P1 in code.

## PR 1 review (terra, thread AT PR1 code review)
- r1 FAIL: P1 sibling-thread roots (fixed: blobs/ and artifacts/ must resolve inside the caller's own
  thread folder); P1 workspace swapped for a link before canonicalization (rebutted: only a local writer
  of the parent folder can do it, outside the boundary's threat model; accepted in r2); P1 local
  thread.launch keyed retries (fixed: receipts, guard, drafts uploaded before the thread exists); P2
  re-admission before dedupe (fixed: refusals answered after the keyed lookup).
- r2 FAIL: P1 crash between creating the thread and writing the receipt (fixed in 51bfeba0e4: a keyed
  local launch reserves its receipt on disk first, refuses when that write fails, and makes its thread
  under an id derived from the key; a retry finishes the same thread). Failing first: the three
  recovery tests in crates/goat2-host-core/src/mcp/remote_dispatch_launch_recovery_tests.rs failed on
  the pre-fix file and pass after. P2 fingerprint by path, not digest: documented in the design (a
  retry after a file moved keeps its first answer).

## Base failures seen on the branch (not from this lane)
- goat2-host-core control_extended settings_schema_matches_host_settings_and_control_allowlist,
  goat2-host control_cli and mcp_control_extended: `lanConnections` is in HostSettings (#4155) but not
  in SETTINGS_SCHEMA (crates/goat2-host-core/src/mcp/control_extended.rs at origin/goat2 1d1d13cd51);
  inferred from source, this lane touches no settings code.
- goat2-host bot_runtime: 5 timing tests failed once while other builds loaded the machine and passed
  on the next full run.

## PR 1 landed
- #4199 squash 3e56b85162 (exact branch diff, 43 files). CI on the head: Fast Rust, Fast TS, Windows
  check, Repo Hygiene, PR Fast Gate pass.

## PR 2 (wp2): remote launch/send/task.create
- `remote_dispatch.attachments/1`: `AgentAttachmentPrepare` (owner authorizes the exact operation, answers
  done from its own dedupe record, or a grant bound to peer/caller/op/key/manifest), `AgentAttachmentOffer` /
  `AgentAttachmentChunk` over the existing Receiver (thread uploads for a send, drafts for a launch, keys
  `agent-<scope>.<index>.<n>`), `grant` + `attachments` on `SendThread` / `LaunchThread` (omitted when empty),
  checked at consume (`attachment_not_granted`). Senders refuse an older peer with `remote_outdated` before
  any frame.
- Review r1 (ba6e5b22ec) FAIL, 4 P1: fixed in e998375d87 (one grant scope per launch key across
  attempts, owner reservation before a thread with an id derived from the key, per-index manifest check at
  consume, `idempotency_conflict` on changed bytes under a key, `log_unreadable` fail-closed).
- Review r2 (e998375d87) FAIL, 4 P1, fixed in the next commit:
  - sender: a keyed remote `thread.launch` / `task.create` keeps its own receipt (`sent:<caller>:<key>`,
    fingerprint of every argument but the key, paths included), checked before files are read: other
    paths or no files are `idempotency_mismatch`, a finished launch answers again even if its file changed.
  - owner: every receipt, pending too, fixes the key's fingerprint; the reservation stores the manifest
    digest, a recovery must name the same files, and the final receipt keeps that digest; Prepare
    compares pending receipts as well.
  - grants: a peer at 4 grants loses only one unused for 2 minutes; otherwise Prepare answers `busy`
    (retryable) and no transfer in progress is broken.
  - Tests: agent_files_tests (7, incl. pending receipt with changed title/message, retry without files,
    Prepare-then-recover keeping the digest, busy fifth grant), remote_dispatch_pen2 agent_attachments
    (changed bytes at the same path replay; other path / no files mismatch). Pass: goat2-host-core
    mcp::remote_dispatch 39, remote_dispatch_pen2 88, remote_attachments_pen2 9.

## Open
- PR 4 artifact transfer (wp4): local review, then the PR.

## PR 3 landed
- #4278 squash 1fcdc7f21a. Fast CI on head a8d45b2f12: Fast Rust, Fast TypeScript, Windows check,
  PR Fast Gate, Repo Hygiene pass. Missed: goat2-host-mcp `registry_schema_fields_match_structs` keeps
  its own `origin.report` field list and failed on the new `attachments` (fast CI checks, it does not
  run that crate's tests); fixed forward in PR 4.

## PR 4 (wp4): artifact.pull / artifact.push
- `remote_dispatch.artifacts/1` (`MESH_CAP_REMOTE_ARTIFACTS`): `ArtifactOpen` / `ArtifactRead` (reads),
  `ArtifactPutBegin` / `ArtifactPutChunk` (agent writes, brain-fenced), 1 MiB chunks, 1 GiB cap.
- Owner (crates/goat2-host-core/src/mcp/artifact_transfer.rs, a child module of remote_dispatch): Open
  authorizes like a remote thread.read (launcher binding, else a full peer), admits the path inside
  that thread's boundary (`admit_in_thread`, same walk as attachments), hashes it from the opened
  handle and pins the handle in a read session (2 min idle, 4 per peer, 16 per host; ends after its
  last bytes). Put authorizes like SendThread, validates a one-component name, size and digest, keeps
  10 GiB free, writes an owner-named `.agent-put-*` part in the thread's `artifacts/` (anchored on
  Unix), publishes no-replace (`name-N`; same bytes answer the existing file) after the digest check;
  a session's end removes its part (60 s idle, 2 per peer, 4 per host).
- Caller: keyed receipts (`pull:` / `push:` namespaces of the sender launch receipt); pull writes
  `.<sha>.part` in its own `artifacts/`, resumes it, checks the digest before publishing
  (`artifact_changed` removes the part); push streams the admitted handle.
- MCP: catalog/artifact_transfer.json (name agreed with lane ART-A), host-api args, ports trait, router
  arms, Antigravity allowlist, bundled docs.
- Tests: remote_dispatch_pen2 `artifacts` (A4 50 MB pull, keyed replay and mismatch, resume from a
  correct 7 MiB part, wrong part -> artifact_changed then whole copy, outside / .env / folder refused,
  full peer reads another thread, 50 MB push, same bytes -> same file, other bytes -> upload-2.bin,
  hidden name refused, no part left; older peer -> remote_outdated with 0 frames); artifact_transfer
  unit tests (names, no-replace publish, linked artifacts/ refused, pinned read handle, session bounds,
  put part removed on end).
- NOT RUN: full `cargo test -p goat2-engine-acp` (a test there ran over 9 minutes and was stopped; the
  allowlist tests pass); Windows locally (CI Windows check).
- Local review r1 (d5eb708c44, gpt-6.1-terra) FAIL, 3 P1 + 2 P2, fixed:
  - keys reserved before anything moves (the reserve call was missing) and pinned to the bytes of the
    first attempt (`SentLaunch::pin_digest`): other arguments are `idempotency_mismatch`, other bytes
    under a reserved key `idempotency_conflict`, also after a failure or lost answer;
  - the destination `artifacts/` is walked from the data folder component by component without
    following links (a link at `threads`, the thread's folder or `artifacts` is refused);
  - parts are created read-write, hashed through their own handle (not by name, not from the chunks)
    and the published entry must be that same inode (a part swapped for a link or another file is
    removed and refused). Residual: a same-user process can still rewrite that inode in place after the
    check, as any file of a thread folder;
  - P2: idle put sessions are ended by a reaper task while any is open; one pull per digest part.
  - Tests: a_thread_folder_that_is_a_link_is_refused, a_part_swapped_before_publishing_is_refused,
    a_transfer_key_is_reserved_with_its_arguments_and_bytes; pen2: a failed pull keeps its key.
- Local review r2 (0c52675b3d) FAIL, 3 P1 + 1 P2, fixed (last round; landed on these proofs):
  - publish: the part must be the hashed handle's file before it gets a name (identity checked
    first), Linux links the handle itself through `/proc/self/fd` (`anchored::link_fd_at`), other
    systems link by name and check the entry again; Windows compares volume serial and file index
    (`GetFileInformationByHandle`). A same-user writer able to swap the part could equally write the
    final name itself, so the short name-link window on macOS/Windows adds no capability;
  - a digest pin whose write failed is taken back in memory (a retry pins again);
  - owner receipts: `ArtifactPutBegin` carries the caller's key; the owner records each published push
    by `<peer>:<caller>:<key>` (`artifact_puts`) and answers a retry with that file (or
    `idempotency_conflict` for other bytes), never by scanning names;
  - P2: a pull resumed from a whole part reads its last byte so the owner ends that session.
  - Tests: a_pin_that_cannot_be_written_is_taken_back, a_push_key_answers_the_file_it_published_even_when_names_changed
    (first push lands as out-2.log, out.log removed, retry answers out-2.log with no second copy),
    pen2 five whole-part resumes in a row never `busy`.

## PR 2 landed
- #4231 squash 7b874842ed. Fast CI on head 10000b5257: Fast Rust, Fast TypeScript, Windows check,
  PR Fast Gate, Repo Hygiene pass.

## PR 3 (wp3): origin.report attachments
- `OriginReportArgs.attachments` (paths), catalog + bundled docs; `remote_dispatch.report_attachments/1`
  (`MESH_CAP_REMOTE_REPORT_ATTACHMENTS`, separate because `DeliverOriginReport` is `deny_unknown_fields`);
  `DeliverOriginReport` gains `grant` + `attachments` (omitted when empty).
- Sender: every keyed report holds an in-flight guard and reserves a pending receipt (status, summary,
  paths, sequence) in the same step as the sequence bump, before anything is delivered; a retry of the
  same report reuses that sequence, another report under the key is `idempotency_mismatch`. A reserved
  retry whose files can no longer be read still finishes: remotely the owner is asked with an empty
  manifest (done when the wake is in the origin log), locally the launcher log is checked for the wake.
  A remote origin without the capability is refused `remote_outdated` before the sequence moves.
- Local: files upload into the launcher thread under `agent:<caller>:<wake key>` and go with the wake
  (`Delivery::Wake`, marked like a send). Remote owner: `Prepare(Report)` authorizes against the
  dispatch record (peer, correlation, remote thread pinned or unpinned), targets the origin thread, and
  answers done when the wake key is in its log or the dispatch takes no wakes; delivery checks the grant
  (exact key, target = origin thread) and keeps lane OW's `settle_awaited` after the wake.
- Local review r1 (c62726ad08, gpt-6.1-terra) FAIL, 2 P1: guard only on file-bearing keyed reports;
  no reservation before delivery (lost answer + changed or unreadable files). Both fixed as above;
  P2 prefixed key length fixed (Prepare checks the key behind `key:`/`seq:`). P2 GOAT 1 parity: v1
  keeps remote terminal `resultAttachments` on the task (origin/dev
  apps/server/src/orchestration-v2/goat/RemoteDelegatedTasks.ts:302-317, OrchestratorMcpService.ts:1104);
  this slice delivers files with the report wake only; task-result attachments stay a follow-up.
- Tests: agent_attachments (pen2) A3 remote screenshot + local log with SHA-256, keyed replay, other
  files / none under a key refused, origin without the capability refused with no frame and the next
  report still sequence 1; agent_files_tests: key held -> busy without files, lost answer -> other or no
  files refused, deleted source -> finished from the log under the same sequence, no second wake.
- Local review r2 (149ecf482d) FAIL, 1 P1: a keyed local wake `local-report:<corr>:<key>` and the
  unkeyed `local-report:<corr>:seq:<n>` could collide (clientRequestId `seq:2`), so recovery could take
  another report's wake for its own and drop the file. Fixed: keyed local wakes are
  `local-report:<corr>:key:<key>` (disjoint, as the remote `key:`/`seq:`). Failing first:
  keyed_and_unkeyed_report_wakes_never_share_a_key failed on the old spelling ("no wake for keyed with
  a file") and passes after. Residual: a keyed report from an older build that crashed after its wake
  and before its receipt, retried after the upgrade, sends one more wake (no reservation existed then).
  NOT RUN: a dedicated remote lost-answer test (the remote recovery path reuses PR 2's keyed
  carry_agent_files probe); Windows locally (CI Windows check runs on the PR).
