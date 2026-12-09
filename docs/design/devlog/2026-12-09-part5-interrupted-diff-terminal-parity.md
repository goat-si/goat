# Part 5: interrupted-turn checkpoint diff and terminal parity (2026-12-09)

Branch `goat2_part5_interrupted_diff_and_terminal_parity`, based on `origin/goat2`.

## Finding

Both items of the slice were already on `goat2`; this slice adds the missing regression coverage.

- Interrupted-turn checkpoint diff. Every run that reached the engine seals the folder when it ends,
  whatever its outcome (`crates/goat2-host-core/src/core/actor/finish.rs`, `after_run` before
  `run.finished`). The paths that skip the seal (`begin_run.rs` start stop, `started.rs`
  `fail_before_send`) end before any input reached the engine. The turn list and turn scope of
  `vcs_diff` list a stopped run's turn like any other (`crates/goat2-host-checkpoint/src/checkpoint/mod.rs`
  `diff_list_once`, `turn_list`). On the web, `deriveTurnDiffSummaries` attaches an interrupted run
  to its last commentary and `useTurnDiffFromHost` reads the run's files from the host, so an edit
  item cut off by the stop does not hide the files. The Diff panel's turn list comes from the host
  index (`apps/web/src/v1/components/DiffPanel.tsx`).
- Terminal `clear` / `restart` / `GOAT_PROJECT_ROOT`. Landed in `b2334031f2` (P3-T D2b): `terminal_open`
  and `terminal_restart` set the thread's workspace env (`crates/goat2-host-ports/src/terminal/ws.rs`
  `workspace_env_for_data_dir`), as do the remote panel and MCP `terminal.restart`. The client runtime
  maps `terminal.clear` / `terminal.restart` to `terminal_clear` / `terminal_restart`
  (`packages/v1/client-runtime/src/goat2/terminalMethods.ts`). The GOAT 1 web drawer has no clear or
  restart control either: Ctrl+L sends a form feed and an exited terminal closes (v1 `916b5ccc1b2`
  `apps/web/src/components/ThreadTerminalDrawer.tsx`), and the lifted drawer is unchanged.

## Added

- `crates/goat2-host-core/src/core/actor/checkpoint_stop_tests.rs`
  `a_run_stopped_after_editing_files_keeps_its_turn_diff`: a run stopped after editing two files reads
  `ready` as turn 1 with both files and its totals.
- `apps/web/src/v1/seam/goat2/timeline/turnDiffSummaries.test.tsx` "keeps a stopped run's checkpoint when
  its edit was cut off by the stop".

Both pass on the unchanged code: they guard behavior that already holds, and no failing-first case exists.

## Follow-up (not in this slice)

`statusForHostTurn` (`apps/web/src/v1/seam/goat2/timeline/turnDiffSummaries.ts`) reads the host's
`cancelled` turn status (a seal cut off by the next run) as `ready`, so the revert map can offer a turn
with no commit as a target; the host then refuses the revert ("Checkpoint N is unavailable").

## Verification

- `cargo fmt --all --check`, `cargo clippy --locked -p goat2-host-core -p goat2-host-terminal -p goat2-host-checkpoint --all-targets -- -D warnings`: clean.
- `cargo test --locked -p goat2-host-core --lib checkpoint_stop_tests` 5 passed; `-p goat2-host-terminal` 66 passed; `-p goat2-host-ports terminal` 11 passed.
- `pnpm --filter @goat2/web typecheck` exit 0; web vitest (turnDiffSummaries, rowsFilter, fakeTerminals, RemoteSurfaceNotice, V1ThreadTerminal) 59 passed; client-runtime `pnpm run test` 5158 passed.
- `python3 scripts/v1-lift.py --check` 0 problems; `pnpm check:ratchets` exit 0.

