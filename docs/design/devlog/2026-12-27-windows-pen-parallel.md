# Windows Rust Pen in a parallel job (R1)

## Goal

The Windows chain of a release no longer waits for goat2-pen-rust after the host build. Base: goat2 at 08cf8455c053.
Work class C4 (release workflow, signed binaries).

## Evidence

[CI speed research](./2026-12-27-ci-speed-research.md): in 17 native Windows runs the Pen step took 22 to 37 minutes at the end
of the longest job. Without it the slower leg is a median of 31.9 minutes shorter (simulated).

## Decisions

- Job pen_windows builds goat2-pen-rust.exe on windows-2025 and windows-11-arm with the serial step's toolchain, flags and script.
- No cache. Cold Pen steps took 23 to 36 minutes on x64 and warm ones 26 to 37, and both are far shorter than the host build.
  Stable needs no exception, and the warm job's keys stay as they are.
- The leg polls for the job like it does for the cross-build. A job-level needs would put Pen in front of the host again.
- BUILD-INFO names commit, tag, version, target and run id. The leg compares all of them, the file set, the SHA-256 and the printed
  version before signing, and fails on any difference. There is no silent fallback to the serial build.
- The serial step stays for GOAT2_WINDOWS_PARALLEL_PEN=off, so going back needs no commit and no new tag.
- goat2-release.yml is unchanged. With signing off, Windows still builds as before.
- R6 (not waiting for the notices job) is left out. The leg reads that job's output, so it would need its own wait.
- The YAML helpers of signpath-workflows.test.ts moved to release-workflow-yaml.ts, because the file would have passed 1,000 lines.
  No workflow ran that test file. The new one runs in Repo Hygiene.

## Verification

- windows-pen-parallel.test.ts and signpath-workflows.test.ts: 16 of 16 pass. The new tests fail on goat2's workflow and on six
  weakened versions (serial step on, leg needs the job, parallel off by default, record, checksum or version not checked).
- pnpm check:ratchets, check-workflow-pins.py and actionlint 1.7.12 on every workflow: pass.

NOT RUN: the job on a hosted Windows runner, the artifact handover between real jobs, SignPath with it, and the time saved.

## Open gaps

- A Pen job that fails early is noticed only when the leg has finished its host build.
- The other structure tests in signpath-workflows.test.ts still run in no workflow.
- P2 and P1 of the research come next.
