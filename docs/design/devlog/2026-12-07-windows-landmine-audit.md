# Windows landmine audit (lane WA)

## Goal
Every fuck-powershell case checked against GOAT 2, and every vulnerable mechanism fixed with a failing-first test proved on Windows, so a Windows user does not hit a known shell, process or path trap. Audit: [windows-landmine-audit.md](../windows-landmine-audit.md).

## Baseline & Audit Evidence
- Base `origin/goat2` `1da163d2504` (includes #4136, #4150, #4153, #4129, #4148). Corpus `lidge-jun/fuck-powershell` `90a53d477f95`, 112 cases, kept in lane scratch (not vendored).
- Five read-only terra (xhigh) passes by category returned rows; the lane re-read each vulnerable and P0/P1 row (inferred from source unless marked observed).
- Corrections made while merging: forge-helper `resolveSpawnCommand` (`shell: true`) has no caller, so cmd-shim-reparses-argv and shell-true-fallback-injects are safe, not P0. Rust std appends only `.exe` to a bare program on Windows, so `Command::new("npm")` in `crates/goat2-host-device/src/device/toolchain.rs:301` never found `npm.cmd`. Of 28 `File::open(dir).sync_all()` folder syncs, 24 were `cfg(unix)` or best-effort.
- First audit: 11 vulnerable, 37 unknown, 32 safe, 32 n/a.

## Plan (as amended)
Docs-first PR, then one fix PR per mechanism in severity order: WA-1 folder fsync (+ `windows-readonly-sync` ratchet), WA-2 bare names and relative PATH entries in Rust lookups (review of the audit added Node for the device hub), WA-3 Job Object for provider children and package installers (on lane W's `windows_job`, #4158), WA-4 staging ACL by SID in one call, WA-5 web basename. WA-6 (verbatim paths to git) was added by the coordinator when PC1 showed `vcs_refs` failing; no corpus case covers it. WA-7 (one PATH splitter, ratchet `windows-split-paths`) closed the last vulnerable row.

## Progress and proofs (2026-12-07)
Every Rust fix: a test-only commit first, then the fix; PC1 (Windows, rustc 1.95.0, scratch checkout, no live host touched) ran both.

| Item | Squash | Proof |
|---|---|---|
| #4159 audit + installer line + PART1 rule | `3f3cf2e6824` | terra review r1 REQUEST_CHANGES (2 P1) folded, r2 APPROVE |
| WA-1 #4163 | `6910655fb7a` | PC1: phones and UI receipt tests os error 5 at `470b3fac9`, pass at `4712f07b4`; Linux ratchet 2/0 before, 0/0 after |
| WA-2 #4165 | `90fe4a41e4c` | PC1: `bare_npm_runs_on_windows` npm not found at `0fc89b2f3`, pass at `7c6d87071`; toolchain 8 passed |
| WA-4 #4167 | `15171dec313` | PC1: staging test with `USERDOMAIN=NO-SUCH-DOMAIN` icacls failure at `f8c29c855`, pass at `6b97ef4df`; owner_acl 7 passed |
| WA-5 #4169 | `19ae7be1ba6` | vitest 2 failed with the source reverted, 15 passed; UI screenshot waived by a maintainer (label only) |
| WA-6 #4174 | `b8d59b7c54c` | PC1: `vcs_refs` 9 failed at `356f01d5f9a`, 13 passed at `5464d6678`; mesh lib 135 passed |
| WA-3 #4173 | `88b3d3d15a5` | PC1: red at `cf834064b1b` (terminate_group after leader exit, ACP group killer, both installer tests fail), green at `27a339c01e2`; load proof 50/50 per test under CPU load (250 passes, 0 failures); first round red `a72efdde9fc`, green `95b09ccf011` |
| #4180 preflight sweeps | `8de84d7629a` | docs: install, redirect, ci, Rust `Command` targets and pen added to the preflight table |
| WA-7 #4181 | `1492a0feb7c` | device lookup test failed at the tests commit `e5c38610d42` on Linux; PC1 red at `e5c38610d42` (`path_hits` returned no hit, device lookup None), green at `9eace94b472` (path_env 4, service 1, device 4, node_inspector 7) and production `cargo check` of every touched crate; review r1 and r2 P1s folded (relative folders: `executable_folders` for program choice, `split_paths` lists every folder) |

CI: on every Rust PR the Fast Rust check (and the Windows check where it ran; it was skipped on #4174) failed only on the private `agent-iphone` fetch (base red, recorded); Repo Hygiene and Fast TypeScript were green and the waiver is in each squash body.

## Decisions
- Folder syncs stay Unix-only on Windows (NTFS journals the rename), as 24 existing sites already did; the ratchet allows ignored results.
- Device lookups take absolute PATH entries only and PATHEXT's spawnable extensions (`.com .exe .bat .cmd`); std quotes `.cmd` arguments and refuses unsafe ones.
- Process trees: one shared kill-on-close job per child (`goat2_engine_api::spawn_guard::ProcessTree`), created suspended and resumed after assignment; Windows group liveness is the job's active-process count.
- Staging ACL: `owner_acl::Pinned::make_exact` (one `SetSecurityInfo`, read back) instead of `icacls` with an environment-derived name.
- Lane W's items (console, `goat2-pen` leak, verbatim terminal cwd, test-compile breaks) stayed W's; W's `windows_job` and `verbatim` helpers were reused.

## Done
What did not improve: the 37 unknown rows were not run on PC1, so they stay unknown; the review P2s are listed under "Fix forward" in the audit. `path-unmatched-quote-swallows` (P3), first filed forward, was fixed in WA-7 so no vulnerable row is left. Hypothesis that died: forge-helper's `shell: true` path was a live P0 (it has no caller). What would refute this direction: a Windows provider whose helpers are meant to outlive it (the job kills them), or a git build that accepts verbatim `--git-dir`.

Found on PC1, not this lane's and pre-existing on `origin/goat2`: `cargo check --workspace --all-targets` on Windows stops at `crates/goat2-parity/src/goat2_runner.rs:992` (`std::os::unix`) and at `crates/goat2-host-screen/src/screen/tabs.rs:9296` and `:9400` (a test helper gated `cfg(all(test, unix))` at `:2550`); reported to the coordinator.

NOT RUN: PC1 runs for the 37 unknown rows; a Windows test that reaches worktree removal's post-move check; a clean-machine run of the new installer line.
