# Windows update helper left in an ancestor job (#5892)

## Goal
In-app Windows desktop updates failed on every machine where explorer.exe itself runs in a Job Object that allows no
breakaway: the helper stayed in that job, and the launcher ended any helper still in any job ("Windows keeps the update
helper in the job GOAT runs in"). Base: `origin/goat2` `82fa011ed01701049c8e7bf6b8e0b59bacda23c7`.

## Decision
- Breakaway leaves jobs only up to the first enclosing job that refuses it (Microsoft Learn, Nested Jobs), so a helper
  still in a job is in a suffix of the launcher's job chain. A process can read its own immediate job with
  `QueryInformationJobObject(NULL, ...)`, and a job's `JobObjectBasicProcessIdList` holds its child jobs' processes too.
- The helper (`windowsHelperScript.ts`) reports, before it locks, waits for or installs anything:
  `job <pid> none | unreadable | 0x<limit flags> <holds GOAT's pid>`, then waits up to 60 s for `go <pid>` in its own
  `install-helper-<id>.go`, else exits 13 holding nothing.
- GOAT decides with the pure `windowsHelperJobVerdict`: no job, or an immediate job that holds GOAT's own process and
  is not `KILL_ON_JOB_CLOSE` (explorer.exe's), may go on. A job without GOAT's process (made inside GOAT's tree; its
  enclosing jobs are unseen), a kill-on-close job GOAT runs in, and an unreadable job are refused: the helper is ended,
  no go is written, the install lock was never taken, GOAT stays open and the message says to run the installer by hand.
- The launcher (`WINDOWS_HELPER_SPAWNER_SOURCE`) still tries breakaway and its one fallback, and no longer ends the helper
  for being in a job.
- Limit: only the immediate job's flags are readable. A kill-on-close job further out, held by a wrapper that exits
  together with GOAT, would still end the helper; no public API shows enclosing jobs. A refusal carries the helper's raw
  report (`job <pid> ...`) so a real-machine failure names the job that refused it.
- The job report and the ready answer each get the full ready timeout (PowerShell start plus the probe's compile).

## C-Gate round 1
- opus-5-5: no P0/P1. P2s fixed forward: raw report in the refusal, the enclosing-job limit stated, a deadline per step.
  P3 follow-up: the host's `breakaway_preflight` (`service/windows_detached.rs`) has the same ancestor-job refusal
  for unmanaged server restarts.

## Server "another update is running"
That text only comes from `goat2-host update` failing to take its file lock (`update/activation.rs` `lock_file`).
The lock is held by a running `goat2-host update` process and the OS releases it when that process exits. The desktop
helper never takes or holds it. The reporter's second error was `update --stage-only` from the dialog running while
another updater (the earlier apply's detached updater, or the automatic round, which was on) was still running. No
desktop or host path that leaves the lock held after the helper fails was found, so the Rust code is unchanged.

## Verification
- `pnpm --filter @goat2/desktop typecheck`: pass.
- `node --test 'src/updates/*.test.ts'` (apps/desktop, the package's runner): 319 pass, 0 fail, 5 skipped.
- RED: `windowsUpdateInstaller.test.ts` against the previous installer and helper script fails (the verdict and
  handshake do not exist).
- NOT RUN: a real Windows run with explorer.exe in a no-breakaway job (no Windows machine in this lane).
