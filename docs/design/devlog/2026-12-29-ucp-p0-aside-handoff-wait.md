# Aside opens a sign-in page that arrives late (UCP P0, PR-1)

## Goal

An agent calls `provider.login` with `handoff: "aside"` and the provider shows its sign-in page a moment after its first
answer. Aside opens that page once, for an account on this machine and for one on another machine.

## Baseline & Audit Evidence

- Baseline `531bb3e7db` (2026-12-28).
- Observed: `auth_local.rs:214-232` and `auth_remote.rs:208-226` started Aside only if the first answer had the address.
- Observed: `crates/goat2-engine-acp/src/sign_in.rs:1098` and `crates/goat2-engine-codex/src/auth_flows.rs:299` answer
  `starting` without one and send it later. The call answered `browserOpened: false` and nothing was opened.
- Observed: `Providers::auth_start` returns a running sign-in as it is, so a second start goes on with the same one.

## Decisions

Made by the lane within the owner's PR-1 brief.

1. `until_page_here` follows the list of providers of this machine. `until_page_on` asks the other machine once a second.
   Both wait up to 20 seconds and answer `PageWait` (`Ready`, `Ended` or `TimedOut`), each with the newest state.
2. Only the sign-in that the start answered counts, by account and flow id. Another one of the same account is ignored.
3. The run's fence is free during the wait. Before Aside starts, the run, its runtime mode and approval are checked again
   under the fence, then the Vault fence, then the sign-in itself, which can have ended meanwhile. If that last read fails,
   nothing is opened.
4. The address is checked against the provider's own hosts after the wait, as for an immediate page.
5. A refusal after the wait says that the sign-in was started and names its flow id. It is never `needs_human` and never a
   transient code: the router would keep that answer under the call's `clientRequestId` for good.
6. A page that did not come answers ok with `pageTimedOut: true`. A new start with a new `clientRequestId` opens it.
7. Without Aside installed, the call is refused before a sign-in begins. The code of `aside_not_available` is now
   `failed_precondition`, because `unavailable` made a retry answer `outcome_unknown`.
8. Two separate calls can still open two tabs. A person who closed the tab needs that.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ucp-p0-aside-handoff-page-wait` | UCP P0 PR-1 lane | `provider_lifecycle/auth_{local,remote,shared}.rs`, tests | see the PR |

## Verification Proofs

- Before the fix, the new local tests: 9 failed, 1 passed (the immediate page, which worked before).
- With the wait for another machine switched off, the 4 remote tests failed: the call answered `starting` at once.
- `cargo test --locked -p goat2-host-mcp-dispatch provider_lifecycle`: 23 passed, 0 failed, on Linux.
- `cargo clippy --locked --all-targets -p goat2-host-mcp-dispatch -- -D warnings`: exit 0. `cargo fmt --all -- --check`: exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. No `.dSYM` bundles in `target/debug/deps`.
- `scripts/disk-preflight.sh`: disk ok (more than 100 GB free), exit 1 because the build machine has no kache and no OpenSSL headers.
  Only builds of this one crate ran there.
- Independent review before the PR (Claude Opus 5.6, high): no P0 or P1, NEAR-PASS. Its text and test findings are fixed.
- NOT RUN: `cargo test -p goat2-host --test provider_accounts_mcp --test remote_settings_mcp`. The build machine cannot link them (no
  `libstdc++` development files).
- NOT RUN: a real provider sign-in with the real Aside, macOS and Windows builds, `cargo test --workspace`.

## Open Gaps

- A sign-in that another one of the same account replaced during the wait is ignored as asked, so the call waits its 20 seconds
  and then answers the last state it saw. Nothing wrong is opened. Ending the wait at once would be a follow-up.
- The guide text of `provider.login` in `crates/goat2-host-mcp-catalog` does not mention the wait or `pageTimedOut` yet. That
  crate is outside this lane's files.
- A failure of the Aside launch itself (`aside_launch_failed`, `aside_handoff_failed`) keeps its old code, so a retry with the
  same `clientRequestId` answers `outcome_unknown`.
