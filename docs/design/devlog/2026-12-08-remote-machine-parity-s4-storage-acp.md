# Remote machine parity over Pen 2, slice 4: Settings > Storage (lane R2-REMOTE-PARITY-4)

## Goal

Owner rule #7 (AGENTS.md "Remote machines"): Settings > Storage for another mesh machine works from the home window
over Pen 2, under the same trust as starting a thread there. Follows slice 1
(`docs/design/devlog/2026-12-07-remote-machine-parity-s1.md`), which wired remote provider setup the same way.

Baseline: origin/goat2 `32ef773ec` (2026-12-07).

## Phase P: audit of Settings > Storage on a remote scope

Today the Storage page with another machine selected (`apps/web/src/v1/seam/goat2/StorageSettingsScreen.tsx`) shows
"runs only on {machine}" rows for Disk usage and Cleanup; the worktree rules (`update_settings` with
`storageCleanup`) already work remotely through the settings forwarding.

| Storage surface | Local source | Remote today | This slice |
|---|---|---|---|
| Free space | `host_status.disk` | placeholder row | fleet feed `HostSample.disk` for the selected machine (already on the home host via `subscribe_fleet`; no new wire) |
| Cleanup last run and live progress | `subscribe_storage_cleanup` -> `storage_cleanup_report` / `storage_cleanup_run` | placeholder row | forwarded stream on `/mesh/panel_stream` |
| Delete now | `run_storage_cleanup` (`background` on hosts with `storageCleanupBackground`) | placeholder row | forwarded unary `PeerRpcBody::UiSettings`, always `background: true` |
| Worktree rules | `update_settings` | works | unchanged |
| Worktree inventory table, cleanup preview panel | `list_worktrees`, `respond_worktree_cleanup_preview` | hidden | later slice |
| GOAT folders scan, artifacts/logs/database rows | not implemented on any GOAT 2 host | unavailable | unchanged (not a remote gap) |

ACP registry search/prepare and device-code sign-in are left for a later slice: they share
`hostProviderPort.ts` and the provider frames with the provider install lane (R2-REMOTE-PARITY-3), and device-code
sign-in needs a per-method check that the flow does not end on the target's loopback port (slice 1 "Technically
local-only").

## Phase A: plan

1. Contracts (`crates/goat2-contracts/src/subscribe.rs`): optional closed `machine` on `SubscribeStorageCleanup` and
   `RunStorageCleanup` (their closed variant deserializers take `closed_optional_machine_ref`); new
   `host_status.remoteStorage` (omitted when false). Regenerate TS and schema.
2. Peer (`crates/goat2-host-peer`): `MESH_CAP_UI_REMOTE_STORAGE = "ui_remote_settings.storage/1"`, advertised
   (`MESH_CAPABILITIES` 54 -> 55, + unix). `run_storage_cleanup` joins the closed `UiSettings` allowlist and is
   mutating; `settings_machine` / `clear_settings_machine` cover both frames; `is_storage_frame` marks frames that
   need the new capability.
3. Sender (`goat2-host-core` `ui_remote_settings_rpc`): a peer without the capability answers `remote_outdated`
   before anything is sent.
4. Target unary (`goat2-host-core/src/ws/remote_settings.rs`): `run_storage_cleanup` runs as the target's own
   command (same `clientRequestId` dedupe and one-run-at-a-time join); the reply passes host redaction and the
   target's `PeerSecretFilter`.
5. Target stream (`goat2-host-ws/src/ws/peer.rs`): `subscribe_storage_cleanup` (no `machine`) on
   `/mesh/panel_stream` serves the same `storage_cleanup_feed` as the local socket, gated by `ManageSettings`
   (full peers only; workers and voters refused), re-checked on writes as other panel streams are.
6. Home UI socket (`goat2-host-ws/src/ws/remote_settings.rs`): `subscribe_storage_cleanup` with a remote
   `machine` opens a forwarded stream that needs both `ui_remote_settings/1` and the new capability
   (`remote_outdated` otherwise) and passes on only `storage_cleanup_report` / `storage_cleanup_run` / `error` frames
   that decode as `HostFrame` and carry the subscription id; `run_storage_cleanup` with a remote `machine` is a
   forwarded unary. Phones stay refused (both frames are `LocalUiOnly` in `phone.rs`, checked before forwarding).
   Home `host_status` advertises `remoteStorage: true`.
7. Web: `HostClient.watchStorageCleanup(cb, machine?)` and `runStorageCleanup(machine?)` route through a new
   per-machine registry (`apps/web/src/host/remoteStorageCleanup.ts`) and are sent with `machine` only when the home
   host advertises `remoteStorage` (an older home drops the unknown `machine` and would clean itself). A remote run
   always asks for `background` and follows the run's end on the remote feed, as the local path does. Storage page
   on a remote scope: Free space from the fleet sample, Delete now and Last run for that machine, toasts name that
   machine. Strings in all 9 locales.
8. Tests, red first: peer allowlist unit tests; two-host host tests (`crates/goat2-host/tests`): a remote cleanup
   runs only on the target and its report and run reach home on the forwarded stream; an outdated peer answers
   `remote_outdated` for both; a worker peer is refused; home `host_status` advertises `remoteStorage`. Web unit
   tests: the client sends `machine` only with `remoteStorage`, routes remote frames to that machine's feed, and a
   remote run resolves on the run's end.


Terra xhigh plan audit (REQUEST-CHANGES, [thread](goat-thread://v1/thr_fae46d364e46072c556e781793560edf)) and how each
finding changed the plan:

- P1 request key after an unknown outcome: the web registry keeps one `clientRequestId` per client and machine from
  the moment a remote Delete now leaves until the target answers it (an accepted run, or a definite refusal);
  `unknown_outcome`, `remote_unreachable`, `remote_outdated`, `identity_changed` and drops keep it, so a retry
  is answered by the target's dedupe instead of starting a second run. The key lives in `HostClient`, so it
  survives the page closing or switching machines.
- P1 target-side filtering of the feed: the plan's panel-stream feed would have crossed Pen 2 unfiltered (the
  target's `PeerSecretFilter` lives in `goat2-host-core`, reachable from the panel stream only through
  `core/commands.rs`, out of bounds for this lane). The feed is now a snapshot read over `PeerRpcBody::UiSettings`
  (`subscribe_storage_cleanup` without `machine`): the target answers its latest report and every run state it
  keeps, each string through the host redaction and `PeerSecretFilter`; a report or run whose `runId`, `number` or
  times the filter would change is left out (fail closed). The home host reads it every second while a run is
  going and every 5 s otherwise, at once after a cleanup run it forwarded, and turns changes into the usual
  `storage_cleanup_report` / `storage_cleanup_run` frames (`crates/goat2-host-ws/src/ws/remote_storage.rs`).
  Panel-stream edits in `ws/peer.rs` are no longer needed.
- P1 run ends, disconnects, reconnects: every snapshot carries all run ends the target keeps (8 plus the latest),
  so a missed read or a run that ends before the next starts loses nothing; the report goes out before the runs, so
  the report a run made precedes its end. Three unreachable reads in a row end the feed with `remote_unreachable`;
  the web registry then answers a waiting run `unknown_outcome` and subscribes again after 5 s. A closed home
  connection resets every machine's feed and its run cache; each machine keeps its own.
- P2 preview-gated runs: the cleanup preview (confirm before removal) stays on the machine that holds the
  worktrees in this slice. When the remote report has entries waiting for that confirm, Settings > Storage says the
  confirm is made on that machine (`settings.storage.remotePreviewPending`).
- P2 machine switches: the Storage hook keys its feed, its free-space watch and its pending run by machine; a run
  answered after the page moved to another machine is dropped.
- GOAT 1 per-machine folder scan and item cleanup: not implemented by any GOAT 2 host (`apps/web/src/v1/seam/goat2/diskUsage.ts`
  "not available in GOAT 2"), so it is a product gap on every machine, not part of this remote slice.

MESH_CAPABILITIES: `ui_remote_settings.storage/1`, length 54 -> 55 (+1 on unix).

## Phase C: review

Terra xhigh code review round 1 (REQUEST-CHANGES on `ee15de4af`) and the fixes:

- P1 the request key was released once the target accepted the run: a feed that then dropped answered
  `unknown_outcome` and the next Delete now got a new key. The key is now held until the run's end is seen on the
  feed (or the target refuses the request); the retry asks with the same key and the target's dedupe answers with
  the run it already started (`remoteStorageCleanup.test.ts` "answers unknown_outcome when the machine's feed drops",
  extended to a retry after that run ended).
- P1 a target restart between two reads left the old running state shown: the home poller ends the feed with
  `remote_restarted` when a run it showed running is gone from the next snapshot or run numbers went back
  (`remote_storage_tests.rs` `a_target_that_restarted_between_reads_ends_the_feed`); the web registry answers a
  waiting run `unknown_outcome` and subscribes again after 5 s.
- P1 the secret filter could change protocol fields (`state` is an open enum, so a value equal to a target secret
  would become `[REDACTED]` and read as ended): the target now accepts filtering only in free text (a run's
  `error`; an entry's `reason`, paths, thread title, snapshot ref) and leaves out any run or report whose other
  fields change, in the snapshot and in the run's answer (which then fails instead of crossing altered). The client
  treats only `finished` as an end. Tests: host-core snapshot test with a run whose state holds a target secret;
  web test with unknown states.
- P2 A -> B -> A before A's answer: the Storage hook drops answers by a generation bumped on every client or
  machine change.
- P1 durable dedupe across a target restart or receipt eviction: answered in round 2 (below).

Terra round 2 (REQUEST-CHANGES on `31b0153d3`, rebased onto `b3a1fd97d` with #4352; last allowed round) and the
fixes, not re-reviewed by Terra:

- P1 a retry after a lost answer could start a second run once the target restarted or evicted its in-memory
  dedupe: a peer's Delete now now reserves a durable, pending-first receipt (`command_receipts` `reserve_raw` /
  `finalize_raw`, 7 days, key `peer-storage-cleanup:<clientRequestId>`) before the run starts
  (`crates/goat2-host-core/src/ws/remote_storage.rs`). A retried key gets the saved answer with the run's current
  state while the feed keeps that run, `cleanup_already_ran` once it does not (after a restart), the saved
  refusal, or `previous_outcome_unknown` if an earlier attempt never finished its receipt; none of these start a
  run, and the client releases its key on them, so the next Delete now is a deliberate new run. Test:
  `peer_cleanup_run_key_is_durable_across_a_restart_and_never_runs_twice` (same key after the run ended and
  after a host restart; `runs_started` unchanged).
- P1 a target restart before the home host read the accepted run: the home host now remembers the run each
  machine accepted from this connection (`RemoteStorageShared`) and ends the feed with `remote_restarted` when a
  snapshot lacks it, whatever the run numbers (`a_run_this_connection_started_that_the_target_no_longer_has_ends_the_feed`).
- P1 a filter failure after the run started answered `internal` and the client released its key: it now answers
  `unknown_outcome` (key kept) and the receipt records that the run started, so the retry gets
  `cleanup_already_ran`. A snapshot with any report or run the filter would change is refused as a whole
  instead of leaving that item out.

## Verification

Red first: the peer allowlist test failed to compile without `is_storage_frame`; with the home host's forwarding
of the two storage frames removed, 3 of the 4 two-host tests fail (the run lands on the home machine or is never
answered); the restart and expected-run cases in `remote_storage_tests.rs` were written before `FeedEnd::Restarted`
existed. Green on the branch, rebased onto `origin/goat2` `1a31a3aaa` (with #4352):

- `cargo test -p goat2-host --test remote_storage --test remote_settings`: 17 passed (4 new two-host tests: run only
  on the target with its report before its end on the forwarded feed and the same key answering the same run;
  worker, voter and phone peers refused; `remote_outdated` from a peer without the capability; `remoteStorage` in
  home `host_status`).
- `cargo test -p goat2-host-core --lib remote_settings`: 7 passed (2 new: target filter and fail-closed snapshot;
  durable receipt across a restart).
- `cargo test -p goat2-host-ws --lib remote_`: 36 passed (5 new `FeedState` tests).
- `cargo test -p goat2-host-peer --lib`: 39 passed; `cargo test -p goat2-contracts`: 678 passed (TS and schema
  regenerated).
- `apps/web`: `tsc --noEmit` ok; vitest `src/host/remoteStorageCleanup.test.ts`, `src/settings/SettingsScope.pages.test.tsx`,
  `src/v1/seam/goat2/storageSettings.test.tsx`, `src/host/remoteSettingsFeeds.test.ts`, `src/providers/`: 222 passed.
- `cargo clippy --tests --no-deps -D warnings` on the five touched crates, `cargo fmt --all --check`,
  `cargo check --workspace --tests`: ok. `pnpm check:i18n` (9 locales, 0 missing), `pnpm check:ratchets`
  (`rust-file-lines-over-1000` 243/250; no touched Rust file over 1000 lines that was not already),
  `scripts/check-layers.py` ok, `scripts/check-discipline.ts` 0 findings.

NOT RUN: red-first run of the durable-receipt host-core test (written with the fix), full `cargo test --workspace`,
macOS and Windows hosts, Playwright e2e, a live two-machine Pen 2 run, the web Storage page in a browser.
ui-screenshot-waived: the remote Storage page reuses the local rows (Free space, Delete now, Last run) with that
machine's data; no new layout.
