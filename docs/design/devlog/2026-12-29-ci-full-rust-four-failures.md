# Four Rust failures of the lane=full run 52424886561

## Goal
The four Rust tests that failed in the full CI run of `2861c220c9` no longer depend on how the machine schedules them.

## Baseline & Audit Evidence
Baseline `ea5e95304c` (2026-12-29). Observed: the panic lines in the CI job logs. Inferred from the code: the order of events
behind each one. An independent read-only audit of the plan (Opus 5.6, high) agreed with all four causes and found no P0 or P1.

| Test | Observed in CI | Cause |
|---|---|---|
| `an_inbound_session_ends_an_ordinary_wait` | "its session reached us", `pen_links_memory_sync_tests.rs:684` | Product: the memory sync loop subscribed at its first poll, so a trigger sent between the spawn and that poll was lost until the next round, up to 300 s later |
| `a_cold_bot_session_drops_a_large_context_and_keeps_a_warm_or_small_one` | 1 start, expected 2, `bot_runtime.rs:1578` | Test: the card is idle before the end-of-run hook stamps the idle clock, and that stamp replaced the test's |
| `a_pick_cancelled_while_it_waits_starts_nothing_and_the_thread_is_stopped_again` | the started input still queued, `queued_start.rs:215` | Test: the fake engine records a turn before the host logs its input as delivered |
| `the_default_data_folders_keep_the_users_ssh_files` | ETXTBSY, `pen_ssh_isolation.rs:99` | Test: a sibling test's fork inherited the write handle of the copied `goat2-host` |

## Decisions
- The loop subscribes when it is called. Its two callers are unchanged.
- No timeout was raised and no fixed sleep was added. `goat2-host-core` is untouched.
- The owner asked to skip local test runs and leave them to CI.

## Active Branches/SHAs
| Branch | Scope | Tip |
|---|---|---|
| `fix/ci-full-rust-four-failures` | the four fixes | the commit that adds this entry |

## Verification Proofs
- `cargo check` of both crates and the three changed host test files -> exit 0.
- The new mesh test -> failed with the old `sync.rs` (0 dials, expected 1), passed with the fix. The mesh test that failed in CI
  passed once.
- `rustfmt --check` on the changed files -> exit 0. `check-discipline.ts` -> 0 findings.

NOT RUN: the three changed host tests, repeated runs and runs under load, the full suites, Clippy, `cargo fmt --all --check`,
`pnpm check:ratchets`, the review of the final diff.

## Open Gaps
- `vault_fence_git.rs`, `vault_fence_host_folders.rs` and `vault_fence_commands.rs` in `crates/goat2-host/tests` copy
  `goat2-sandbox-exec` in process and may hit the same ETXTBSY. Not checked in practice.
