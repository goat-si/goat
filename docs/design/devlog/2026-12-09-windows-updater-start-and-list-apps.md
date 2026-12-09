# Windows: server updater start off the async workers, and a bounded list_apps

## Goal
Two failures seen live on DESKTOP-7ITA50E (Windows 11, `goat2-v0.1.0-nightly.20261209.1`):

1. Automatic server update: `GOAT 2 server: could not start the server update: ... (os error 5)` in
   `auto-update.json`.
2. `screen.app({ name: 'Google Chrome' })` failed `reply_too_large` on its `list_apps`.

## Baseline & Audit Evidence
Baseline `origin/goat2` `fa78adffd9`. The machine's Nightly tag `f218e68581` contains #4673 (`8e9a533390`) and not
#4785 (`b7d7708e91`).

- Inferred from code: the error 5 text is the pre-#4673 failure (`CreateProcessW` with `CREATE_BREAKAWAY_FROM_JOB` inside
  the Task Scheduler job, see `2026-12-09-windows-update-job-breakaway.md`). `auto-update.json` keeps the last
  failure, so it can predate the installed Nightly. NOT RUN: reading the live file's timestamp (the exact
  `last_failure` line was asked of the origin).
- Proven (red test): since #4673 a Windows service host starts the updater as a one-shot task through
  `task::ProcessRunner` (schtasks, PowerShell), which builds a runtime and `block_on`s it. The automatic update round
  called `AutoUpdateHost::start_server_replacement` on its async worker, so that start panics with "Cannot start a
  runtime from within a runtime" and the server update never starts.
- Inferred from code: `screen.app()` sends `list_apps({})` (`crates/goat2-screen-cell/src/prelude.js`), so no name
  filter reaches the host. `with_holders` (`crates/goat2-host-cua/src/cua/desktop/host.rs`) gave the driver's list
  back unchanged when it did not fit, and the cell refused it over `SCREEN_RETURN_BYTES` (64 KiB). A Windows row
  carries its `windows` array, which makes a real PC's list several times the limit.

## Decisions
- `crates/goat2-host-service/src/service/auto_update.rs`: the round starts the server replacement with
  `tokio::task::spawn_blocking`, as the Update dialog's start already does (`fleet_updater/live_backend.rs`).
- `crates/goat2-host-cua/src/cua/desktop/host.rs` `bound_app_list`: an app list over the return limit keeps every row
  with its scalar fields (what the prelude reads: `pid`, `name`, `bundle_id`, `launch_path`, `running`, in-use
  marks) and `window_count` for its `windows`. When that is still too big, it keeps the rows ranked running with a
  window, then running, then the rest (driver order within a rank), as many as fit, with `truncated: true` and
  `totalCount`. A list that fits is unchanged; window lists are unchanged.
- Out of scope (boundary): `goat2-host-core` `control/decommission.rs` calls `start_finalizer` from async code too,
  which takes the same one-shot task path on a Windows service host. Follow-up.

## Verification
- Red then green: `goat2-host-service` `the_server_replacement_starts_off_the_async_workers` (panic message above
  without the fix).
- Red then green: `goat2-host-cua` `a_windows_app_list_over_the_return_limit_is_bounded_and_keeps_chrome` (500 rows,
  Chrome at row 437, with and without holders), and
  `screen_app_finds_google_chrome_on_a_windows_pc_with_500_apps` (real cell prelude: the raw list is
  `reply_too_large`, the bounded list binds Chrome's window and launches nothing).
