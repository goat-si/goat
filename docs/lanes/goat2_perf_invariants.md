# goat2_perf_invariants: P1-03.7 (c) upstream perf invariants

Row: `docs/prd/catchup/P1.md:50` (P1-03.7) item (c). Items (a) and (b) are recorded N/A by the fleet-health lane.
The 12 invariants are the upstream t3code `perf` commits in `docs/prd/catchup/catchup-audit.md:56`
(`ed721f7fb86..e1a0323a45`). GOAT 1 adopted two of them (`496df4028a`, `dc11614464`, in its chase commit
`80062494d1e`) and deferred the other ten to GOAT 2. Upstream code was read at those commits
(pingdotgg/t3code, MIT); GOAT 2 was audited at origin/goat2 `73f75dcf8f`.

GOAT 2 has no SQLite run projection: a thread is its `goat.jsonl`, and the host plans sends, steers and queued
starts from the card and fold it keeps in memory (`crates/goat2-thread-store/src/store.rs:3684` `fold`,
`:3698` `card_and_fold`). The upstream invariants therefore translate to one question: does a hot path read
or decode a thread's whole log, or a whole table, when it needs only a few lines? A whole-log read is
`read_after(thread, 0)`, which pages back from the head through every line
(`crates/goat2-host-store/src/store/mod.rs:621`). Logs are compacted only past 64 MiB
(`crates/goat2-thread-store/src/store.rs:74`), so a long thread's hot file can hold tens of MiB.

## Verdicts

| # | Upstream | Invariant | GOAT 2 | Evidence |
|---|---|---|---|---|
| 1 | `e1b810e48f` #48089 | Planning a turn skips decoding older completed runs | HOLDS for sends; approval gates FIXED on `goat2_perf_gate_log` (stacked on this branch) | Sends and starts read the in-memory fold (store.rs:3684). The person-only approval gates decoded the whole log on every gated call, under the thread's run fence: `grants.rs` (terminal.read/list/open/operate, and again on every wake of the wait loop), `control/gate.rs` (control-plane writes), `scheduled_tasks/gate.rs` (schedule writes). Now `gate_log.rs` keeps per thread only the events those gates read and the last line read, and reads that line and the newer ones, bound to the thread's store incarnation (see Review). Red-first: `gate_log::tests::a_repeated_gate_check_reads_only_new_lines_and_sees_every_change` read 2,004 lines per check before, at most 8 after. 20,000-line thread (~5 MB), debug build: 152.6 ms -> 4.9 ms per gated call with one append (2.7 ms check only). |
| 2 | `02fe7262e0` #47115 | Command reads stay bounded without compaction | HOLDS for commands; gates as row 1 | Same mechanism as row 1. Remaining whole-log readers are off the per-call hot paths, or belong to other lanes; see "Open". |
| 3 | `ab091dfedd` #47544 | Bounded history reads before starting queued messages | HOLDS | Queued, held and steered inputs live in the fold (`crates/goat2-thread-store/src/fold.rs:552` run.started, fold rules at `crates/goat2-contracts/src/log.rs:1160-1186` `Fold`); a queued start reads no history. |
| 4 | `88df74df7a` #48256 | Finding a scheduled turn skips the run history scan | FIXED | The dispatched run is found in memory (`scheduled_tasks/runner.rs` `is_scheduled_task_origin` fast paths), but after every firing `read_run_reply_and_notified` decoded the bound thread's whole log to find that run's reply. It now reads back from the head to the run's own `run.started` (`run_reply_and_notified`). Red-first: `scheduled_tasks::tests::a_scheduled_run_reply_is_read_from_the_run_alone` read 2,027 lines before, at most 300 (one page) after. 20,000-line thread, debug: 127.5 ms -> 1.4 ms per firing. |
| 5 | `496df4028a` #47404 | Search snippets skip grapheme segmentation when not needed | HOLDS | `crates/goat2-host-search/src/search/rules.rs:484` `build_search_snippet` does no segmentation at all (char indices) and reads at most `SNIPPET_LENGTH * 2` chars (`:495`). |
| 6 | `dc11614464` #48084 | No scan over long Katakana prefixes for snippets | HOLDS | The snippet start looks back at most `SNIPPET_LEAD` = 24 chars (`rules.rs:26`, `:486-493`); there is no backward segmentation loop. |
| 7 | `7d4b3c502b` #47780 | Shell snapshot and enrichment queries cut | N/A | No SQL shell projection: cards are served from memory (`crates/goat2-thread-store/src/store.rs:3714` `find`, `:3763` `cards_after`). |
| 8 | `59d84c03d6` #48231 | Turns do not re-snapshot repositories they left alone | MEASURED, not adopted | GOAT 2 checkpoints one workspace per thread, so upstream's multiplier (a project tracking dozens of repositories a turn never touches) is absent, and the capture seeds its private index from the real one so unchanged tracked files are not hashed again (`crates/goat2-host-checkpoint/src/checkpoint/capture.rs:419-420`). Measured with the real `capture()` on 5,000 committed files (temporary probe, debug build, Linux): a run that left the repository alone costs ~98 ms; with 64 MB of untracked files left alone ~247 ms (870 ms the first time, while their objects are written); with 500 modified files ~100 ms. It runs once per run end, off the UI path. Upstream's saving rests on a kept per-checkpoint capture index (`checkpointCaptureIndex.ts`), which GOAT 1 does not have either (`80062494d1e`: 'absent checkpointCaptureIndex'). |
| 9 | `5440750743` #47734 | Workflow questions resolve run threads in one query | N/A | GOAT 2 has no workflow engine: no `WorkflowStore` / `WorkflowEngine` / workflow runs in `crates/` (`rg -i 'WorkflowStore|WorkflowEngine|workflow_run' crates` finds nothing). |
| 10 | `181bd02092` #46905 | Workflow lists by status/tag read only tagged runs | N/A | Same as row 9. |
| 11 | `e4b3586f72` #46901 | Index the archived-inclusive PR thread sweep | N/A | No thread table to sweep: the PR watch sweep reads its own watch file every 120 s (`crates/goat2-host-core/src/core/pr_watch.rs:20`, `:741-745`). One whole-log read per delivered PR change (`pr_watch.rs:500`) is listed under "Open". |
| 12 | `0491050317` #46827 | Cache PR chains, precompute sort timestamps | MEASURED, not adopted | The sidebar row derives the current PR and badge per render from the lifted v1 code (`apps/web/src/v1/components/sidebar/SidebarThreadRow.tsx:580`, `packages/v1/source-control-core/src/shared/threadPullRequests.ts` @ 916b5ccc1b2, already caching URL normalization per link). Measured (temporary vitest, Node 26): re-deriving current PR, badge and chains for all 300 rows costs 1.0 ms per full sidebar render with 0-3 PRs per thread, 3.2 ms with 20 triage threads of 30 PRs; well under a 16 ms frame even when every row re-renders. GOAT 1 skipped it too (`80062494d1e`); the files are hash-pinned v1 lifts. |
| + | #44713 / #44714 | Host CPU / memory / disk load warnings | PORTED, LANDED goat2 `36a72822b84` | Agents already got the level and load per core (`crates/goat2-host-core/src/mcp/host_status.rs:384-404`). Now the person gets them too, from the fleet feed's `HostSample` the host already sends: a rail warning when any live machine's memory, disk or CPU (cpu, load, event loop) is critical (`apps/web/src/v1/seam/goat2/RailHostPressureWarning.tsx`, logic and tests in `hostLoad.ts`) and CPU / memory / disk of the thread's machine in thread details (`seam/components/chat/ThreadDetailsMachineLoad.tsx`). GOAT 1 has neither; copy from upstream (MIT), PROVENANCE 'Host load warnings'. Not ported: upstream's heaviest-agents list and Force stop (the host sends no per-agent memory or CPU). Light check APPROVE `82e66d7530`; its P2 (a stale snapshot after a reconnect) fixed on `goat2_perf_load_stale` (see Open). |

## Landing

| Branch | Head | Desk | Contents |
|---|---|---|---|
| `goat2_perf_invariants` | `d905891a23` | crates desk, LANDED goat2 `25fbc362c05` | row 4 (scheduled firing reply) |
| `goat2_perf_gate_log` | `549c223613` | crates desk (as `goat2_perf_gate_log_desk@443fbf135c3`), LANDED goat2 `04927114ea1` | rows 1-2 (approval gate view, incarnation token) |
| `goat2_perf_cua_desk_next` | `9a0ad4a26a` (= `46c04c70a0`) | crates desk (as `goat2_perf_cua_desk_next_desk@f070127711e`), LANDED goat2 `494ec4a7d7f` | computer use desk (Open, first item) |
| `goat2_perf_load_warnings` | `82e66d7530` | self-landed, LANDED goat2 `36a72822b84` | row + (load warnings) |
| `goat2_perf_view_bound` | `432c93fc82` | crates desk, LANDED goat2 `7ebfd041326` (train B18, macOS gate green) | view memory bound (Open, first item) |
| `goat2_perf_load_stale` | `a71dce3b91` | self-landed, LANDED goat2 `91c95cc2e46` | row + reconnect fix (P2 of `82e66d7530`) |

Gate for both on cursor (Linux, 4 cores) at goat2 `c6ffb50b84`: fmt, clippy (`goat2-thread-store`, `goat2-host-store`,
`goat2-host-search`, `goat2-host-core`), `cargo test` of those crates and `goat2-host`, `cargo check --workspace --all-targets
--locked`: all green. macOS: Desk B's gates on trains B14 and B16 (goat2-host-core, -search, -store, thread-store, goat2-host, goat2-parity) green, which covers the macOS post-merge run. NOT RUN: release-build timings (debug numbers above).

## Open

Whole-log readers left after this lane's fixes, by how often they run:

- Computer use: FIXED, LANDED goat2 `494ec4a7d7f` (`goat2_perf_cua_desk` @ `46c04c70a0`). `HostDesk` decoded the whole log on
  every `answer` (every app call in full-access mode, goat2-host-cua `engine.rs` `approved()`), `always_allowed`,
  `person_started`, `always_allowed_apps` and `revoke`: 111.1 ms per `desk.answer` at 20,000 lines (debug), now 3.0 ms
  through the same incarnation-bound view (`gate_log.rs` made generic, `LogViews<S: Selector>`, desk selector `DeskEvents`).
  Red-first: `a_repeated_desk_answer_reads_only_the_new_lines`, `a_restore_between_the_desk_read_and_its_decision_is_read_again`;
  also `a_revoke_and_a_deny_after_the_desk_view_is_warm_count`. Full review (codex gpt-6.1-terra xhigh) APPROVE; P2 open
  (fix forward): a view keeps every person input and run start, so its memory grows with the thread.
- View memory: FIXED on `goat2_perf_view_bound` @ `432c93fc82` (LANDED goat2 `7ebfd041326`). A compaction keeps only what a
  later decision reads: the gates keep each person run's Always allow (request, resolution, run start, inputs), the
  desk keeps per app key its unrevoked Always allow and its newest revoke request; inputs no completed run started stay,
  and every event keeps only the fields the readers match. A view still holding more than `MAX_HELD` (2,048) entries
  after a compaction (thousands of Always allows or apps) is dropped after its decision, so that thread is decided from
  one whole read per call, as before the view existed. Answers never change: equivalence tests compare the view's and
  the whole log's decisions for the terminal grants, control-plane writes and schedule writes (session and code-cell
  scopes; Always allow from a completed, interrupted, resent or bot run, none, or every run; live run asking nothing,
  retrying, declined or a bot's), and the desk with 3,000 apps. Red-first: with the old 256-input cap an interrupted
  run's Always allow was lost, and without the drop a view held 3,114 (gate) and 2,244 (desk, 750 apps) entries. Full
  review r1 APPROVE `c4f195797f`; its two P2s (that cap, witnesses growing with keys) fixed forward in `432c93fc82`.
- Load warnings after a reconnect: FIXED on `goat2_perf_load_stale` @ `a71dce3b91`. The rail warning and thread
  details showed the fleet snapshot from before a dropped connection until a new one came; now a drop starts a new
  generation and only a snapshot the host sent on the open connection is shown (a replayed feed and a refusal are not
  new). Red-first: `hostLoad.hook.test.ts`. Light check APPROVE `026a3519c7`; its two P2s (replay to a first view,
  drop and reconnect in one batched update) fixed in `a71dce3b91` with red-first tests. Not ported: GOAT 1's fleet
  heat ranking (`apps/web/src/components/fleet/fleetTelemetry.ts:305` @ 916b5ccc1b2).
- Per delivery or per firing: `core/pr_watch.rs:500`, `scheduled_tasks/runner.rs:1081` (webhook re-admission check),
  `scheduled_tasks/runner.rs:200` (ancestry slow path), `core/secret_ledger.rs:226`.
- Per send with a workspace strategy: `core/commands.rs:5398`; per settled upload binding: `core/commands.rs:831`.
- Startup: `core/commands.rs:8156` `rebuild_dedupe` (50 newest threads plus active ones, whole logs).
- Bot paths: `bot/routing.rs:389`, `:538`, `bot/asks.rs:75`, `bot/decisions.rs:225`; MCP: `mcp/remote_dispatch.rs`,
  `mcp/extra_dispatch.rs`, `mcp/part5_ops.rs:1603`.


## Review

Round 1 (codex gpt-6.1-terra xhigh, full review: permissions code) on `db5bcd4675`: CHANGES.

- P1 "a restored log can reuse a stale approval" and P1 "an unchanged head bypasses log read failures": fixed in
  `79953c35e9`.
  The view now keeps the last line it read (seq and a hash) and reads that line again on every call; another line
  at that seq (a restored snapshot keeps epoch and seqs) rebuilds the view from the start, and an unreadable log
  fails the gate. Red-first: `a_restored_snapshot_never_reuses_a_cached_approval` and
  `an_unreadable_log_fails_the_gate_after_the_view_is_warm` fail on `db5bcd4675` and pass now.
- P2 memory per thread: fixed forward in the same commit: only runs a person started are kept (the only runs
  `person_runs` counts), `request.opened.item` and `run.started.engineRef` are dropped, person inputs keep no text.
- P2 "the scheduled reply scan no longer detects errors in older pages": kept as designed. The reply and the
  notified flag come only from lines after the run's own `run.started`; a damaged older line cannot change them,
  and a read error on the pages that hold the run still answers `(None, false)` as before.
- GOAT 1 note (credential, environment, binding and project checks around terminal access,
  `apps/server/src/mcp/AgentWorkspaceTerminalAccess.ts:69` @ 916b5ccc1b2): unchanged by this slice; the preconditions
  GOAT 2 has (`grants.rs` `check_grant_preconditions`) run before and after the view as before.

Round 2 (fresh reviewer, codex gpt-6.1-terra xhigh) on `79953c35e9`: CHANGES, two P1s. Per the review rules (no round 3) the
lane split the branch: the scheduled-reply fix (row 4; no open finding) goes alone on `goat2_perf_invariants`, the
gate view moved to `goat2_perf_gate_log` and went to the owner as decision `dec_b88564e6e84b29f6acbd8b7dbf9e66c5`.
The coordinator answered under the owner's delegation: **token_first**.

- P1 "restore can race the anchor check" / "a matching last line does not prove the same history": fixed with a
  store incarnation token (thread-store `Store::incarnation`, the slot's append-handle key, new on every create,
  restore and load; `ThreadStore::thread_incarnation`, default `None`, forwarded by `LaneAStore` and the production
  `SearchingStore`). The view belongs to one incarnation, checked before the read and after the decision; a change
  reads the view again from the start, two changes in one call refuse the gate, and a store without the token gets
  one whole read per call. Red-first, not re-reviewed (coordinator verifies the diff):
  `a_restore_between_the_read_and_the_decision_is_read_again`,
  `a_restored_log_with_the_same_last_line_and_other_history_is_read_again`.
- P1 "a warm gate can bypass corruption in older history": accepted as rebutted by the coordinator, with this
  invariant, stated in `gate_log.rs` and the squash message: **the view widens access only from approvals it read
  intact from the thread's current log, and every call reads the lines newer than the view, so a denial or decline
  written after the view's last read always counts.** A sealed segment damaged after its approvals were read does not
  withdraw them (the old whole read failed closed there). Test: `a_decline_after_the_views_last_read_is_honoured`.
