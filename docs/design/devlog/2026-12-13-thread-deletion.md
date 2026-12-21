# Deleting failed bot tasks and retrying their work

## Goal

A failed setup can leave a task visible and prevent a fresh start under the same title. Issue #5893 asks for confirmed deletion, explicit permission for a bot to delete its own work, and an early error for worktree requests outside Git.

## Baseline and decisions

Observed at `084ca60dfaeeaec8f7abd00b3354839dee533326` on 2026-12-13.

- In the web test host, the task row disappeared on archive but the title remained as Running. The issue reported Failed. The extra row appeared when a working ledger entry still named the archived card. `apps/web/src/host/cardSelectors.ts:140` filters cards and `apps/web/src/slot-features/bot-inspector/BotOverviewTasks.tsx:147` adds unmatched work. Preserve genuine queued work.
- `crates/goat2-host-core/src/core/actor/preparation.rs:68` reports the preparation error without ending a run. The watchdog at `crates/goat2-host-bot/src/bot/watchdog.rs:384` expects a previous run. Use the structured retry flag to distinguish a final refusal from a recoverable one.
- GOAT 1 at `bd37d35b333b06b79ef3de8c69716730300e1510`, `apps/server/src/orchestration-v2/ThreadDeletion.ts:70-88`, cancels active runs. GOAT 2 at `crates/goat2-host-core/src/core/actor/handle.rs:69` has the same behavior. Keep that facility for internal cleanup. People and bots must stop active work before deleting a thread.
- The host already has a recovery policy and a person-only purge operation. A bot needs explicit per-call approval even with full access. The reference is `crates/goat2-host-mcp-dispatch/src/mcp/part5_ops.rs:1259`.

## Baseline verification

- The existing forced deletion regression in `crates/goat2-host/tests/thread_actions.rs:2807` passed. The web BotOverviewTasks and botActivity tests passed 21 cases. The browser assertion that archiving removes the title failed with a remaining ledger row.
- The existing single-call project approval integration test passed. Web typecheck, ratchets, frontend layers, i18n, the task component React Compiler check and catalog code generation check passed on the base.
- The design review accepted the public command boundary. A separate plan review found no blocking issues. It clarified that the internal force-delete path must remain available. The admission review identified a specific replay hazard in `crates/goat2-host-mcp/src/mcp/mod.rs:275`. An approval handoff must leave the exact key available for the approved call.
- The existing task admission test `a_bots_task_create_goes_through_its_work_ledger_only_with_the_switch` passed at the base. It covers live duplicates, the lane limit, and person stops.

## Integration on goat2

The unpublished branch was rebased onto `e49a42c11dfafaeba2e8a2123da0f302dc84d712`. The implementation below is pinned to `e98ade1f65c20500813e807403d49327ae58aae9`.

- The Tasks menu in `apps/web/src/slot-features/bot-inspector/BotOverviewTasks.tsx` offers confirmed deletion. With recovery enabled, a person can separately choose permanent deletion on the local machine. The client checks the receipt belongs to that task before purging it. Remote deletion follows the owning machine's policy. The existing Threads list uses the same host command.
- Public deletion checks the mailbox state and child reservations. A linked local child may resume independently. Even an idle child must be removed or detached before its parent can be deleted. No child is stopped or removed implicitly. Internal cleanup keeps its existing behavior. Receipt persistence moved into `crates/goat2-host-ports/src/thread_actions/receipt_persistence.rs` to keep the host within the line limit.
- The local `thread.delete` MCP tool requires an owned worker or launch, a confirmed request and an explicit per-call approval. A pending approval leaves the request key available for retry. The bot has no recovery purge permission.
- The watchdog checks the latest workspace failure and its retry flag. Matching admissions also check older failures. An independent review found a race when failure arrives before the original call releases its start marker. The new test in `crates/goat2-host-mcp-dispatch/src/bot/work_ledger_tests.rs:26` observed zero promotions before the fix. The last start now rechecks the card, promoting exactly the next queued task. The reviewer confirmed closure.
- Local and peer launch paths reuse the repository-only check in `crates/goat2-host-worktree/src/worktree/preflight.rs:140`. An empty Git repository can still reach preparation and retry a missing base.
- The two MCP example tests still failed after #5894 on `0c052cb988c`. The independent fix in #5908 reached the base during verification. Its routing and fixtures are retained without an overlapping project change.

## Verification on the implementation commit

- Web Vitest passed 79 tests in eight files. The web typecheck, nine-language i18n, frontend layers, Rust manifest layers, discipline, MCP catalog generation and ratchets passed. React Compiler reported zero bailouts across five changed production files.
- Playwright drove Tasks against an isolated Vite test host in English light and dark and Korean dark. Cancel kept the thread, confirmed permanent deletion sent one deletion and one matching receipt purge, running work stayed, and archiving removed the failed title while queued work remained. The last row opened by keyboard. Before the fix the same archive assertion failed.
- Rust formatting and Clippy with all targets and warnings denied passed for the eight changed crates. Before the fix a starting engine accepted public deletion and the HTTP tool returned unknown_path. Both regressions are exercised by the host tests.
- `cargo test --locked -p goat2-host` with the thread_actions, mcp_part5_ops, thread_start_provider and soft_delete_status integration targets passed 77 cases. Ten selected remote_dispatch_pen2 cases passed, including refusal and recovery on the owning peer.
- Selected Rust library tests passed 174 cases across core, MCP, catalog, dispatch and worktree. Both previously failing example checks passed. The bot and ports test binaries ran 28 additional cases covering bot tabs, delegation, command receipts and queues. Total Rust cases passed 289.
- NOT RUN: full workspace, release suite, live-account deletion or mobile simulator. This change uses the web Tasks inspector. Browser checks use a test host and Rust integration tests use disposable stores.
- Review limitation: a client connected to an older host may briefly retain a named local ledger row while machine identity is unavailable. The updated host omits archived local rows at the source.

## PR #5917 CI follow-up

Run `49100943743` at `ebc1ea1a3a0223038c7fbae84ef5d1237c471216` had two failing tests. The other activated shards passed.

- Reproduced the stale interrupt test failure locally. It expected public deletion after resuming a busy queue. The updated regression waits for resume, requires a prompt stop-first refusal and an intact thread, then verifies internal forced cleanup still finishes with an unanswered interrupt. `cargo test --locked -j 3 -p goat2-host-mcp-dispatch --lib start_admission_tests` passed 12 cases.
- The web test looked up the remote mention 30 ms after typing and found no row under CI. It now waits for the exact machine-scoped row, retaining the title, draft restore and outgoing frame assertions. The web typecheck and React Compiler check passed. Vitest passed 16 cases across the mention, ledger and task deletion files.
- No production changes. NOT RUN: synthetic CPU load.

## Integration with the earlier task cleanup

Merge `609f42bec2d` brought in `goat2` at `d7819081f08`, including #5911, which closed #5893 while this PR was open. The combined implementation at `75b05daf0ce` retains the shell's context menu and keyboard shortcut alongside the visible task actions. It applies one archived-row filter, one ledger dismissal path and one repository check per new worktree request. The preflight expands home-relative paths on the owning host, preserves actionable local errors and rechecks the caller deadline before admission.

- Independent review of the conflict resolution found no blocking issues. The combined watchdog exceeded the Rust file budget. Moving the related helpers to `watchdog/dismiss.rs` brought the file to 991 lines and the ratchet passed without changing its limit.
- The focused Rust run passed 119 cases including all five upstream dismissal tests, the last-start race and local retry controls. The web run passed 118 tests across 14 files. Typecheck, Clippy, layers, i18n, React Compiler, catalog, discipline and ratchets passed. A fresh Chromium run verified the task menu, keyboard access, cancellation, permanent deletion, archive visibility and queue control at three widths.
- NOT RUN: another local rebuild of the host integration binaries after this merge. The PR Rust integration shards cover those targets. No mobile production files changed against the merged base.

## Base CI follow-up

Run `49108620579` checked `0dde10f79c39` merged with `7412d7243c3`. The aggregate failed on two Rust jobs. The Linux Clippy failure in the update volume check was repaired upstream by #5934. Merge `96efeffc61e` brought that change into this branch.

The slow terminal reader regression assumed all frames had output data. Since #5901 the first two frames report status and resume. The test now checks their order and subscription identity, then checks output frames and retains the original bounded delivery and gap assertions. The rebuilt test passed, followed by all 309 host-ports library tests. No terminal production changes. NOT RUN locally: Linux workspace Clippy. The PR job owns that check.

## Reservation checks after the watchdog merge

Merge `e290fb715fe` retained the report helpers split out by #5912 and the dismissal helpers in this PR. The ledger and terminal suites passed 101 tests. The web suite passed 118 tests across 14 files. Typecheck, layers, i18n, React Compiler, catalog, discipline and local ratchets passed.

Run `49112637939` tested merge `9124b56f96e` against `5b77bd918ed`. Fast TypeScript and Web & Desktop both failed the Rust panic-site check, which also failed Fast Gate. The base used all 1,943 allowed calls. The deletion guard added two. A separate `cargo check --locked -p goat2-host-core --lib --no-default-features` also failed at both sites because the accessor was test-only.

Commit `e8893ea99cd` uses a crate-private accessor in production. A poisoned reservation lock refuses deletion before admission. If the lock is poisoned after admission, cleanup removes only the deleting thread's marker and leaves the lock poisoned. Both new regressions failed at the original panic sites and passed after the change. The standalone core check passed, as did all 73 tests in `thread_actions`, `mcp_part5_ops` and `soft_delete_status`. Local ratchets passed at 1,939 calls. The repository's Rust analyzer counted 1,943 on the merged tree with `12d3a8cefa0`, with no ceiling changes.

Formatting, discipline and Clippy with warnings denied passed for the follow-up. NOT RUN locally on this revision: the entire workspace or another browser capture. No web or mobile source changed in this fix.

## Rebase onto `origin/goat2` (`64ab4253c`, 2026-12-21)

Rebased cleanly onto `origin/goat2` (`64ab4253c`, after initial carry onto `63c9a8de2`), dropping 4 superseded CI-flake workarounds (`BotChat.test.tsx`, `MemorySettingsPage.test.tsx`, `remoteThreadMentionWire.test.tsx`, `goat2-host-ports/src/terminal/ws/tests.rs`) while preserving newer trunk fixes (`#6812` `scripts/regex-linear-baseline.json`, `#6861` `additional_workspace_roots`, `#6863` remote-dispatch auto-worktrees, `#6870`/`#6874`, `#6832` bot chat-tab restore & `copy_thread_dir_held`, `#6842` `receipts_ops.rs`, `#6471` bare-repo probing & remote repo bootstrap, `#6103` Board handoff button in `BotOverviewTasks.tsx`, `#6422` tap-only chat-approval boundary, `#6071` `instructions_catalog_groups_tests.rs`, `#6479` pre-key `authorize_part5`). Pure soft-delete receipt helpers (`persist_delete_snapshot`, `read_recovery_bundle`, `finalize_delete_receipt`, `rollback_delete_receipt`, `prune_and_read_delete_receipts_locked`) live in `crates/goat2-host-ports/src/thread_actions/receipts_ops.rs` and watchdog dismissal helpers live in `crates/goat2-host-bot/src/bot/watchdog/dismiss.rs` so `host-core-src-lines` and `rust-file-lines-over-1000` pass with zero baseline bumps.

### 4-Layer Vertical Wiring Table (C4)

| Slice | Core | Contracts / Catalog | MCP / Web UI | Defaults / Unwired Check |
|---|---|---|---|---|
| Idle-only deletion + reservation sentinel | `actor/handle.rs` `Msg::DeleteIdle` (guards `Phase::Idle`, `!preparing`, `fork_holds`, `!is_fenced`, unblocked pending, linked child), `host_runs.rs` `reserve_child`, `thread_actions/mod.rs` `DeleteChildGuard`, `receipts_ops.rs` | `Command::DeleteThread` -> `delete_idle_thread_maybe_receipt` (`execute_4_5.rs`) | `BotOverviewTasks.tsx` + `botTaskDelete.ts` (confirmed delete + local-only permanent purge), `BotInspector.tsx` | Public delete idle-only; internal `delete_thread` / `delete_thread_hard` preserved; `audit-unwired-seams` 0 regressions |
| Per-call approved `thread.delete` | `host-mcp/call_pipeline.rs` releases key on `NeedsHuman`; `host-mcp/remote_mcp_policy.rs` + `outside_client.rs`; `host-ports/core/chat_approval.rs` (`EXPLICIT_CARD_PATHS`); `host-mcp-dispatch/part5_ops.rs` | `ThreadDeleteArgs`, `part5_ops.json`, `v1-legacy-spellings.json`, `instructions_catalog_groups_tests.rs` | `goat_thread_delete` via `PART5_PATHS`, `validate`, `authorize_host`, `handle_host` | Bot-only local owned worker/launch scope; tap-only per-call human approval (rejects `AcceptForSession` and typed chat `"yes"`/`"승인"`); no bot purge |
| Worktree preflight & failed workspace retry | `host-worktree/preflight.rs` `check_repository` (preserves `#6471` bare repo), `host-ports/core/worktree_folder.rs`, `peer_launch.rs` + `thread_launch.rs` (skips `!has_managed_repo`), `host-bot/watchdog/dismiss.rs` + `rows.rs` + `work_ledger.rs` | Existing `ThreadWorkspace` / `BotWorkRow` unchanged | `thread_start.rs` rejects non-repo before ledger/creation; Web `botActivity.ts` `filterArchivedLedgerRows` + `useLocalMachineName` | Local & peer launches check repo before creation; archived local rows filtered at host & web; genuine queued rows preserved |

### Verification & C-Gate Review

- Independent Neon C-Gate review flagged 1 P1 (`#6422` tap-only chat-approval boundary for `thread.delete`), 2 P2s (`fork_holds`/`is_fenced` in `Msg::DeleteIdle` and explicit `thread.delete` entries in `remote_mcp_policy.rs`/`outside_client.rs`), and 3 NITs. All were fixed with regression coverage in `chat_approval_boundary_tests.rs` and `remote_mcp_policy.rs`, then re-verified.
- Fresh checks passed: `cargo fmt --check`, `cargo check --locked -p goat2-host-core --lib --no-default-features`, `cargo clippy --locked --all-targets -- -D warnings` (all 8 affected crates), targeted Rust lib & integration suites (`goat2-host-worktree` 317, `goat2-host-ports` 488 + `chat_approval` 14, `goat2-host-mcp-catalog` 36, `goat2-host-mcp` 342, `goat2-host-bot` 398, `goat2-host-core` 56, `goat2-host-mcp-dispatch` 117, `goat2-host` `thread_actions` 64 / `mcp_part5_ops` 11 / `thread_start_provider` 6 / `soft_delete_status` 1 / `remote_dispatch_pen2` 3 incl. `#6471` bare-repo bootstrap), `@goat2/web typecheck`, 87/87 web unit tests (11 files), Chromium `BotTaskPullRequestChips.browser.test.tsx` (1/1), `pnpm check:i18n` (9 locales, 0 missing), `node scripts/react-compiler-bailouts.ts` (0/5797), `pnpm check:ratchets` (0 bumps), `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings).
- NOT RUN: full workspace `cargo test`, full `@goat2/web` 1,407-file unit suite, full Playwright screenshot matrix, mobile simulator, live-account deletion.
