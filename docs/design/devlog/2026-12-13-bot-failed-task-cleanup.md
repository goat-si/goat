# Failed or archived bot task threads stay in the Tasks list and block retries (#5893)

## Goal
A bot task thread that can never go on (its workspace preparation failed for good, or the bot or the person archived
it) leaves the bot's Tasks list, frees its lane and stops matching `JOINED_NOTE`, so the same title can start again. A
person can archive or delete such a thread from the Tasks list and the sidebar. `task.create` with `isolation:
"worktree"` from a folder outside Git is refused before any thread is made.

## Baseline & Audit Evidence
Baseline `82fa011ed0` (2026-12-13).

- Reported (issue #5893): a bot `task.create` (worktree, no cwd) failed with "Project ... is not a Git repository ...
  cannot be retried"; `thread.organize archive` did not remove the `Failed` row; the same title answered
  `JOINED_NOTE`.
- Inferred from code: a worker is bound to its ledger entry before its first run
  (`crates/goat2-host-bot/src/bot/work_ledger.rs` `LaneHold::bind`). Only a run end settles the entry
  (`crates/goat2-host-bot/src/bot/watchdog.rs` `observe_seen`), and a failed preparation ends no run
  (`crates/goat2-host-core/src/core/child_preparation.rs`). So the entry stays `Running`: it holds a lane, the host
  serves a `working` `BotWorkRow` for it, and `WorkLedger::request_with` answers `JoinedNote`.
- Inferred: every card list (web `workerThreads`, client-runtime `botWorkCards`, mobile folds) already drops cards with
  `archivedAt`; the web Tasks list still showed the ledger-only row of the archived worker
  (`apps/web/src/slot-features/bot-inspector/BotOverviewTasks.tsx` `ledgerOnly`).
- Inferred: the host lets a person delete any thread; the UI offered no Delete for subagent rows
  (`apps/web/src/sidebar/threadMenu.ts` `delegatedChildMenuItems`) and no menu on bot Tasks rows.
- Inferred: local `task.create` resolves the child's cwd and creates the thread; worktree preparation fails only later
  (`crates/goat2-host-mcp-dispatch/src/core/mcp_ops/thread_start.rs`).

## Decisions
- The ledger settles such a worker with `WorkLedger::dismissed` (every entry of that worker leaves; its lane goes to
  the queue; no silent-death alert). The supervisor does it when it sees the card (`watchdog/dismiss.rs`), and the
  admission checks the key's workers again first, so a stuck ledger saved earlier heals on the next request or reconcile.
- "For good" means: archived with no active run, or `workspace.preparation = failed` whose last
  `workspace_preparation` item has `canRetry: false`. A retryable failure keeps its work (the child waits for Retry).
- The worktree preflight reuses one helper (`goat2-host-ports` `core/worktree_folder.rs`) with the remote
  default-folder refusal; host-core loses its copy (net -19 production lines in `goat2-host-core/src`).
- The web Tasks row menu lives in the shell (`apps/web/src/app/useTaskRowMenu.ts`) and reaches the bot inspector as
  the slot prop `onTaskMenu` (feature boundary ratchet P15-10). Mobile is unchanged: its task list reads cards only.
- The dual review asked for `xai/grok-4.7`; that run failed before it started (provider usage balance exhausted), so
  both review passes used `anthropic/claude-opus-5-5`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/5893-bot-failed-task-cleanup` | issue #5893 thread | host ledger, preflight, web | `41176b06ee` + review round 1 (2026-12-13) |

## Review (C-gate, 2026-12-13)
- Reviewer A (`anthropic/claude-opus-5-5`, ledger focus): PASS. Taken: a remote request also settles dead local workers
  of its key; `dismissed` keeps a worker's ended runs that still wait for their report (silent-death watch).
- Reviewer B (`anthropic/claude-opus-5-5`, preflight and web focus): FAIL on one P1, fixed: the preflight read the raw
  cwd, so `~/repo` (a real task.create shape) was refused; it now expands `~` as thread creation does
  (`goat2_host_worktree::home_path::expand_home_path`) and follows symlinks into a repository. Also taken: remote ledger
  rows match their archived card by machine; Delete clears the side panel; host errors are localized; Shift+F10 opens the
  row menu; a task with a live run keeps Archive and Delete disabled.
- Left as fix-forward (P3): archive undo in the Tasks row menu; a remote worker archived on its peer is not settled here
  (its peer's reports settle it); re-reading the card inside the ledger lock in `decide`.

## Verification Proofs
On `41176b06ee` and again after review round 1 (lidge, Linux):
- RED on the baseline wiring, GREEN after: `cargo test -p goat2-host-mcp-dispatch --lib dismissed` (4 host tests failed
  without the fix; 5/5 pass with it); `apps/web` `BotTaskCleanup.test.tsx` and `sidebarParityBatch1.test.ts` (4 failed
  without the fix, pass with it).
- `cargo test -p goat2-host-mcp-dispatch --lib work_ledger` 84 passed; `-p goat2-host-ports --lib` 308 passed;
  `-p goat2-host-bot` 203 passed; `-p goat2-host-core --lib remote_dispatch` 41 passed; `-p goat2-host --test
  thread_start_provider` 6 passed; `--test remote_dispatch_pen2` 124/125 (see Open Gaps).
- `cargo fmt --check` ok; `cargo clippy -p goat2-host-ports -p goat2-host-bot -p goat2-host-core -p
  goat2-host-mcp-dispatch -p goat2-host --all-targets -- -D warnings` ok.
- `pnpm -r typecheck`, `pnpm lint:oxlint`, `pnpm run check:ratchets` ok; `node scripts/check-discipline.ts origin/goat2
  HEAD` 0 findings; web unit + unit-compiled on `src/sidebar src/bot-home src/slot-features src/app` 672/673 (see Open
  Gaps).
- NOT RUN: mobile checks (no `apps/mobile` file changed); Playwright/e2e; macOS host run.

## Open Gaps
- Pre-existing failures, identical on baseline `82fa011ed0`: `remote_dispatch_pen2`
  `resend::resend_with_host_restores_the_removed_worktree_and_the_run_starts` (timeout on Linux),
  `goat2-host-mcp-dispatch` `core_extra_catalog_entries_parse_and_match_struct_schemas` (7 vs 5) and two
  `headless_browser_host_tests`, web `BotChat.test.tsx` "mounts V1ThreadTimeline ...". Next: owners of those areas.
- A bot cannot hard-delete its own worker; archive now removes it from the list and the ledger, which the issue accepts
  ("삭제 또는 보관이 실제로 목록에서 사라짐").
