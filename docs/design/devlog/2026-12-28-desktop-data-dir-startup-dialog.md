# Startup dialog for a refused or uncreatable data folder

## Goal
A desktop launch whose data folder is refused (#7616) or cannot be created (#5723) shows the #5639 startup error and exits 78. A
refused folder is never created, written to or named.

## Baseline & Audit Evidence
Base `0ead223485d6`, Linux, Node 26.12.1, Electron 45.7.0 under Xvfb. This closes the open gap of
[2026-12-28-secret-boot-fence-composer-tests.md](2026-12-28-secret-boot-fence-composer-tests.md).

- Observed: with either kind of folder, `prepareDesktopDataDir` threw at `apps/desktop/src/main.ts:190`. Electron printed the exception
  to stderr and stayed open with no GOAT message. The process was still running until it was killed.
- Observed: showing the dialog instead of throwing is not enough. `main.ts` is evaluated to its end after a problem, and
  `RotatingLogFile` makes `<data folder>/logs` with its parents, Chromium makes `userData` before the app is ready, and
  `gpuCrashFallback.ts` writes its state file there. With that change alone the new tests fail with "the refused folder was created".

## Decisions
- `prepareDesktopDataDir` returns a `DataDirProblem` and never throws. A refused path is the new kind `refused`, whose `path` is null, so
  stderr, the dialog and Copy Details cannot repeat it.
- `checkDataDir` makes the folder, checks that it can be written and starts `failStartupOnDataDir`. It returns the folder `main.ts` uses
  from there on. For a refused path that is a path below the app's own executable file, where no folder can be made, so no later line of
  `main.ts` holds the refused one and the run writes nothing. Chromium already had to start without a profile folder for a data
  folder that cannot be created.
- Rejected: leaving `userData` unset (Chromium would make a profile in its default place in the home folder), and a private temp folder
  (the first version: `TMPDIR` can be the refused folder under another name, and the folder needs a cleanup).
- Bench mode does not start after a data folder problem: its marks could go into the refused folder.
- A folder that cannot be created keeps its path in `main.ts` and in the message, as an unwritable one did before.
- The write check in `dataDirBootstrap.ts` had the same name, `prepareDesktopDataDir`. It is now `checkDataDirWritable`.
- New text `dataDirRefusedHelp` in nine languages. This dialog itself is English, because no catalog is loaded before the first window.

## Active Branches/SHAs
| Branch | Owner | Scope | Base |
|---|---|---|---|
| `fix/desktop-data-dir-startup-dialog` | lane FIX-DATA-DIR-STARTUP | desktop startup, one desktop string | `0ead223485d6` |

## Verification Proofs
- `mainStartupDataDir.test.ts` runs the real `main.ts` with a stand-in for Electron. Its first 6 tests ran on the base: 5 failed at
  `main.ts:190` and the normal launch passed. The 4 tests for the review findings failed before their fixes. All 10 pass now.
- Real Electron, unpackaged bundle: a credential name, a hidden character, a folder in a read-only parent and a path below a file each
  show the dialog and exit 78. For the refused two the folder does not exist afterwards. With `TMPDIR` inside or
  behind a refused folder, that folder stays empty. A normal launch opens its window.
- Boot chunk: 196,182 bytes before, 196,616 after, of 200,000.
- Independent read-only review (gpt-6.1-terra, xhigh), two rounds. The first found three P1 and one P2, the second one P1.
  - Fixed (P1, both rounds): the temp folder of the first version could be inside the refused folder or be the folder it links to. There is
    no temp folder any more. This last change came after round 2 and was checked by the tests and the runs above only.
  - Fixed (P1): bench mode after a refusal.
  - Fixed (P2): a line break in a path split the one stderr line.
  - Not changed (P1 in round 1, a reasonable follow-up in round 2): `NODE_COMPILE_CACHE`, see Open Gaps.
- The full desktop suite, typecheck, ratchets, oxlint and discipline results for the final commit are in the pull request text.

NOT RUN: the packaged app, macOS and Windows, the web browser project, any Rust test (no Rust file changed).

## Open Gaps
- P3: a `NODE_COMPILE_CACHE` variable that names a refused folder still creates it. Node acts on it before the first line of `main.ts`.
  Observed on the base too, with an unpackaged Electron, so `main.ts` cannot prevent it. Next step: decide whether packaged builds
  should ignore the variable.
- P3: Chromium prints two cache errors to stderr when it has no profile folder. They name the executable's path, not the refused one.
