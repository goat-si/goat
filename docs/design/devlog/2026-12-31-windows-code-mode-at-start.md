# Code mode for the first sessions after a host start on Windows

## Goal
On Windows `goat_run` is off until the sandbox test of this host start has passed. A session that started before got a tool list
and instructions without it, and kept both until its process ended.

## Baseline & Audit Evidence
Baseline `ebfcb0ba2d`, Windows 11.

- The host started the test at the end of its recovery, after it had opened for new runs. A run could start before the test was even
  pending, so waiting for a pending test alone would have missed it.
- The test itself takes about 25 ms (five host starts in an empty data folder). On a PC with 647 threads the recovery took 8.4 s, and
  the test was over 0.2 s after it.

## Decisions
- The test starts before the recovery, which new runs wait for anyway. They mostly find the result.
- When it is still pending, a new session waits for its end, at most 15 s, and then starts as before. macOS and Linux run no such test.
- No wait for agents with a code mode of their own (Codex, OpenCode, Pi) or with code mode off. A waiting session gives its start
  slot back, so these start meanwhile.
- A withdrawn start (a Stop, a closed thread) ends the wait at once.
- The test setup `ensure_helper` no longer replaces a helper that is already the same. Windows refuses that while the helper runs, and
  the earlier test made it more frequent: up to 26 tests of one `goat2-host-mcp-dispatch` run failed on it, 2 or 3 on the baseline.

## Verification
Windows, host with fake agents and a held test: four sessions waited, a Codex session started after 0.1 s, all four started within
0.1 s of the result with one turn each, also after a failed test. A test that never ends cost 15.1 s. The new check in
`capability_changes_tests.rs` fails without the change.

## Known limits
- A start that is stopped during the wait opens no agent on a real host, because the disk check after the wait refuses it. A test host
  without that check still opens one without a message, as after any wait for a start slot.
- Aside's own connection asks for the tools without a session start. It does not wait, because GOAT does not know how long Aside waits
  for the list.
- A Codex whose settings switch its code mode off does not wait either.
- NOT RUN: a real agent right after a host start.
