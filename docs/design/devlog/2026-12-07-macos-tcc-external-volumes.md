# macOS privacy (TCC) on external volumes after updates

## Goal
A Mac whose GOAT folders live on an external volume never blocks on a macOS privacy prompt again after an update:
every GOAT identity that touches the volume needs at most one grant, kept across updates.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `48779df28a` (2026-12-07). Observed on the lane Mac (worktrees on a USB SSD): after the
  nightly.20261207.2 update the host ran from its new stable path, which had no Removable Volumes grant; folders on the
  volume hung until the owner clicked Allow (tccd: "Allowed (User Consent)" from 13:37).
- Observed: tccd and sandboxd logs, measurements R1-R7 in [the design](../macos-tcc-external-volumes.md).
- Observed: the live herdr-core core and holder are their own responsible processes running a versioned `hc`; the
  host's own children attribute to the host.
- Observed: `fs_gate` already reported the stuck folders (907 log lines), with a hint naming Full Disk Access.

## Decisions
- Lane: hc runs from `<data_dir>/bin/hc` on macOS, refreshed by one rename only while no core runs (terra plan review
  P1: never replace a file a core may exec, never stop a running core; hc has no stop-if-idle).
- Lane: the data dir must be on the startup disk (device of `/System/Volumes/Data`), else the bundled hc is kept.
- Coordinator 2026-12-07: the hc-identity probe and the `goat2-pen` children question go to the backlog (P2.md).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_mac_tcc_external_volume` | lane M | stable hc copy, hint, design | see the PR (2026-12-07) |

## Verification Proofs
- `cargo test -p goat2-host-terminal --lib`: 54 passed, 1 ignored (lane Mac). Red first:
  `a_bundled_hc_starts_the_core_from_the_stable_copy_in_the_data_dir` failed before the change (core started from the
  bundled path).
- Lane Mac, separate hc session on the production stable path: one grant (owner click), then three signed hc builds
  at that path all "Allowed (User Consent)" for the core, the holder and a new core; a terminal reading the volume
  every second had no failure across an in-place replacement.
- NOT RUN: a full host update cycle with this change installed (no release from a lane); Linux post-merge run is
  listed in the PR.

## Open Gaps
- hc-identity probe (backlog P2). Orphans of a stopping host (R5). Pen launcher symlink resolves to a versioned path
  (Pen opens no project folders).
