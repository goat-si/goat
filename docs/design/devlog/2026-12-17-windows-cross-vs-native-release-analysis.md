# Windows release times on hosted Linux and Windows runners

## Decision on 2026-12-17

Keep the hosted cross-build enabled for now and raise its limit to **110 minutes** on both architectures.
Try native Windows in a controlled dry run before choosing the default. Historical native ARM64 builds
were much faster, but the last native samples predate the separate SignPath workflow and the code has
changed. The timeout change buys time for slow jobs. It does nothing to speed them up.

| Choice | Advantage | Cost or uncertainty |
| --- | --- | --- |
| Hosted cross-build (default) | Rust runs alongside Windows preparation. Recent signed-release workflow history covers this route. | Two extra Ubuntu jobs, CRT downloads, ARM64 compiler shim and artifact transfer. Both Windows runners still wait. |
| Native (`GOAT2_WINDOWS_HOSTED_XBUILD=off`) | Removes both Ubuntu builds, the xwin download and the host artifact transfer. Earlier ARM64 results favor a trial. | Rust runs in sequence with the Windows steps. Current build time, cache reuse and output parity need a matched run. The switch changes both architectures. |

For a comparison, use the same commit, channel and signing policy in isolated release dry runs, alternating
the switch and restoring its previous value afterward. Compare repeated cache misses separately from hits.
Record runner queue time, Rust step, time to verified handoff, PE imports, install and host smoke tests,
and all three signing results on both targets. Prefer native if it consistently reduces time to handoff
without more failures or runtime differences.

## What failed

Observed on `1687a62e926d7cee050ff2412da11c6fbcee4d89`, nightly 20261216.3, parent 49808740162
attempt 1, Windows run 49808905452. Times below are UTC on December 16.

- ARM64 job 153460744216 started at 13:34:19. Its Rust cache log reported a miss. The build step
  started at 13:34:42 and cargo-xwin spent 13m05s downloading the MSVC CRT. The median download
  across the 13 successful ARM64 builds below was 8m34s.
- The last compiler warning summary appeared at 14:15:30. GitHub cancelled the build step at
  15:04:32 after 89m50s. The job annotation records the 90-minute maximum. Cleanup still found
  rustc running. Setup counted against the job limit. The logs cannot isolate the time spent in
  code generation or linking, or tell us when the build would have finished.
- The Windows ARM64 poll reported the cancelled job at 15:04:43, before signing. The x64 job
  153460744241 finished in 50m04s. In run 49368428646, ARM64 job 151934806110 took 89m04s
  despite a similar 13m08s CRT download. Cold builds already had little margin at 90 minutes.

## Measurements

Observed with `gh run list --repo goat-si/goat --workflow goat2-windows-release.yml --limit 15`
on December 16 UTC. The snapshot ran from 49077515542 through 49828475033. Exclude the in-progress
retry 49828475033 and the cancelled ARM64 build from completed timings. Include the successful x64
build in that cancelled run. All 13 other runs succeeded.

For native history, query `goat2-release.yml` with `--created '2026-12-04..2026-12-08' --limit 80`.
Select successful **Build Rust host binaries** steps inside Desktop windows jobs, excluding skipped
builds, self-hosted cross-builds and unknown cache states. For example, 47751750880 (`48779df28aa3`)
missed on both architectures and 47577962372 (`ca1a15057f99`) restored both. Their Windows commands
used the same release packages, target option and feature as the current native path.

Use the latest jobs API for each run and subtract step start from completion. Classify cold by
“No cache found” and warm by a Rust cache restore in the job log, including restore-key hits.
A successful cache action alone can mean a miss. Neither a restored dependency cache nor a new
runner guarantees how much Cargo will recompile.

| Rust build step | Cold median (min–max), count | Warm median (min–max), count |
| --- | --- | --- |
| Hosted cross x64 | 49:57 (45:17–70:15), 14 | No hits observed |
| Hosted cross ARM64 | 71:57 (56:26–88:15), 13 | No hits observed |
| Native x64 | 37:55 (27:42–59:38), 7 | 39:34 (30:13–48:19), 9 |
| Native ARM64 | 29:56 (23:10–37:04), 5 | 30:16 (24:18–35:23), 13 |

All durations are minutes and seconds. The cross step includes the CRT download. The table excludes
setup, packaging and signing. Different revisions and runners confound cache comparisons. The higher
native warm medians do not establish a cache penalty. Cross and native caches have separate keys
(`goat2-release-xbuild-v1` and `goat2-release-v2` plus the matrix key). Only runs on the goat2
branch save them. Tag runs can restore eligible caches.

## Runner and binary differences

GitHub Docs, *GitHub-hosted runners reference*, public repository table, lists 4 CPUs, 16 GB RAM and
14 GB SSD for all three labels. The workflow pins **windows-2025** for x64 rather than using the
moving windows-latest label. ARM64 uses **windows-11-arm**. Both routes need those Windows runners.
The default additionally needs two x64 **ubuntu-24.04** runners. Across the 13 successful recent
runs the matching Windows and Ubuntu jobs started within two seconds of each other. That measures
relative start times only. Shared queues can still delay either route.

Code inspection at `1687a62e926d` in `.github/workflows/goat2-windows-release.yml`:

- Lines 151–196, 303–353 and 386–555 target x86_64-pc-windows-msvc and aarch64-pc-windows-msvc
  with Rust 1.95, locked release dependencies and semantic-onnx-dynamic. Both ship goat2-host,
  goat2, goat2-acp-mcp-bridge and goat2-screen-cell. Native Cargo uses the Windows MSVC environment
  and gets static CRT flags from `scripts/release/rust-path-remap.sh:28`.
- Lines 202–288 use cargo-xwin 0.24.2, the Windows SDK and LLVM on Linux, explicitly adding
  `+crt-static`. x64 uses clang-cl for target C. ARM64 uses a clang driver shim for ring and
  psm C/assembly, translates include and path-map flags and links oldnames. The cross job rejects
  dynamic CRT imports and embedded runner paths. Windows verifies the archive checksums on unpack.
- Lines 653–1076 use the same Windows packaging, installer smoke checks and signing policy for
  either build. SignPath handles binaries, desktop executable and rebuilt installer in sequence.
  Both routes skip the staged speech probe on ARM64. The target ABI and intended runtime behavior
  match. Compiler, SDK and linker differences can change machine code. These checks cannot establish
  byte identity or rule out runtime differences.

## Timeout audit and proof

Workflow commit `5fde7c4214de18bcb6fb08a2ecf4704df7e6bac1` on `goat/c90dd642`.

- `.github/workflows/goat2-windows-release.yml:151–157,386–430,606–632` gives each parallel host
  build 110 minutes and the matching Windows poll 120, including 10 for start skew and polling.
  The 210-minute Windows job leaves 45 minutes after that wait and three 15-minute signing steps.
- `.github/workflows/goat2-release.yml:1374–1381,1481–1500` already allows 300 minutes to poll.
  Prepare (15) plus the slower parallel leg (210) leaves 75 for queueing. The 330-minute parent
  job has another 30 for dispatch and handoff. Its separate unsigned build route is unchanged.
- The new budget test in `scripts/release/signpath-workflows.test.ts` failed on the baseline
  (90 versus 110). With the change, actionlint 1.7.11 with ShellCheck passed, the pin checker
  covered 13 files, and Node ran 80 tests with zero failures or skips across signpath-workflows,
  windows-handoff, windows-signing, check-workflow-pins and check-discipline. The discipline check
  reported zero findings and `git diff --check` passed.

NOT RUN: New release dispatch, live signing and matched native versus cross runtime comparison.
