# Rust panic diet, wave 1: host and ACP crates

## Goal

Fewer places where production Rust can panic on a runtime condition. Target: remove at least 200
`.unwrap()` / `.expect()` calls and lower `rust-production-unwrap-expect` to match.

## Baseline & Audit Evidence

- Baseline `612f3c7dc0` (2026-12-23), observed with `scripts/lib/ratchets.ts`: 1901 sites against a
  ceiling of 1943.
- Only files under 1000 lines, outside the files of the open pull requests #7057, #7067, #7075 and #7082
  and outside `goat2-host-screen` and `goat2-host-ws` (#7090).

| Crate | Before | After |
|---|---|---|
| goat2-engine-acp | 289 | 215 |
| goat2-host-forge | 70 | 21 |
| goat2-host-device | 104 | 72 |
| goat2-host-engines | 252 | 220 |
| goat2-host-kit | 57 | 25 |
| goat2-host-slack | 19 | 1 |
| goat2-host-channels | 15 | 1 |
| goat2-host-mesh | 15 | 3 |
| goat2-host-worktree-runtime | 16 | 5 |
| goat2-host-secrets | 16 | 9 |
| goat2-host-assets | 10 | 5 |
| goat2-host-worktree | 8 | 3 |
| All crates | 1901 | 1610 |

## Decisions

- Most sites were poisoned-lock panics. They now recover the guard with `PoisonError::into_inner`, the
  form the workspace already uses.
- The ACP engine keeps its panic on the locks for turn state, permission policy, execute grants,
  attachment files and Copilot routing. Their data decides what an agent may do, so a half-finished
  update must not be trusted.
- The ACP wake gate is recovered on exit, so the host still hears that the agent ended. That exit is
  never recorded as a clean idle reclaim.
- Other sites return the caller's typed error, or carry the checked value instead of unwrapping it.
- Fixed regexes, HMAC key setup, non-zero constants and test hooks are unchanged.
- Only `rust-production-unwrap-expect` is lowered. `--lower` also offered seven unrelated ceilings.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `refactor/foundation-rust-panic-diet-1` | this entry | see the pull request |

## Verification Proofs

- `cargo clippy --all-targets -- -D warnings`: clean for all twelve crates.
- `cargo test`: green for all twelve crates except two tests, which fail the same way on the untouched
  base `aac231cf0d` on the same machine.
  - `scheduled_cleanup_snapshots_removes_restores_and_expires_managed_bare_repo_worktree`
    (goat2-host-worktree-runtime)
  - `a_mutation_that_cannot_connect_is_a_plain_transport_failure` (goat2-host-forge)
- NOT RUN: workspace-wide tests, and a run on another operating system.

## Open Gaps

- If the ACP `state` lock itself is poisoned, the exit path still panics before it reports the exit. This
  needs its own design.
- Other files of `goat2-host-engines` still panic on the provider locks recovered here. They belong to
  #7067 and can follow once it lands. The one to fix first is `Providers::publish` in
  `providers/entries.rs`: after a poisoned lock, a settings change is now saved and the command then panics
  there (review finding, P2).
