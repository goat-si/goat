# GOAT 1 thread history import (#5518)

## Goal
A person moving from GOAT 1 brings their GOAT 1 threads into GOAT 2 with one command (`goat2 import goat1`) or the
host command `import_goat1_threads`, without touching GOAT 1's data. Threads added to `threads/` from outside GOAT 2
(an importer, a restore, a copy) show up after a restart, and an engine-less `run.accepted` no longer makes a thread
unreadable.

## Baseline & Audit Evidence
- Branch `goat/c49089b1`, started from `goat2` `c8b181537517`; `goat2` `c7b8b1fd6d42` (#5556, #5565, #5570) merged in
  (`4b5b435af0`), no rebase.
- Issue #5518 (reported): three problems from a hand-made import: (1) `cards.sqlite` with `meta.complete = 1` never
  indexes a new thread folder, even after a restart; (2) `run.accepted` with `"engineTurnRef": null` fails
  `thread.read` with `corrupt log`; (3) no importer, and `project.create` is bots-only for an agent.
- Observed before the fix (RED): `crates/goat2-contracts/tests/engineless_run_accepted.rs` and
  `crates/goat2-thread-store/tests/engineless_run_accepted.rs` failed to decode null and absent `engineTurnRef`;
  `crates/goat2-thread-store/tests/index_missing_folders.rs` returned no card for a folder added under a complete index.

## Plan (P) and class
C4: a public wire contract (`RunAccepted.engineTurnRef` becomes optional, new `import_goat1_threads` frame and
`Goat1ImportReport`), persisted state (thread folders, `cards.sqlite`), new CLI output.

Acceptance: the three issue parts each have a test that failed before and passes after; the GOAT 1 source is opened
read-only and never written or locked; a second run imports nothing twice; `--dry-run` writes nothing; attachments are
bounded, plain files only, and cannot escape the GOAT 1 `attachments/` folder; `host-core-src-lines` does not grow past
its ceiling; check-layers and the discipline check stay clean.

## A-check (against the plan, recorded after Build)
Pre-build audit was not run as a separate step; this check was done against the issue and the plan before Check.
- Requirement 1, optional `engineTurnRef`: `crates/goat2-contracts/src/log/run_events.rs` (`Option<EngineTurnRef>`,
  default, skipped when absent). The two writers (`begin_run.rs`, `started.rs`) still write `Some`, so the bytes of
  every existing line are unchanged; the fork source reader treats `None` as "no native turn".
- Requirement 2, startup rescan: `crates/goat2-thread-store/src/store/recovery.rs` lists `threads/` names once and
  indexes only folders the index lacks; `Store::open_reindexing` rebuilds the index and `goat2 doctor --reindex-threads`
  calls it with the host stopped.
- Requirement 3, importer: `crates/goat2-host-store/src/goat1_import/` (`source.rs` read-only immutable open, private
  copy when a WAL is present, `verify_unchanged` before install; `convert.rs` GOAT 1 items to GOAT 2 events; `stage.rs`
  staging store installed through `restore_from_staged_dir`). Project mapping is in
  `crates/goat2-host-projects/src/projects/goat1.rs`; the host command is in
  `crates/goat2-host-ports/src/core/goat1_import.rs` with a 21-line dispatch arm in goat2-host-core.
- Gap found: an imported thread's next message starts a fresh engine session with no context handoff of the GOAT 1
  conversation. The issue names this as an example only. The user guide says so plainly. Adding it needs host-core lines
  the ratchet does not have (see Decisions); it is left as an open gap.

## Decisions
- Importer in goat2-host-store, host glue in goat2-host-ports, project mapping in goat2-host-projects, CLI in
  goat2-host-cli: goat2-host-core holds only the dispatch arm (`host-core-src-lines` ratchet). The duplicate home-folder
  helper in `crates/goat2-host-core/src/dev_import.rs` now reuses `goat2_host_service::config::home_dir`, which also
  treats an empty `HOME` like an unset one.
- The import is a desktop-host command and a CLI command, not an agent MCP tool: it reads a data folder outside every
  workspace and creates projects, which agent tools do not do (issue #5518 notes `project.create` is bots-only). Agents
  can run `goat2 import goat1` in a shell; the `docs.search` guide `docs/user-guides/moving-from-goat1.md` says how.
  Phones are refused (`phone_frame_policy` LocalUiOnly).
- `CommandValue.artifact_text` is boxed (upstream did the same in #5556) so the new report field keeps
  `CommandValue` under its debug-stack size bound.
- Review P2 declined (engine-less `run.accepted` at a new line version, so older builds read it as
  unsupported instead of corrupt): the store reader accepts a line only at its event's exact version
  (`crates/goat2-thread-store/src/line.rs` `decode`), so a new version would make this build reject the v1
  `"engineTurnRef": null` lines of the hand-made imports the issue describes, unless one event took two
  versions. An older build leaves such a thread unreadable without changing its files.

## C-Gate review (2026-12-13)
Two independent reviews of `5ce8a27847` (diff from `c7b8b1fd6d42`): Codex `xai/grok-4.7` xhigh and Codex
`anthropic/claude-opus-5-5` xhigh. Both PASS, 0 P0/P1. Fixed before the PR opened:
- A thread folder that fails to read (permissions, a file in use) no longer stops the store from opening; it
  is reported in `unindexed`. A folder whose index row did not load is no longer rescanned every start
  (that flipped `index_complete` and so stopped orphan-terminal reaping).
- New projects are made only after the whole GOAT 1 database was read unchanged; a thread whose project was
  not made stays out and is named in the report.
- Rows GOAT 1 hides stay out: rolled-back runs, queued messages that never ran, `async-answer:` messages,
  `/compact` commands (v1 `orchestrationV2Timeline.ts`, `modelSwitch.ts` @ 916b5ccc1b2).
- GOAT 1 side chats keep `sideChatOf`; a subagent imported after its parent names the parent's real
  subagent item; a project folder that is gone is not a thread's working folder.
- The private copy of a database with a WAL lives in GOAT 2's `threads/.restore-staging-goat1-source-*`
  (swept at the next start after a crash), not the system temp folder; a linked `attachments/` folder is not
  followed.
- The guide lists approval and question prompts as imported history rows.
Not ported: GOAT 1 also hides a superseded stop result (`run_interrupt_result` of a superseded attempt); the
import does not read run attempts, so such a row comes over as a notice.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/c49089b1` | #5518 lane | all three parts, PR #5651 | see the PR head (2026-12-13) |

Gate fixes on the open PR (2026-12-13): Repo Hygiene asked every goat2-host integration test to link
goat2-host-testkit (`crates/goat2-host/tests/goat1_import.rs`, `2735a30d0e`). After `goat2` `39158532b969` was merged in
(`3a99c08ee4`), `host-core-src-lines` measured 119820/119810 (upstream host-core growth plus this slice's arm);
`46f73b9dea` reuses `goat2_host_service::config::home_dir` for three HOME/USERPROFILE lookups in goat2-host-core
(instructions, worktree removal, Dev import) and shortens the import arm: 119810/119810.
`goat2` `84b11b74ad` (`cccc1a89a6`) and `8829770dfd` (`92afe33471`; conflicts in the contract root list, the
client-request-id match and the generated fixtures, resolved and regenerated with `GOAT2_CONTRACTS_BLESS=1`) were merged
in. For headroom (owner 2026-12-13, ceiling unchanged): one `Host::caller_live` for the grant, control and scheduled task
gates, and `goat2_engine_api::time::now_ms` in the completion gate (`183e8b659e`). `pnpm check:ratchets`: 119790/119810.

## Verification Proofs
Recorded in the PR description with the exact head and commands.

## Open Gaps
1. Context handoff for imported threads: deliver the imported conversation to the first engine turn (the provider
   handoff or portable fork context path), once goat2-host-core has room for the call site.
2. A desktop onboarding screen that offers the import (the host command is ready for it).
3. Superseded stop results (see C-Gate review) and an older-build fence for engine-less `run.accepted` (see
   Decisions).

