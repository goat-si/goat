# Archived threads stay asleep, and a real detach (#7240, #7242)

- **Date:** 2026-12-24
- **Base:** `6e566d5b85` on `goat2`
- **Branch:** `fix/archived-wakes-and-real-detach`

## Problem

- An archived coordinator kept starting runs when children, launched threads, boards, watches or schedules reported to it, and each run could wake the thread above it.
- A launched thread could not be separated from its launcher. `unparent` only moves the sidebar row, so the launcher could not be deleted.

## Decisions

- **One gate for every wake.** The actor's batch selector (`crates/goat2-host-ports/src/core/queue_policy.rs`) decides what an archived thread may run. A person's own message, their answer to a question and a retry they asked for run. Everything else is saved in the held queue. Unarchiving shows it, and Resume or a new message runs it.
- **Agents cannot start an archived queue.** `queue.resume`, `queued_run.start` and releasing a hold are refused for them, and a goal does not resume in an archived thread.
- **Scheduled runs** bound to an archived thread are refused and recorded as a failed firing.
- **Detach clears both links**, the saved launch binding and the completion watcher, and turns a worker into a user thread. It is refused for a running task child, for a launch from another machine, and when the owner is a bot or has limited access, because those limits are read through the link.
- **`thread.launch { linked: false }`** works on this machine only. Bots, limited callers and scheduled runs cannot use it.
- **Wire surface:** `set_thread_parent` gained an optional `detach` instead of a new frame. An older machine answers `remote_outdated`.

## Races found and closed

- A child result or a report already on its way when the detach lands is recorded or refused, and wakes nobody. Local wakes are now checked under the launcher's wake admission lock.
- Detach holds the owner's call fence only while it sends to the thread, so it cannot deadlock with a Stop.
- The private connector mark is copied to both threads before a link is cut, and to a thread launched without one.
- An archived thread's parked queue no longer counts as work in flight, so its own finished result still reaches an active launcher.

## Known failures that are not from this change

Both were run on the unchanged base and fail there too on the same Mac.

- `host_stall_monitor_wakes_idle_member_on_unanswered_instruction_and_caps_at_three` (`board_actor_wake`)
- `force_stop_answers_when_the_engine_never_stops` (`goat2-host-mcp-dispatch`, in the full suite only)

Seven `mcp::stdio_pool` tests fail on macOS because their mock server uses a `sed` alternation that BSD `sed` does not support. This branch does not touch that file.
