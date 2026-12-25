# Cut #5: three red Rust tests on Linux

CI run 51692058649 (`lane=full`, head `e51e708f62ed`) failed two lib tests in `host-crates` and one in `core`.
All three were product faults, and their assertions stay as they were.

Work class: C3 (computer use guard, thread lifecycle, shell rules).

## Causes and fixes

| Test | Cause | Fix |
|---|---|---|
| `only_the_held_window_of_a_running_engine_is_placed` (goat2-host-cua) | Linux has no `ProcessInspector`: it answers `None`, so `classify_pid_ownership` says `Exited` and `is_host_owned_pid` was false even for the host's own pid. The placement went on to `not_held`. | `is_host_owned_pid` answers true for the host's own pids before it inspects anything, as the Windows branch does. |
| `the_watcher_ends_with_the_last_handle` (goat2-host-skills) | The watcher's thread upgraded its `Weak<Catalog>` for every message. A last handle dropped meanwhile left the thread as the owner, so `Drop` (stop and join) ran later, on the thread. | The thread shares only `Kept` (roots and listeners) and never holds the `Catalog`, so dropping the last handle stops the thread and waits for it. |
| `every_spelling_of_a_guarded_path_and_program_counts` (goat2-sandbox) | Where the core utilities are one file, `/bin/rm` is a link to it. The policy looked only at the end of a chain of links and leaves multi-call names out, so `./tool` -> `/bin/rm` -> `coreutils` was judged as `tool` alone and allowed. | Every file on the way is judged by its name, so the `rm` in the middle counts. Folders on the way do not. |

## Decisions

- The first fix also closes the gap for the other callers of `is_host_owned_pid` inside the host on Linux (observe, text
  search, structured text, native recording).
- Still open, and older than this change: the snapshot command runs in its own process, so on Linux its check knows only
  its own pid and not the pid of the running host.
- Still open in the shell rules, and older than this change: a bare name that the launcher finds in `PATH` arrives with
  its links already followed, so names on the way are lost, and `coreutils rm x` is not read as a wrapper like
  `busybox rm x`.
- Children of the host stay allowed on Linux. The driver starts apps as its own children there, as on Windows, so
  excluding every descendant would refuse the apps GOAT launched. Bind already refuses the desktop process above the host.
- Dropping the last `GlobalSkills` can now wait for a reload or a listener in progress. The one listener in the product
  (`goat2-host/src/server.rs`) spawns its work and returns. A listener that drops the last handle itself does not join
  its own thread. A skill folder on a file system that hangs would hold up that drop.

## Proof (Linux, 16 cores)

- New code: the watcher test passes 200 of 200 runs idle and 50 of 50 with a busy loop on every core. The new test
  `the_last_handle_waits_for_a_watcher_at_work` passes 50 of 50 both ways. All goat2-host-skills lib tests pass (119) and all
  goat2-host-cua lib tests pass (1234).
- `a_link_counts_by_every_name_on_its_way` builds the chain in a temporary folder, so it fails on every Unix system
  without the fix (`./tool x` was `Allow`). The layout of the CI runner itself was not looked at: it follows from the
  code, because a `/bin/rm` that is a plain file or missing gives `Deny`.
- Old code: the placement test fails at line 139 with the CI message. The watcher test fails 127 of 200 runs.
- The CUA tests need `umask 022`: with `0002` the driver's guard on group-writable paths refuses the fake driver, and the
  test times out before it reaches the assertion.
- The filter `stage_placement` matches no test, because the file is included into `engine::tests`. Filter by test name.
