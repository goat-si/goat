# Windows landmine audit (lane WA)

## Goal
Every fuck-powershell case checked against GOAT 2 and every vulnerable mechanism fixed with a failing-first test, so a Windows user does not hit a known shell/process/path trap. Audit: [windows-landmine-audit.md](../windows-landmine-audit.md).

## Baseline & Audit Evidence
- Base `origin/goat2` `1da163d2504` (includes #4136, #4150, #4153, #4129, #4148). Corpus `lidge-jun/fuck-powershell` `90a53d477f95`, 112 cases, kept in lane scratch (not vendored).
- Five read-only terra (xhigh) passes by category returned rows; the lane re-read each vulnerable and P0/P1 row (inferred from source unless marked).
- Corrections made while merging: forge-helper `resolveSpawnCommand` (`shell: true`) has no caller, so cmd-shim-reparses-argv and shell-true-fallback-injects are safe, not P0. Rust std appends only `.exe` to a bare program on Windows, so `Command::new("npm")` in `crates/goat2-host-device/src/device/toolchain.rs:301` never finds `npm.cmd` (four rows to vulnerable). Of 28 `File::open(dir).sync_all()` folder syncs, 24 are `cfg(unix)` or best-effort; `crates/goat2-host-mesh/src/phones.rs:1343` and `crates/goat2-host-core/src/mcp/remote_dispatch.rs:1355` are not.
- Result: 11 vulnerable, 37 unknown, 32 safe, 32 n/a.

## Plan
Docs-first PR (this entry, the audit, the README/RELEASE execution-policy fix, the PART1 `fp preflight` rule), then one fix PR per mechanism in severity order: WA-1 folder fsync (+ `windows-folder-sync` ratchet), WA-2 bare `.cmd` names in Rust, WA-3 Job Object for provider children, WA-4 staging ACL by SID, WA-5 web basename. Each with a failing-first test; Windows behavior proved on PC1 by a delegated run.

## Progress
- 2026-12-07: audit merged; docs PR opened.

NOT RUN: PC1 runs for the 37 unknown rows; all fix-PR tests (pending their PRs).
