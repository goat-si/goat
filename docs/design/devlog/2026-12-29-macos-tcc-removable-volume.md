# macOS removable-volume prompt and a disk that stopped answering

## Goal

A Mac with GOAT folders on an external disk does not get a "goat2-host would like to access files on a removable volume" prompt
from GOAT's own background work, one unanswered prompt does not stop the machine, and updates keep a grant once it is given.

## Baseline & Audit Evidence

Base `5fdcd83582` (2026-12-29).

- Reported by the owner: the prompt appeared on a headless Mac right after an update.
- Observed in that Mac's logs: the prompt had been open for 16 hours, since about 15 hours before that update. 64 system
  threads waited behind it, 41 of them added in 6 minutes, in rounds one minute apart.
- Observed: every installed `goat2-host` there had the same Developer ID requirement, and no install folder was a link.
- Observed with a preflight that never asks (macOS 26.6.2): a bare binary is known by its path, also with an embedded
  `Info.plist`. The main executable of an app bundle is known by its bundle id.
- From source: folder checks were limited per folder only (`crates/goat2-engine-api/src/fs_gate.rs:22-31`), the pull request sweep
  checks folders every 60 s, four at a time (`crates/goat2-host-core/src/core/pr_sync.rs:23-24`), and it started git after a check
  that had timed out (`crates/goat2-host-forge/src/forge/host/discovery.rs:113-135`).
- Not known: which program and permission opened that prompt, and why reads stalled only after 6 hours.

## Decisions

Decisions 5 to 7 in [macos-tcc-external-volumes.md](../macos-tcc-external-volumes.md). The coordinator approved the design, without the app
bundle and without `AssociatedBundleIdentifiers`.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/macos-tcc-removable-volume-and-update-persistence` | macOS TCC lane | all of the above | this commit (2026-12-29) |

## Verification Proofs

On macOS 26.6.2 (Apple silicon):

- Each regression test failed with its fix taken out: volume limit, remount, internal disk, panicking question, adoption, snapshot
  expiry, document reader, link folder, git after a stalled check, and a message to a worktree on a disk with hung reads.
- `cargo test --lib`: `goat2-engine-api` 292 passed, `goat2-host-ports` 784, `goat2-host-worktree-runtime` 110, `goat2-host-search`
  165, `goat2-host-projects` 427. `goat2-host-worktree` 403 passed and 1 failed because of the temp folder used. That one passed
  with the default folder.
- `goat2-host-forge`: 1005 passed, 1 failed (`a_mutation_that_cannot_connect_is_a_plain_transport_failure`, also fails on the base).
- `goat2-host-core` (commands, actor, pull request, automatic pull) and `goat2-host-mcp-dispatch`: the only failures were 3 and 10 tests
  that refuse a project below `/private/var`, the default temp folder of a Mac. They passed with another temp folder.
- `goat2-host`: `worktree_threads` 36, `worktree_restore`, `workspace_files`, `checkpoint_revert`, `checkpoints_e2e` and
  `pr_card_state` passed.
- `cargo clippy --all-targets -- -D warnings` for the ten touched crates, `cargo fmt --check`, `check-ratchets`, `check-discipline` and
  43 macOS release script tests passed. `crates/goat2-host-core/src` has 0 net lines.
- The code other systems use in `external_volume.rs` was compiled and tested on this Mac by switching the platform condition.
- Independent Opus reviews: the plan (3 blockers, resolved), the code (1 blocker, resolved), and the code again at the last
  commit before the final fixes (no P0 or P1). The fixes for its P2 findings were not reviewed again.

NOT RUN: a real prompt, a real USB disk with a remount, and an update on the affected Mac.
NOT RUN: Linux and Windows builds and tests, and the full workspace suite.
NOT RUN: a signed release build. The requirement was checked against an installed Nightly `goat2-host` and `hc`.

## Open Gaps

- An agent's own command (`find ~`) counts as `goat2-host` and can still make macOS ask. Next step: the owner turns on Full Disk Access
  for `goat2-host` once on such a Mac.
- git that starts for a person's action in a folder that hangs is limited by its own timeouts, not by the volume limit.
- The Git panel uses the ordinary check. If four reads of a mounted disk never return, it stays refused until a person sends a
  message to a worktree there, opens a terminal or saves a file in one, or the disk is mounted again.
- A document on a volume that is not allowed is tried three times in about 71 minutes and then waits for the next host start, also
  when the permission is given in between.
- A link that spells a mount point in another Unicode form is not recognised as leading to that volume.
- Orphaned children of a stopped host still become programs of their own (R5 in the design record).
