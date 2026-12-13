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
