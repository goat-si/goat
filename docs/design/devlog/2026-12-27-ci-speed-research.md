# CI speed research: release CI and pull request Fast CI (2026-12-27)

Read-only. No workflow, variable or run was changed. Nothing was built.
Base read: goat2 at 4bd4fa0f998c. Times are minutes unless marked. "Measured" comes from the Actions API, job logs or
cargo timings. "Inferred" is a conclusion or simulation from those numbers.

## Short answer

- The release waits for one thing: compiling Rust on the two Windows runners. In 51997003634 that chain ended at minute
  184.5. The next slowest leg ended at 55.1. Nothing done to Linux, macOS or arm64 Linux shortens a release today.
- goat2-pen-rust is compiled after the host on the same runner, and most of that time is a second compile of
  goat2-contracts. Moving it out of the serial path saves a median of 31.9 min (22.4 to 37.5 over 17 releases).
- SignPath is not the problem. It takes 1.7 min in the latest run, and its Windows runners started without a wait.
- Pull requests with Rust changes wait for "Fast Windows Rust check". It downloads the Windows SDK again every time
  (median 8.7 min), because the cache it asks for does not exist.

## Part 1: release CI

### Critical path (measured)

| Stage | 50422319782 (12-19) | 51997003634 (12-26) | On the path |
|---|---:|---:|---|
| Queue and prepare | 1.7 | 0.3 | yes |
| Dispatch, validate, notices, Windows runner queue | 6.9 (4.2 queueing) | 2.5 (no queueing) | yes |
| Windows leg that ends last | arm64 95.6 | x64 178.3 | yes |
| - Rust host compile and link | 86.2 (waiting for the parallel cross-build) | 128.8 | yes |
| - goat2-pen-rust | not built | 37.5 | yes |
| - cache restore | 0.0 | 0.4 | yes |
| - SignPath, all requests | 1.2 | 1.7 | yes |
| - packaging | 2.2 | 4.3 | yes |
| - checkout, installs, web build, verify, upload | about 6 | about 5.6 | yes |
| Handoff to the release run | 2.7 | 3.4 | yes |
| Assemble | 6.9 | 37.1 (31.6 of it deltas) | yes |
| Publish and mirror | 10.2 | 8.1 | yes |
| Total | 124.0 | 229.8 | |
| Desktop linux x64 ends at | 35.8 | 55.1 | no |
| Desktop linux arm64 ends at | 39.8 | 53.2 | no |
| Desktop macOS ends at | 27.2 | 44.6 | no |

With deltas off, the same run would take about 198 min (inferred, 229.8 - 31.6).

First-attempt successes since 12-21 (measured):

| Run | Windows chain ends | Next slowest leg ends | Assemble | Publish |
|---|---:|---:|---:|---:|
| 50743945373 | 158.6 | 32.5 | 5.2 | 4.2 |
| 50856639926 | 113.0 | 56.6 | 8.0 | 5.8 |
| 50979112779 | 157.6 | 36.8 | 4.8 | 7.6 |
| 51044985762 | 162.2 | 32.7 | 13.0 | 5.0 |
| 51203871342 | 157.6 | 43.9 | 18.6 | 5.5 |
| 51427698100 | 167.4 | 63.9 | 24.3 | 6.9 |
| 51580780865 | 174.7 | 43.9 | 31.3 | 9.7 |
| 51644675327 | 136.7 | 44.2 | 29.5 | 6.3 |
| 51766771353 | 152.8 | 46.8 | 24.9 | 6.2 |
| 51894103357 | 181.4 | 47.2 | 31.3 | 10.6 |
| 51997003634 | 184.5 | 55.1 | 37.1 | 7.9 |

### The Windows leg

Measured over the 17 successful native Windows runs since 12-21. Columns are separate medians, so they do not add up.

| Leg | Total | Host build | Pen build | SignPath | Packaging | Cache restore | Rest | Range of total |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| x64 (slower leg in 14 of 17) | 163.1 | 119.6 | 31.9 | 1.6 | 4.1 | 0.4 | 5.6 | 109.0 to 178.3 |
| arm64 | 150.4 | 117.2 | 21.9 | 1.5 | 2.5 | 0.5 | 6.2 | 85.8 to 158.6 |

What changed between the two runs (measured):

- The 12-19 run cross-built the host on four parallel Ubuntu jobs. GOAT2_WINDOWS_HOSTED_XBUILD was set to off on
  2026-12-21T05:27Z. Since then each Windows runner compiles host, then Pen, in series.
- The switch had a reason. In 20261220.1 and 20261220.4 the win-arm64 cross-build failed in five Windows runs (six jobs): two shutdown signals with
  exit 143 (156055923159, 156324594481), two 110 min limits (156283194495, 156324594529) and two lost runners
  (156408648840, 156520743904). Memory pressure fits, but the logs do not prove it. No win-x64 cross-build failed.
- Steps with no real dependency on each other: Pen after host. Third-party notices also run a second time in the Windows run (1.2).

Two facts limit what caching and luck can do:

- The dependency cache is hit on Windows when it exists, usually as a partial match. In the logs where I counted crates, 73 to 140
  of about 650 were then compiled. 51045146045 had a full match on both legs and still needed 114.2 (x64) and 117.2 (arm64). x64 host builds still took 75.7 to 128.8 with a hit and 75.9 to 128.8 without one.
  The workspace crates dominate, and rust-cache never stores them.
- Host builds fall in two groups for the same work: x64 76 to 96 or 112 to 129, arm64 60 to 76 or 112 to 122. The likely cause
  is hosted runner speed (inferred). It moves a release by up to 50 min.

### What holds up the end of each build

Cargo timings exist only for the linux-arm64 cross-build, five runs. The other legs upload none. Windows order comes from
log timestamps.

| linux-arm64, host command | 24.4 | 25.2 | 26.2 | 26.3 | 26.4 |
|---|---:|---:|---:|---:|---:|
| Total | 25.1 | 19.5 | 22.6 | 29.2 | 33.0 |
| goat2-contracts (lib) | 22.2 | 18.7 | 19.4 | 24.0 | 27.7 |
| goat2-host-core | 13.2 | 10.3 | 10.4 | 15.0 | 15.8 |
| goat2-host-ws | 9.7 | 6.5 | 6.0 | 11.5 | 10.3 |
| goat2-host-mcp-dispatch (one unit since 25.2) | 7.7 | 5.0 | 5.5 | 8.2 | 7.8 |
| goat2-host lib (one unit since 25.2) | 2.6 | 0.8 | 0.6 | 0.9 | 0.9 |
| goat2-host-cli (one unit since 25.2) | 1.8 | 0.7 | 0.7 | 0.7 | 1.0 |
| goat2 binary link | 2.0 | 0.2 | 3.0 | 5.0 | 4.2 |

- goat2-contracts starts in the first second and ends in the last minutes. About 90% of it is code generation. A unit's time
  includes waiting for a free core, so it is not all its own work.
- It has 1,564 types that derive both ts-rs and JSON Schema code. That code is needed to generate files, and since #7417
  goat2 schema prints committed files. I found no runtime use outside the crate by text search.
- Pen compiles it again. Both commands give goat2-contracts the same features, but its dependencies (serde, serde_json,
  schemars, regex-automata, zeroize) get different ones, so Cargo cannot reuse it. With a warm cache the Pen
  command compiles 10 crates. The last one starts at minute 5.5 and the build ends at 37.4 (160769124880).
- Pen needs goat2-contracts only through goat2-engine-api, from which its non-test code uses only process, spawn_guard and
  path_env.

codegen-units = 1 is unlikely to be the cause. The three crates got faster in the first nightly that had it, and Windows host builds
already took 121 to 125 before it. The runs are not a controlled comparison. goat2_host_size_stage1 is not on origin, so I could
not read its numbers.

Why the other legs grew (measured): Pen adds 14.4 on linux x64, about 16 on linux-arm64 and 5.2 on macOS. In 26.4 every crate on
linux-arm64 ran about 1.5 times slower than in 25.2.

### Cache keys

| Leg | Saved by | Restored | State |
|---|---|---|---|
| Windows native | ci.yml warm-windows-native-cache, goat2-release-v2-<key> | same key | matches, usually a partial hit; missing in all 8 legs of the first four successful tag runs after 12-21T06Z and in 2 of 4 legs on 12-25 |
| Windows cross | ci.yml warm-windows-xbuild-cache | same key | matches; no entry today, and the route is off |
| linux x64, linux-arm64 | nobody | rust-cache is hosted-only, these run on lidge | cold: 765 to 782 of all units compiled each time on linux-arm64 |
| macOS | not in GitHub's cache | local to the Mac | not determined |

### Failed or cancelled releases since 12-19

| Run | First failure at | Run ended | Cause |
|---|---:|---:|---|
| 50575099915 a1 | 62 | 87 | win-arm64 cross-build, exit 143; rerun passed |
| 50619163022 | 22 | 27 | cua-driver download step failed on Windows x64; cancelled |
| 50632892620 | 18 | 23 | macOS app build failed; cancelled |
| 50647849219 a1 to a4 | 66 to 114 per Windows run | 805 in total | win-arm64 cross-build, four times; a5 passed natively |
| 50850470971 | 0.1 | 31 | dispatched from goat2, which may not deploy to goat2-release-mac |
| 50949157428 | 33 | 167 | macOS dSYM missing |
| 51263856239 | 47 | 62 | linux x64 upgrade check |
| 51332552753 a1, a2 | 61, 213 | 299 | linux-arm64 cross-build: 60 min limit, then the lidge runner was lost |
| 51493347854 a1 | 207 | 207 | publish step; rerun passed in 2 |
| 51714609815 | 36 | 181 | binary size ceiling |
| 51864408329 | 37 | 65 | binary size ceiling |
| 51969868693 | 30 | 177 | binary size ceiling (macOS) |
| 52023843324 | 1 | 4 | dispatched from goat2: macOS deploy rule and the SignPath ref check |

Three runs that could no longer publish kept going for 133, 145 and 147 min.

### The gate before the release

A release also needs a green lane=full run on its SHA. In 40 runs since 12-20, 19 ended green. Eight were green at the first
attempt (median 42.0). Eleven needed a rerun (median 71.9, extra 29.6, rerun delay included). The tests that failed and then passed
on the same SHA differ almost every time. Only archived_child_thread_notification_cancels_subagent_and_skips_reopen did it twice.
The last job is usually Rust tests (core): 33.5 plus 9.6 of queueing.

## Part 2: Fast CI for pull requests

200 finished ci.yml pull request runs, 2026-12-26 05:25Z to 23:31Z, 151 heads. 101 green, 38 failed, 61 cancelled. One day only.

Wait from start to green gate (first attempt, no drafts):

| Kind | Runs | Median | p90 |
|---|---:|---:|---:|
| Rust changed | 53 | 27.4 | 61.4 |
| TypeScript only | 14 | 14.1 | 37.6 |
| Docs or native apps | 11 | 4.4 | 11.5 |

| Job | Green | Median | p90 | Queue median / p90 / max | Failed | Cancelled |
|---|---:|---:|---:|---|---:|---:|
| Fast Windows Rust check | 77 | 22.1 | 31.8 | 0.2 / 12.3 / 31.2 | 8 | 33 |
| Fast Rust check | 84 | 14.7 | 21.2 | 0.3 / 13.9 / 27.9 | 1 | 33 |
| Fast TypeScript checks | 88 | 8.7 | 11.0 | 0.2 / 14.1 / 36.0 | 20 | 30 |
| Wire budget | 55 | 10.8 | 13.0 | 0.2 / 8.4 / 19.8 | 3 | 3 |
| Repo Hygiene | 152 | 2.5 | 2.8 | 0.3 / 9.2 / 21.0 | 5 | 28 |
| Detect changed areas | 167 | 0.4 | 0.5 | 0.3 / 10.7 / 30.9 | 0 | 20 |
| PR Rust tests (opt-in) | 39 | 15.8 | 26.7 | 1.1 / 18.4 / 35.6 | 29 | 24 |
| PR Web & Desktop (opt-in) | 27 | 6.6 | 7.9 | 0.9 / 16.2 / 41.5 | 24 | 23 |
| PR Rust clippy (opt-in) | 12 | 8.5 | 9.9 | 1.0 / 9.3 / 22.2 | 1 | 20 |
| Native iOS (opt-in) | 0 | - | - | 5.0 / - / 21.6 | 17 | - |
| Native Android (opt-in) | 19 | 61.2 | - (max 78.9) | 0.1 / - / 9.0 | 4 | - |

The two native rows come from up to 40 finished runs per workflow, not from the 200. Hosted queueing was concentrated at 05Z
(median 14.7), 06Z (7.1) and 12Z (8.0).

Fast Windows Rust check was the last job in 43 of the 53 Rust runs. In 19 of 19 sampled logs:

- the SDK cache xwin-cache-v0.24.2-x86_64-pc-windows-msvc was not found, and cargo printed nothing for
  6.0 to 13.8 min, median 8.7;
- the fast-check-windows dependency cache was not found, and 553 to 616 crates were compiled.

Both are saved only on goat2, where this job is skipped after a normal merge. No other job writes them. The Linux check does
restore a cache, from 12-20, as a partial match in 17 of 17 logs.

### Why jobs failed

| Class | Count | Evidence |
|---|---|---|
| goat2 already red | 16 of the 20 TypeScript failures | host-core-src-lines at 88,070 of 88,000 in 12 pull requests from 07:18Z to 08:45Z; fixed by a7eba6cac56 |
| Probably goat2 already red | most PR Web & Desktop failures | the same desktopHolds, PreviewSessionIntegration and boot bundle tests in 2 or 3 pull requests, and in a lane=full run |
| Native iOS, every run | 17 of 17 | SavedThreadsTests testThreadsThatTheFirstAnswerLeftOutLeaveTheSavedList failed in all 17 across branches |
| Flaky, passed on rerun of the same SHA | 4 jobs in 3 runs | host-it-3-of-3 (52003973240, 51971452784, 51964615726) and web unit-2-of-3 (51964615726), a 5 s test timeout |
| Infrastructure | 2 seen | Detect changed areas hit its 5 min limit (160544486672); a runner shutdown signal on Native Android (160751588658) |
| Real, own change | 8 Windows, 5 Hygiene, 3 wire (one branch), 1 Linux | compiler, discipline, parity and budget errors |

No fast job changed from red to green on the same SHA. The flakes were all opt-in jobs.

### Cancelled runs that look like failures

- PR Fast Gate was red 90 times. 43 of those were cancelled runs, because the gate runs with always() and counts a cancelled job as
  a failure.
- PR labeler: 32 of the last 100 runs cancelled, 0 failed. 29 of the 32 have a green run on the same SHA. Each label or edit event
  cancels the run before it.
- PR Evidence: 37 of 100 cancelled, 32 with a green run on the same SHA. 12 failed; the three logs read were missing screenshots.
- ci.yml restarts on every label event. 49 of the 200 runs repeated a head already tested: 27 replaced a cancelled run (180
  runner minutes lost) and 22 followed a finished one.

### Repeated work and checks without a unique catch

- Rust is compiled separately by Fast Rust, Fast Windows, Wire budget (9.7 of 10.8 is its build), clippy and each test shard.
- PR Web & Desktop repeats the web typecheck and the ratchets of Fast TypeScript checks (2.6 and 2.2).
- In this sample Fast Rust check and PR Rust clippy caught nothing alone: their one failure (51914323525) was also caught by Fast
  Windows. Fast Windows caught 7 that Fast Rust missed. Rust lint, Windows cross-lint and Windows unit tests never failed in 38 or 39
  full runs. The installer signature test is 1.2 of the 2.5 min of Repo Hygiene and never failed.
  One day of pull requests is too little to remove any of them.

## Ranked fixes

Savings are on the critical path. They do not add up fully.

### Release

| # | Fix | Saves | Basis | Files | Risk | Size |
|---|---|---|---|---|---|---|
| R1 | Build goat2-pen-rust for Windows in its own parallel hosted job and hand it over as the cross-build parts are | median 31.9, 37.5 in the latest | simulated from 17 measured runs; 160769124880, 160769124812 | goat2-windows-release.yml, scripts/release/signpath-workflows.test.ts, docs/RELEASE.md | Low. Host binary unchanged. Two more hosted Windows runners | quick |
| R2 | Stop the run when a gate that a rerun cannot fix fails (size, dSYM, upgrade check), and check host size before the tag | 133 to 147 on a failed release, 0 on a good one | measured: 50949157428, 51714609815, 51969868693 | goat2-release.yml, ci.yml, scripts/release/host-size.ts | Low. Do not stop on lost runners: a rerun reuses the finished Windows leg | quick |
| R3 | Rerun only the failed tests inside the same lane=full shard, and report them as flaky | about 30 before 11 of 19 releases | measured delay, inferred saving | scripts/ci-rust-tests.sh and its test | Medium. Must print every flake, or it hides real races | quick to medium |
| R4 | Put the ts-rs and JSON Schema derives and codegen of goat2-contracts behind a feature that release builds leave off | about 12 per 10% of host build time removed; the true share is unknown | inferred | crates/goat2-contracts, goat2-parity, goat2-client-wire, goat2-client-rich, goat2-host-cli tests | Medium. Touches 1,564 types, and feature unification can turn it back on | larger |
| R5 | Move process, spawn_guard and path_env out of goat2-engine-api, so Pen no longer needs goat2-contracts | 0 after R1; up to about 14 on linux x64 and 5 on macOS, off the path | inferred | crates/goat2-engine-api, goat2-pen-*, Cargo.toml, layer rules | Low to medium | larger |
| R6 | Start the Windows legs without waiting for the second notices job | 1.2 | measured | goat2-windows-release.yml | Low | quick |

A single cargo command for host and Pen would also avoid the second compile (median 26.9 if Pen then adds 5, inferred). It turns on
HTTP/2 in the host's hyper and changes three other host dependencies, so R1 is safer.

Not worth doing now: switching both Windows targets back to cross-builds (win-arm64 failed in five runs), or cross-building only x64
(arm64 then sets the time). Larger hosted runners could remove the slow group, but cost and SignPath acceptance are unknown.

### Pull requests

| # | Fix | Saves | Basis | Files | Risk | Size |
|---|---|---|---|---|---|---|
| P1 | Save the Windows SDK cache on goat2 from a scheduled job | median 8.7 in the job; Rust runs 27.4 to about 22.1 | measured; simulated over 53 runs with 8.5 | ci.yml, windows-release-cache-refresh.yml, .github/scripts/windows-release-cache.cjs | Low, 131 MB | quick |
| P2 | Shrink the Android Gradle cache and drop its old entry | 0 directly; keeps P1 and the Windows caches alive | measured: 5.3 and 5.0 GB of 14.8 GB, against the 10 GB budget the workflows name | native-android.yml | Low | quick |
| P3 | Refresh fast-check and save fast-check-windows in the same job | a few minutes, unknown | inferred | as P1 | Low, more cache space | quick |
| P4 | Check the ratchets on each goat2 push, or make merges test the combined result | no minutes; 16 false failures in 90 min that day | measured cause, inferred effect | ci.yml | Low; about 3 min per merge | quick |
| P5 | Do not restart Fast CI for labels that are not ci:* | up to 49 of 200 runs | measured count | ci.yml | Medium. A skipped gate must not count as a pass | medium |
| P6 | Show cancelled gate, labeler and evidence runs as neutral | no minutes; 43 of 90 red gates | measured | ci.yml, pr-labeler.yml, pr-evidence.yml | Medium, same reason as P5 | medium |
| P7 | Repair the iOS suite on goat2 | no minutes; the label cannot go green today | measured, 17 of 17 | apps/mobile-ios | Low | larger |

### Order

1. P2 before P1 and P3, or the new caches are evicted again.
2. R1 and the lane that removes the Go Pen edit the same workflow steps. Land one, then rebase the other.
3. R1 before R4. After R1 the host build alone sets the time, so R4 can be measured cleanly.
4. R5 after R1 and after the Go Pen removal.
5. P5 and P6 together, with one decision about which checks are required.
6. R2, R3, R6, P4 and P7 are independent.

With deltas off, R1 and R6 bring a run like 51997003634 from about 198 to about 159 min (inferred).

## Could not determine

- How much of goat2-contracts is derive code. It needs one timed release build of that crate with and without the derives.
- Why hosted Windows runners fall in two speed groups. The logs name the region, not the CPU.
- Why linux-arm64 was 1.5 times slower in 26.4. In 26.3 eight pull request jobs shared the box. In 26.4 my data shows only the two
  release jobs, but it does not cover every workflow or work outside Actions.
- Whether codegen-units = 1 costs time on Windows.
- Compile against link time on Windows and macOS, since those legs upload no timings. Adding --timings there would answer it.
- Why macOS grew from 15.7 to 26.7 in the app build.
- Flake rates per test. Tests that failed and were never rerun on the same SHA stay unclassified.

NOT RUN: any build, test, dispatch, rerun or workflow change. No proposed fix was tried.

Correction: during the work I said the Linux check was three times slower with -p than with --workspace. That was a misread
log line. The affected-crates mode is faster: 10.0 against 15.1 (7 and 10 runs).
