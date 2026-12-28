# Native goals and task control for OpenCode, Muse and OmO, and Codex 0.180.0 hardening

## Goal

Show and control what the engines already offer (a goal, one running agent, tasks and graphs, account limits), and close three gaps
around Codex: the 0.180.0 protocol, log files other accounts can read, and repeated pictures that fill the disk. Adapter crates and
`goat2-host-assets` only. `crates/goat2-host-core/src` is unchanged. Based on `ec552f629f`.

## What changed

| Engine | Change |
|---|---|
| OpenCode 1.x and 2.x | Stops one subagent. 2.x reads the session's goal, follows its changes, and pauses, resumes and clears it |
| Muse | Follows the session's goal, and pauses, resumes and clears it. Stops one native agent or a whole workflow |
| OmO | Tasks and graphs become agent and workflow rows with their end. One task can be stopped. Account limits are read at the start and followed |
| Codex | Schema pinned to 0.180.0. New log files are closed to other accounts |
| Every engine | A picture a thread keeps again is one file on disk |

## Decisions

- **OpenCode goals** need server 2.2.5 or newer. A resumed goal starts work of its own, so the adapter treats it as background work.
- **OmO task sets** are repeated whole. A task that had ended before the session is not told, and one that runs again gets a row of its own.
  What still ran when the process ends is settled before the exit is reported. A running task that is missing from a whole set is over.
  A set the engine cut (`truncated_tasks`, `truncated_runs`) says nothing about what it leaves out, and an end that first appears
  after a cut set is not told, since it can be an old one.
- **An OpenCode 2.x stop** is reported only when no session of the subagent goes on without a confirmed stop.
- **Codex 0.180.0** adds optional fields and requests GOAT does not send. The server sends the same 88 notifications and 10 requests as
  0.179.0. `agentMessage.fileEnvironment` and `functionCallOutput.kind` / `isSteer` are accepted and not shown: GOAT's items have no field
  for them, and adding one is a contract change.
- **Codex logs** (`logs_<n>.sqlite` with its side files, and `log/*.log`) are made by Codex itself, readable by everyone. A umask for the
  Codex process would also close every file its agent writes, so GOAT changes the mode once Codex answered `initialize`, every 5 seconds
  while the process runs, and when it ends. A file counts as new by its creation time. Logs from before keep their mode. GOAT's own diagnostics log was 0600 already.
- **Repeated pictures** become hard links after SHA-256 of the linked file itself matched. Each attachment keeps its name and index
  entry, so removing one never touches another. Only pictures, only inside one thread. Without hard links a full copy is kept, as before.
  An upload is shared when the thread takes it, so a draft still has its own copy until it is sent. A new link changes the file's
  status time and with it the revision of the earlier picture, so a client may load that picture once more.

## Verification Proofs

Linux x64.

- Failed before, pass after: `a_repeated_picture_is_one_file_that_each_attachment_still_names`,
  `an_uploaded_picture_shares_the_file_the_thread_already_has`, `new_codex_log_files_are_for_the_owner_only` and `a_log_file_made_during_a_turn_is_for_the_owner_only` (mode 0644 instead of 0600),
  `a_subagent_is_not_stopped_while_one_of_its_sessions_goes_on`, `work_that_leaves_the_set_is_over_unless_the_set_was_cut`, `a_cut_set_tells_no_old_end_and_never_fills_the_memory`.
- Independent review (`gpt-6.1-terra`, xhigh), round 1 on `c4d31afe2d`: 2 P1 (an unconfirmed OpenCode stop, log files made while a
  session runs) and 3 P2. Fixed, except one P2 that does not occur: OmO sends a whole set right after each session start, so the first
  set is the state before the session's work. Round 2 on `6fbe3a0357`: 1 P1 (a log made during a turn stayed open until the turn ended) and
  2 P2 about OmO sets that the engine cut. Fixed. The reviewer then confirmed those fixes on `19b7832d5f` with 0 P0 and 0 P1, and named 3 P2:
  the log check could pile up threads on a stalled volume (fixed, one scan at a time), and the two OmO gaps below.
- Real Codex CLI 0.180.0 in an empty home: `live_codex_logs_are_for_the_owner_only` passed. No prompt was sent.
- Real OpenCode 2.6.7 server with a scripted local model: goal read, change, pause and resume.
- `goat2-host-assets` `real_browser_capture_when_configured` fails on this machine with and without the change (its browser draws no WebGL).

## Open Gaps

- While OmO cuts its sets (more than 256 tasks), a task that starts and ends between two sets gets no row. Past 1024 known tasks, the running
  one not listed for longest is shown as interrupted although it may go on.
- A log database is readable by others for the moment between its creation and Codex's first answer, and any log Codex
  starts later for up to 5 seconds.
- NOT RUN: a real Muse or OmO engine, macOS, Windows, CI.
