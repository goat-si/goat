# Fast Rust checks under 10 minutes

## Goal

`Fast Rust check` and `Fast Windows Rust check` finish within 10 minutes on a pull request, and check no less than before.
Work class C4. Follows P3 of the [CI speed research](./2026-12-27-ci-speed-research.md). P1 (#7533) and P2 (#7531) landed while this
was in work, and this builds on both.

## Baseline & Audit Evidence

Base: goat2 at 7444d9056c. Times in seconds unless marked.

Observed on GitHub: the check step of the last 108 successful pull request runs of each job.

| Job | Crates checked | Runs | Median | p90 | Max |
|---|---|---:|---:|---:|---:|
| Fast Rust check | all | 64 | 806 | 982 | 1174 |
| Fast Rust check | fewer than 60 | 44 | 634 | 820 | 901 |
| Fast Windows Rust check | all | 64 | 1280 | 1867 | 2058 |
| Fast Windows Rust check | fewer than 60 | 44 | 1149 | 1635 | 1853 |

Observed after #7533 landed (09:32Z to 15:30Z, SDK entry restored, dependencies still cold): the Windows check of all crates took 962 at
the median of 15 runs and 1070 with clippy (8 runs), against 756 for Linux (26 runs).

What the causes named in the task turned out to be:

| Claim | Result |
|---|---|
| The Android cache fills the 10 GB | Confirmed: 5.29 GiB of 10.06 GB. The reason is new: `!~/.gradle/caches/build-cache-*` never excluded anything. actions/cache 6.1.0 matches whole paths (`implicitDescendants: false`), so listing `~/.gradle/caches` saves all of it. A run log shows 40 tasks "from cache". |
| `add-job-id-key` splits the cache | Wrong: rust-cache 2.9.3 ignores the job id when `shared-key` is set (`src/config.ts`), and the live key has none. |
| New `fast-check` entries are evicted, or fail to save | Neither: nothing tried. The last save was a warm run started by hand (50673019961, 12-20 20:16Z). All 588 goat2 push runs since then were skipped, because a merged pull request runs no job, and nobody started the lane again. |
| The Windows caches are never saved | Confirmed for the SDK and for `fast-check-windows`: only goat2 may save, and no job that restores them runs there. |
| Clippy on 65 crates causes the 26 minutes | In part. 45 of 108 Windows runs used clippy. In the logs read, the SDK download took 350 to 790 before anything compiled, and over 480 dependencies were then built cold. |
| Linux is slow for lack of a cache | In part: an entry from 12-20 restored most dependencies. The rest is workspace crates, which rust-cache never stores. |

Observed on a 4-core, 16 GB Linux machine with warm dependencies:

- Four crates build one after the other: goat2-contracts (110), goat2-host-core (81), goat2-host-mcp-dispatch (68), goat2-host.
  All libraries take 354 on their own, and the 198 integration tests of goat2-host start after that.
- goat2-contracts spends 40 of its 109 on borrow checking and 36 on type checking.
- The SDK step (`cargo xwin cache xwin`) takes 560 there and is limited by CPU, not by the network.

## Decisions

- **Parallel jobs by target.** Four per platform, and a fifth when goat2-contracts is affected (97 of 623 commits last week).
  The names `Fast Rust check` and `Fast Windows Rust check` stay, and PR Fast Gate now also requires every part to have run.
- **Parallel rustc front end for workspace crates.** Stock rustc needs 422 for half of the goat2-host tests, against 490 for the
  whole job, so splitting alone does not help. With `-Zthreads=4` it is 312. The option is unstable, so
  `scripts/ci-rustc-wrapper.sh` repeats every failure with the plain compiler, whose result counts, and `-Zallow-features=` keeps
  refusing `#![feature]`. `CI_RUSTC_THREADS=0` turns it off.
- **Lints in the same build.** A platform cfg in the diff still lints every selected crate, as before. The task proposed clippy for the
  touched crates and check for the rest. That would build the library chain twice, because Cargo keeps clippy and check output
  apart, and it would drop lints.
- **goat2-contracts has a part of its own.** Its library and unit tests need about 7 GB each. Checked together they got the compiler
  killed at 16 GB.
- **The format check and the script tests** moved from the busiest job to the host parts.
- **Only the warm jobs save.** An entry is never replaced, so a check of some crates must not write the shared key. A warm job saves only
  when every dependency is built, even while a workspace crate is broken.
- **Android leaves the Actions cache.** The first version saved at most 1 GB. See "Native app runners".

Tried and dropped:

| Idea | Result |
|---|---|
| Optimized derive macros (`build-override` opt-level 3) | no gain: goat2-contracts 104 against 107 |
| SDK for x86_64 only, or with 1 or 2 threads | 553 against 560, and unfinished after 580 |
| Front end threads without splitting | no gain: 484 against 490 |
| Caching workspace crates | goat2-contracts changes about every 1.7 hours, which makes such an entry stale |

## Verification Proofs

Every part through the real scripts, whole workspace, warm dependencies, on the machine above. "Check" is 566d927260, which contains
goat2 at f5326184c7. "With lints" ran just before that merge. The old command took 612 at the base.

| Part | Check | With lints | Memory left (MB) |
|---|---:|---:|---:|
| crates | 352 | 412 | 6594 |
| other | 343 | 363 | 6358 |
| host-1 | 325 | 328 | 6411 |
| host-2 | 330 | 325 | 6609 |
| contracts | 138 | 222 | 6188 |

- `cargo --timings` of an earlier split: all 321 workspace units of the old command for 11 crates were in the parts, none missing.
  `scripts/ci-fast-check.test.py` checks the same for every crate as the changed one.
- The front end fell back to the plain compiler in no measured run except one that ran out of memory, before goat2-contracts was split off.

Estimate for GitHub (inferred): the old command for all crates takes 1.32 times as long there at the median, 1.60 at p90 and 1.92
at most. With about 45 seconds of setup and the slowest part at 352 (412 with lints):

| | Median | p90 | Slowest runner seen |
|---|---:|---:|---:|
| Linux, all crates | 8.5 min | 10.1 min | 12.0 min |
| Windows, all crates | 8.5 min | 10.1 min | 12.0 min |
| Windows, all crates, with lints | 9.8 min | 11.7 min | 13.9 min |

Changes that select fewer crates are faster. Windows assumes that both caches are there and that it then runs like Linux: the 200
seconds between them above are about what the cold dependencies cost.

- Independent review (gpt-6.1-terra, xhigh): round 1 found three P1 (lints dropped on reverse dependents, golden tests missed on
  workspace fallbacks, partial warm caches), all fixed. Round 2 raised one P1 about vendor/cua-driver-contract and withdrew it after
  reading the rust-cache source. No P0 or P1 is open.

NOT RUN:

- signpath-workflows.test.ts "split cross-build": it fails on that machine with and without this change, because the test runs cargo
  with no default toolchain. The others pass.
- The Windows target on that machine: it has no LLVM archiver, and toolchains are owner-only. GitHub ran it, see below.
- A save and restore of the new Rust cache entries, and the Windows checks with lints on GitHub.

### GitHub, pull request 7602

Run 52132640582 on dc813a2f0f, every crate, seconds per job from start to end. The Windows jobs found no dependency cache, only the SDK
entry. The Linux jobs restored the entry of 12-20, which no longer matches the lockfile. No platform cfg in the diff, so no lints.

| Part | Linux | Windows |
|---|---:|---:|
| crates | 551 | 477 |
| other | 447 | 575 |
| host-1 | 529 | 568 |
| host-2 | 512 | 421 |
| contracts | 164 | 165 |

All ten are under 600. This is one run. The Windows checks with lints were not part of it and take longer.

## Native app runners

Owner decision 2026-12-27: Android builds run on lidge with a cache on its own disk, iOS builds on mac-studio.

- Trusted runs only, with the runs-on expression of ci.yml. Fork and Dependabot pull requests get ubuntu-latest and xcode-27, as does
  everything while LIDGE_RUNNERS or MAC_STUDIO_RUNNERS is off. The cache policy test evaluates the expression for each case.
- A workflow file cannot protect a runner from a pull request that edits the workflow. That was so before this change. The controls
  outside the file are the approval policy for external contributors (docs/RELEASE.md) and, on lidge, the scaler that cancels
  untrusted runs (ci.yml).
- Android uses no Actions cache. Without one the fast compile took about 7 minutes on a hosted runner. The goat2 push trigger only saved
  the cache and is gone, so a version change on goat2 no longer starts a full Android build. ci:mobile covers it on the pull request.
- scripts/ci-lidge-android.sh gives each slot an SDK (2.3 GB, installed once) and a Gradle home of at most 6 GB at the start of a job.
- mac-studio has Xcode 27.3 as /Applications/Xcode.app. The hosted image keeps 27.2. Any other major version stops the job.
- The release workflows of both apps are unchanged.

Observed on a Linux machine with an empty home: SDK install 25 seconds, second run 0 seconds. The fast compile took 303 seconds with
an empty Gradle home and 14 with an empty workspace and the kept one, which held 1.2 GB.

- Independent review (gpt-6.1-terra, xhigh): round 1 rated the workflow-editing limit above P1 and withdrew it against this change. Its P2,
  a build starting on a nearly full disk, is fixed. No P0 or P1 is open.

NOT RUN: any job on lidge or mac-studio with this change, and the full Android tests with the local cache. The labels are the ones ci.yml
and goat2-release.yml use there today.

## Open Gaps

- mac-studio is one runner and also signs releases. An iOS build and a release wait for each other.
- The base did not compile (`NewInput` without `trigger` in a goat2-host-core test), so the timings above used that one line of #7570
  locally. #7570 has landed since.
- Without the SDK entry the Windows check still needs 6 to 13 minutes more. windows-sdk-cache.yml looks for it every six hours.
- A slow runner can still pass 10 minutes. The remaining floor is the chain above, first of all goat2-contracts (R4 of the research).
- Eight jobs start where two did. Each is shorter, but a Rust pull request holds more hosted runners at once.
- The merge starts fast-check-cache-refresh.yml, which starts lane=warm-fast-cache because `fast-check-windows` is missing. Until that
  run ends, Windows checks still build their dependencies.
