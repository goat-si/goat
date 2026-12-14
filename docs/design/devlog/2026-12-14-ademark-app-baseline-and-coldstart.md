# Stage 3 Desktop cold start and ADEMark app baseline

## Goal

Measure the built Desktop through the real composer and a local scripted response. Reduce redundant startup work while keeping provider discovery and the first embedded browser operation intact.

## Baseline & Audit Evidence

- Observed on 2026-12-14. The clean fetch and worktree matched `f9f9aaaad904edd0e6a557cadf46bc2fb2727ed6`. Disk preflight passed with 145 GB free. The reported 5.9 s paint, 777 MiB idle and one or two host children had no matching sample metadata in this checkout.
- The runner is `scripts/bench/ademark/run.ts:610-685`. In v2, A1 ends at usable composer with ready host, A4 measures Enter to the first assistant body, and A5 sums tree RSS. Paint is a different event. See `apps/desktop/src/bench/benchProbe.ts:72-100` and `scripts/bench/ademark/footprint.ts:159-178`. Summed RSS includes shared pages more than once.
- **Trend only.** This shared Apple M5 Pro (15 cores, 48 GiB, Darwin 27 arm64) remained unregistered. `node scripts/bench/ademark/run.ts --mode preflight` exited 1 with 139.23 GB free, 13.81 MB swap, 1.188 busy cores over five seconds and one live host. The coordinator approved trend measurements. No cache purge, host shutdown or global settings change.
- An official run needs a reboot into a dedicated benchmark account with no other host, zero swap, less than 0.1 busy core, at least 40 GB free, 60 Hz, AC power, no sleep, indexing, sync, updates or backups. Follow `scripts/bench/ademark/README.md:61-84`. Only then register verified hardware as official, provide noninteractive cache purge permission and run matching release packages without a debugger with `--official --drop-caches --runs 7 --idle-ms 60000 --gate`.

## Decisions

1. One editor scan per shell answer already fans out across the editor catalog (`apps/desktop/src/mainReady.ts:109-119`, `apps/desktop/src/shell/externalLauncher.ts:761-781`). Share macOS directory reads within that pass. Keep PATH precedence, launch-time executable checks, Zed detection and fresh scans. GOAT 1 at `916b5ccc1b2:packages/shared/src/editor.ts:106` also searches both Applications roots.
2. Let the first preview request create the persistent browser partition under the existing lock. The guest config awaits its handlers (`apps/desktop/src/preview/ipc.ts:458`), as in GOAT 1 at `916b5ccc1b2:apps/desktop/src/ipc/methods/preview.ts:355-365`. GOAT 1 also primed the session eagerly at `apps/desktop/src/window/DesktopWindow.ts:290`. Global cookie and cache clears must still reach the unopened profile. The default Electron session for the app window stays unchanged.
3. Keep login-shell discovery. The Desktop passes `GOAT2_SHELL_ENV=desktop` and the host skips its own PATH probe (`apps/desktop/src/main.ts:323`, `crates/goat2-host/src/main.rs:210-215`). The Desktop wait also covers uncached proxies and credentials (`apps/desktop/src/mainReady.ts:101-132`).

## Active Branches/SHAs

`goat/c4d09687` from `f9f9aaaad904`. Editor scan change `0e531f25d5c0`, preview change and main measurement series `e72790f1295a`. The later clear-error fix and its own measurement are recorded below.

## Verification Proofs

- Built with `cargo build --release --locked -p goat2-host --bin goat2-host` stamped with the base commit, `pnpm --filter @goat2/web build --base=./` to scratch and `pnpm --filter @goat2/desktop build` for each arm. Both use the same verified host version `0.0.0+f9f9aaaad904` and production renderer.
- A scratch executable per arm launches Electron 45.5.0 with the built Dev entry, explicit `GOAT2_HOST_BIN` and `GOAT2_WEB_DIST`, a mock keychain and disabled background networking. Each cold launch gets fresh HOME, TMPDIR, data, Electron user data and a free host port. Warm uses the same sample home. The macOS profile denies host and main access to the account home outside scratch, external network and external editor launches. Chromium helpers use their own sandbox. No inspector, install or account seed. The application and host are real. `--engine fake` selects the scripted engine in `crates/goat2-host-engines/src/engine/fake/mod.rs:1-5`, so A4 excludes a live provider.
- RED observed 20 system Applications reads instead of one. Before the preview change, the startup guard and both unopened-profile clears failed (zero clears instead of one). GREEN editor suite 15/15, focused startup, browser and IPC suites 55/55.
- `pnpm --filter @goat2/desktop test` with a scratch HOME and `GOAT2_TEST_CHROME` pointing to real Chrome with a mock keychain and background networking and component updates disabled, 1,980 passed, five skipped, zero failures. The first real-Chrome attempt stalled and was stopped. The isolated Chrome rerun passed 4/4. `pnpm --filter @goat2/desktop typecheck` passed.

### Startup trace

A separate scratch copy of each bundle recorded monotonic event times relative to the ADEMark spawn clock. A side-effect import recorded Electron ready, window creation, first successful health fetch and session creation. The copied preload reported entry and buffered Paint Timing events on the wall clock, aligned once to the main clock. Allow millisecond rounding for renderer events. The trace also counted directory reads by root. These are individual diagnostic launches. Timed ADEMark comparisons use the unmodified bundles.

| Milestone in ms | Base | Change |
| --- | ---: | ---: |
| Main module probe | 103.2 | 161.5 |
| Electron ready | 173.8 | 242.1 |
| Window created | 234.8 | 313.7 |
| Preload | 292.5 | 379.9 |
| Renderer first paint | 331.6 | 418.4 |
| Ready to show | 405.2 | 509.1 |
| Host health 200 in main | 519.2 | 745.8 |
| First contentful paint | 599.6 | 754.4 |
| Usable composer report | 636.1 | 810.7 |

Observed editor listing calls fell from 52 to 6 (system Applications 20 to 1, home Applications 20 to 4, Toolbox 12 to 1). Rejected reads are evicted, so missing directories can be retried within a scan. Electron sessions created fell from three to two. The slower trace already lagged by 58 ms at module entry. These counts demonstrate avoided work. They do not establish a user-visible speedup.

### Host-only measurements

`node scripts/bench/ademark/run.ts --mode host-boot --engine fake --runs 7 --settle-ms 0` with the same release binary behind a scratch sandbox launcher measured the tree immediately after the first health 200. The first batch overlapped the tail of repository checks (3.29 busy cores at preflight). The second followed the diagnostic app launches.

| Median | First batch | Second batch |
| --- | ---: | ---: |
| H1 announcement, ms | 142.8 | 163.0 |
| H2 health, ms | 143.7 | 166.3 |
| H3 tree RSS, MiB | 50.3 | 50.4 |
| H4 descendants | 0 | 0 |

One of 14 samples had a child. The standalone host does not run the changed Desktop code. These are repeated controls, so their timing spread cannot be credited to the Desktop change. A separate two-snapshot diagnostic saw a count of two in one sample. The executable names from the earlier snapshot could not identify the processes in the later one.

The next eight diagnostic launches sampled direct child names with macOS libproc at roughly 1 ms intervals for 550 ms. Seven caught short-lived helpers. Observed names included `id`, `ls`, `chmod`, `scutil` and `git`. None showed a login shell. A simultaneous name and RSS process table at H2 found zero descendants in all eight. The host publishes its record at `crates/goat2-host/src/server.rs:573`. macOS checks ACLs with `id` and `ls` and strips inherited staging ACLs with `chmod` (`crates/goat2-host-service/src/host_process.rs:211-227,261-263`, `crates/goat2-host-kit/src/staging.rs:14-16`). Fleet names the machine with `scutil` (`crates/goat2-fleet/src/label.rs:75`). These checks are not candidates for PATH caching. No host change.

To identify the short-lived pair, separate diagnostics sampled 9 ms and 35 ms after H2. In the third of five 35 ms launches the same process table captured two live Git children (H4 = 2). Direct child samples placed Git around 39–42 ms after the health response in that launch. A scratch Git forwarding probe classified the operation as `rev-parse` and observed repository root and common-directory queries. Compare `crates/goat2-host-projects/src/projects/repository_identity/mod.rs:199` and `crates/goat2-host-forge/src/forge/git_actions.rs:466,501`. These names identify repository discovery, without proving a unique caller or the identity of the earlier unobserved child. Deferring that work would require checking project and worktree consumers outside the authorized startup scope. No evidence supports dropping the login shell or the ACL checks.

### Full idle window

One additional interleaved pair with `--runs 1 --idle-ms 60000` completed. A1 was 608 to 622 ms, A2 602 to 595 ms, A4 482.3 to 506.7 ms, A5 782.3 to 781.7 MiB, A5b 120.173 to 119.782 MiB, A6 0.138% to 0.170%. Both arms exceeded the first-word and memory budgets. The short runs below serve as startup repetitions only.

A side observer sampled the app tree twice inside that idle window, 50.05 s apart. No PID changed. RSS is the second process table snapshot. Wakeups are macOS `proc_pid_rusage` interrupt wakeup deltas scaled to a minute, distinct from CPU use and package idle wakeups. Helper roles are inferred from their footprints and corroborated by Electron process metrics in the trace and graphics library versus network file use in the changed run.

| Process | Base MiB | Change MiB | Base wakeups/min | Change wakeups/min |
| --- | ---: | ---: | ---: | ---: |
| Electron main | 230.0 | 230.1 | 999 | 979 |
| Renderer | 285.5 | 284.1 | 1,741 | 1,767 |
| GPU | 99.1 | 99.6 | 6,841 | 6,791 |
| Utility | 53.3 | 52.9 | 6 | 10 |
| Host | 111.8 | 112.3 | 1,944 | 1,941 |
| caffeinate | 1.9 | 1.9 | 0 | 0 |
| Tree, rounded separately | 781.6 | 781.0 | 11,530 | 11,487 |

The post-turn inhibitor matches the 60 s grace in `crates/goat2-host-kit/src/keep_awake.rs:181-202`. It is separate from observations at boot. A5 is sampled later and can differ from this snapshot.

### Paired startup repetitions

Ran `node scripts/bench/ademark/run.ts --mode app --engine fake --scenario first-word --runs 7 --idle-ms 3000` with both launchers, their full SHAs and separate output files. The first series alternated base then change. The repeat reversed order after preflight measured 0.765 busy cores. Each cell shows median ± raw MAD. The last column pools the 14 samples per build with equal weight. RSS here is sampled after only three seconds. Use the 60 s pair for settled memory and CPU.

| Metric | Base first | Change second | Change first | Base second | Pooled base → change |
| --- | ---: | ---: | ---: | ---: | ---: |
| A1 usable, s | 0.639 ± 0.026 | 0.675 ± 0.048 | 0.643 ± 0.024 | 0.643 ± 0.01 | 0.641 → 0.653 |
| A2 relaunch, s | 0.591 ± 0.025 | 0.6 ± 0.036 | 0.581 ± 0.011 | 0.608 ± 0.031 | 0.5995 → 0.5855 |
| A3 created, ms | 33.5 ± 4.1 | 35.6 ± 3.6 | 28 ± 6.8 | 23.5 ± 1.1 | 30.45 → 33.7 |
| A4 first word, ms | 504.1 ± 7.6 | 505.8 ± 4.1 | 493.9 ± 6.3 | 493.1 ± 11.1 | 500.6 → 497.9 |
| A5 tree, MiB | 816.5 ± 2.9 | 815.4 ± 3.4 | 815.2 ± 2.6 | 813.7 ± 1.6 | 814.6 → 815.3 |
| A8 typing, ms | 24.9 ± 2.5 | 26 ± 3.1 | 24 ± 1.7 | 22.6 ± 2.8 | 24.15 → 24.35 |
| C8 handler, ms | 20.8 ± 4.4 | 23.5 ± 3.4 | 16.3 ± 3.5 | 14.1 ± 1.1 | 18.65 → 20.95 |

- Base first A1 (ms) 613, 639, 629, 635, 686, 734, 898.
- Change second A1 (ms) 675, 640, 627, 611, 706, 852, 728.
- Change first A1 (ms) 608, 630, 619, 681, 866, 663, 643.
- Base second A1 (ms) 637, 632, 653, 667, 655, 643, 637.

The first series' A1 median increased by 36 ms (5.6%). In the reversed series both medians were 643 ms. Pooled A1 increased by 12 ms, A2 decreased by 14 ms, and A4 decreased by 2.7 ms. Both within-series A4 comparisons were slightly slower after the change. The pooled A4 difference is not a repeatable improvement. The observed work reduction justifies this small change. The measurements do not demonstrate faster cold start or lower idle memory.

### Repeating the comparison

1. In each build, write a Dev build stamp with the code commit and actual host version. Set aside the resulting Desktop package manifest and dist together. Use an identical Electron build, host and web dist on both sides when only Desktop changes.
2. Point each `--app` argument to a scratch launcher. Keep the harness-provided HOME, TMPDIR, host port, data directory, fake engine and FIFO settings. Set CFFIXED_USER_HOME and ZDOTDIR to that HOME, restrict PATH to system tools, and set the web dist and host binary explicitly. Run Electron with the corresponding package directory, `--user-data-dir` under that sample's data directory, `--disable-background-networking` and `--use-mock-keychain`. Protect the real account with filesystem restrictions before launching. A packaged release should instead use its own resources in a dedicated account.
3. Pass `--app`, `--sha`, `--out` and matching `--app-b`, `--sha-b`, `--out-b` to the command above. Swap the two triplets for the repeat. Use `node scripts/bench/ademark/run.ts --mode gate --run before.json --compare after.json` to report both. A fresh sample home is cold app state. File caches remained warm.

### Review follow-up

The first review of `2673974ea6ce` flagged failure isolation. Two tests confirmed that a failed default-profile open prevented the global operation from clearing an already registered work profile. Because this could leave cookies and permission decisions behind, the lane treated it as a privacy regression to fix before publication. Commit `91b66ab44403` attempts the clear on every registered profile before surfacing the initialization failure. It also tests rejection and retry within one editor scan and a pending preview session that fails before the guest config can return. The combined editor, startup, browser and IPC tests passed 74/74. No additional work runs on the startup path.

The rebuilt `91b66ab44403` and original base were compared again with the same 60 s idle command. In base → change order, A1 was 1024.0 → 1122.0 ms, A2 738.0 → 646.0 ms, A4 512.2 → 504.1 ms, A5 798.4 → 781.3 MiB, A5b 129.72 → 121.845 MiB and A6 0.067 → 0.058 percent. This single pair is reported separately. The base itself varied between the two full runs.

### Checks and open gaps

- `pnpm lint:oxlint` on all seven changed TypeScript files, `pnpm check:ratchets`, `node scripts/check-discipline.ts f9f9aaaad904 HEAD` and `git diff --check f9f9aaaad904 HEAD` passed on the measured code.
- NOT RUN: official measurements, signed release packages, live provider responses or non-macOS measurements. No changes to the machine registry. A dedicated account and the official procedure above are needed before treating budget breaches as release gates.
- The renderer and main process account for most RSS. The GPU helper accounts for most interrupt wakeups in this small sample. The first preview now pays partition initialization. Its interactive latency was not measured.
