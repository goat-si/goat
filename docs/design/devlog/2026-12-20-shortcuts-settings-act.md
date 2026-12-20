# Shortcuts settings tests under CPU contention

[Web & Desktop job 156000416295](https://github.com/goat-si/goat/actions/runs/50557583359/job/156000416295)
timed out on the unassign/reset test before four more failures. The goal was to
separate a merge regression from a timing issue and preserve the UI checks.

## Diagnosis

On Linux with Node 26.12.1 and Vitest 5.1.2, run the ShortcutsSettingsScreen
file with the CI worker cap of six. Pin the test process and two CPU workers
to one core to reproduce contention. The CI runner’s exact scheduling is unknown.

| Revision | Unassign/reset | File result | React act overlap warnings |
| --- | ---: | --- | ---: |
| Parent 475bbc545b14bc45d31e6c89f1553db8d7f8a295 | 6257 ms | 5 failed | 8 |
| Merge 485f7b5362502b67722279c8b1666c2bcff0706a | 6156 ms | 5 failed | 8 |
| Fix f6a5e4292c3370b5cb710e52a4876f0e2e331e87 | 2732 ms | 9 passed | 0 |

The merge passed all nine without contention. The four downstream cases also
passed in isolation under contention. At apps/web/src/ShortcutsSettingsScreen.test.tsx:214
on the merge, edits repeatedly rendered the full list. The timer-based flush helper
at line 33 could still be inside an asynchronous act when Vitest timed out and
began cleanup. Both revisions failed at the same five assertions.

## Change and proof

Use the existing search input for row edits. The Add case keeps both toggle
commands visible. The full list and Escape cases stay unfiltered, and conflict
detection still uses allRows. Await the React work for each interaction and
remove the timer drains. All deadlines, assertions and production behavior are preserved.
An additional assertion verifies that the restored row exists.

The focused Vitest run covering seven files passed 70/70. Web typecheck,
changed-file oxlint and git diff --check passed. Independent Codex gpt-6.1-terra
high default review of the test commit found no blockers.

NOT RUN: Full CI, the complete web suite, desktop builds or release gates.
