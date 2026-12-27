# Windows SDK cache for pull request checks (P1)

## Goal

"Fast Windows Rust check" stops downloading the MSVC CRT and Windows SDK on every run. From the
[CI speed research](./2026-12-27-ci-speed-research.md). Work class C2.

## Evidence

- Measured in 19 of 19 sampled runs on 12-26: the cache entry was not found, and cargo printed nothing for 6.0 to 13.8 minutes,
  median 8.7. The job was the last one in 43 of 53 pull requests with Rust changes.
- The action saves the entry only on goat2. The job that uses it on a hosted runner does not run after a normal merge.
- Simulated over those 53 runs with 8.5 minutes less: median wait 22.1 instead of 27.4 minutes.

## Decisions

- A workflow of its own, windows-sdk-cache.yml: every six hours, on a change of the action, or by hand. ci.yml is untouched.
- It runs "cargo xwin cache xwin", which downloads the SDK and compiles nothing. With a complete entry it returns at once.
- The entry holds xwin/ only. cargo-xwin makes its clang-cl and LLVM links fresh on each runner.
- The dependency cache of the same job (fast-check-windows) is left for P3. Its gain is unknown.

## Verification

- The new test in scripts/check-ci-cache-policy.test.ts passes. actionlint 1.7.12 and the pin check pass.
- The subcommand, its XWIN_CACHE_DIR variable and the DONE mark were read in the cargo-xwin 0.24.2 source.

NOT RUN: the workflow (a schedule or dispatch needs it on goat2 first), a restore in a pull request, and the time saved.

## Open gaps

- goat2-windows-release.yml says a restored clang-cl link makes cargo-xwin 0.24.2 fail with EEXIST. Its source removes an existing link
  first. That comment, and its remark that this action caches the whole folder, can be corrected when that file is next edited.
