# Windows desktop updater: helper spawn, NSIS rename retries, exit-7 recovery, concurrent helpers (#4764)


## C-Gate review round 2 on `94fdd2919b`: no P0/P1
- P2 fixed forward in `ebf8e8af87`: the helper also accepts a registered, missing `<running>.update-old` (the
  interrupted-recovery state the installer adopts), so an in-app retry is not refused.

## Goal
Fix the Windows in-app update path reported in #4764 (audited at `origin/goat2` `3f0af70281e`; this lane starts at
`e3ba18d2d3`). Scope: `apps/desktop/src/updates/**` and `scripts/release/windows-nsis-script.ts` plus their tests. No
Rust host-service files (#4763/#4765), no manifest signing policy (#4762).

## Plan (C4)
1. Helper launch (`applyVerifiedUpdate.ts` `startIndependentWindowsHelper`). The hidden launcher stops starting the helper
   through `Diagnostics.Process` with redirected pipes. It calls `CreateProcessW` (Add-Type P/Invoke) with
   `bInheritHandles = FALSE`, no `STARTF_USESTDHANDLES`, and `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP |
   CREATE_BREAKAWAY_FROM_JOB | CREATE_UNICODE_ENVIRONMENT`; on `ERROR_ACCESS_DENIED` (a job without
   `JOB_OBJECT_LIMIT_BREAKAWAY_OK`) it retries once without breakaway (same rule as the host's
   `spawn_with_breakaway_fallback`, #4673). The helper gets its own hidden console, so its standard handles (and those of
   `setup.exe` and the relaunched app it starts) are console handles: no unread pipe, no `ERROR_BROKEN_PIPE`, no 4 KiB
   stall, and no handle of the launcher (Node's stdout pipe) leaks into the long-lived helper.
2. NSIS (`windows-nsis-script.ts`). Every swap `Rename` (install -> `.update-old`, `.update-new` -> install, restore
   `.update-old` -> install) retries up to 20 times, 500 ms apart (~10 s), before taking its existing failure path
   (exit 4 / 5 / 7). Recognise the exit-7 state: `$INSTDIR` is `<default>.update-old` and `<default>` is missing -> rename
   it back (with retry), re-register `InstallLocation` = `<default>`, then run the normal update. Rename still failing ->
   exit 7 again, still registered where it is. The test interpreter (`windows-nsis-update.test.ts`) learns `Sleep`,
   `IntOp +` and transient rename faults.
3. Cache rename (`ElectronUpdaterAdapter.ts`): `rename(partPath, finalPath)` retries on `EPERM`/`EBUSY`/`EACCES`
   (10 tries, 250 ms -> backoff, ~5 s) through a tested helper in `updateCache.ts`. File stays <= 1000 lines.
4. Concurrent helpers (`windowsUpdateInstaller.ts`):
   - per-invocation script `install-helper-<hex>.ps1`, removed by GOAT once the helper proved it runs (PowerShell has
     parsed it by then); older `install-helper*.ps1` leftovers are removed before a new one is written.
   - GOAT refuses before quitting when `install-helper.lock` is held (Node opens it; a share-none holder answers
     `EBUSY`/`EPERM`).
   - the helper takes the lock before it writes the ready marker; a busy lock writes `busy <pid>` and exits 12, so GOAT
     stays open and says an update is already being installed (no 300 s spin against the other helper's new app).
5. Paths: `assertDefaultInstallFolder` compares long paths (`fs.realpathSync.native`, injectable) so 8.3 names
   (`C:\Users\MICHAE~1\...`) pass, and also accepts `<default>.update-old` while `<default>` is missing (exit-7 recovery
   runs in-app). `pruneUpdateCache` / handoff record / `validateVerifiedArtifactForInstall` compare Windows paths
   case-insensitively.
6. Up-front notice: `classifyDesktopUpdateInstallation` gains `windows-custom-folder`; `detectDesktopUpdateInstallationNotice`
   checks a packaged Windows app against `%LOCALAPPDATA%\Programs\<appName>` so the person sees `installationNotice` before
   a ~300 MB download.
7. Helper checks before `setup.exe /S`: registry `InstallLocation` must be the folder GOAT runs from (else
   `install-location`, exit 7, previous app started); when the running exe is Authenticode `Valid`, `setup.exe` must be
   `Valid` with the same signer subject (else `signature`, exit 8). Unsigned builds stay as today (Ed25519 already gates).
8. `relaunchInBackground` reaches the helper (`-Background`), which starts the app with `--goat2-background-relaunch`
   (`main.ts` already shows the first window with `showInactive`).

Not done, on purpose: `/REBOOTOK` / `MOVEFILE_DELAY_UNTIL_REBOOT` for a stuck `.update-old`: the folder stays marked and the
next run removes it (#4262 design), which a delayed delete would race.

## Verification plan
`node --test` for `apps/desktop/src/updates/*.test.ts` and `scripts/release/windows-nsis-update.test.ts`; `pnpm -r typecheck`
(desktop), `pnpm check:ratchets`, `scripts/check-discipline.ts`; PowerShell parse check of the helper and launcher with a
scratch `pwsh`.

NOT RUN (planned): a real Windows update inside a `KILL_ON_JOB_CLOSE` job (no Windows host in this lane).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat2_updater-win-helper-4764` | #4764 lane | this fix | see report |

## Plan audit (codex gpt-6.1-terra xhigh, round 1) and how it was folded in
- P1 denied breakaway can still be KILL_ON_JOB_CLOSE: the helper starts suspended; after a start without breakaway,
  `IsProcessInJob` true ends it and the install fails before GOAT quits ("Windows keeps the update helper in the job
  GOAT runs in"). Breakaway that works needs every job in the chain to allow it, so the helper is in none.
- P1 exit-7 recovery end to end: `assertDefaultInstallFolder` resolves the default from the existing
  `%LOCALAPPDATA%\Programs` (long form), accepts `<default>.update-old` only while `<default>` is missing, and the
  start inspects the default's own `.update-new`. NSIS moves the stranded install back (retried), re-registers
  `InstallLocation` at once, then the normal update removes the owned `.update-new` or stops at a foreign one (exit 6).
- P1 script cleanup race: no global cleanup; each start removes only its own `install-helper-<id>.ps1` once the helper
  answered (ready or busy) or failed to start.
- P2 handles: explicit NUL standard handles (`STARTF_USESTDHANDLES`) with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` = NUL
  only; no console reliance. P2 Authenticode policy: a Valid current exe requires a Valid setup.exe (any trusted signer,
  so renewal or signer change updates; signed -> unsigned refused; unsigned -> anything as before).
  `InstallLocation`: when set it must equal the folder GOAT runs from (recovery compares `.update-old` with itself).
  P2 NSIS normalisation: NSIS compares `$INSTDIR` with `$LOCALAPPDATA\Programs\<app>` case-insensitively and both are long
  paths (registry written by NSIS, shell folder API), so no 8.3 change is needed there.

## Verification (head before review)
- `node --test apps/desktop/src/updates/*.test.ts`: 219 pass, 0 fail. `node --test scripts/release/windows-nsis-update.test.ts`:
  30 pass, 0 fail; the four retry/recovery tests failed (exit 4/5/8 instead of 0/5/0/7) before the NSIS change.
- `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0 (file-lines-over-1000 9/9, ElectronUpdaterAdapter.ts 998 lines);
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings; `tsc --noEmit` of the changed release scripts exit 0.
- PowerShell 7.4.6 (scratch copy): helper and launcher parse with 0 errors; the C# spawner compiles with Add-Type; the
  launcher run on Linux reaches the first P/Invoke and prints one `error ...` line, the path GOAT parses.

NOT RUN: real Windows (Windows PowerShell 5.1 Add-Type, a `KILL_ON_JOB_CLOSE` job with and without breakaway, a Defender
lock, `scripts/release/windows-update-e2e.ts`); no Windows host in this lane.

## C-Gate review round 1 (codex gpt-6.1-terra xhigh) on `47fa020d2d`, fixed in `94fdd2919b`
- P1 partial breakaway from nested jobs: `IsProcessInJob` now runs on every suspended start, breakaway or not.
- P1 recovery killed between the move back and the registry write: the next run finds no app in the registered
  `.update-old` and one in the default folder, and only registers it (test kills the installer after the rename).
- P2 `-CurrentExe` is the long form of `execPath` (`realpath.native`), matching the long `InstallLocation` NSIS writes.
- Re-verified on `94fdd2919b`: desktop updates 220/220, NSIS 31/31 (the new interruption test failed first), desktop
  typecheck exit 0, ratchets exit 0, discipline 0 findings, pwsh parse 0 errors + spawner compiles.



