# The callback of a remote sign-in that Aside opens here (UCP P1, wire-up of PR-7)

## Goal

An agent signs in a provider account on another machine with `provider.login` and `handoff: "aside"`. The page opens in
Aside on this machine and comes back to a loopback address of this machine. GOAT takes that callback here, once, and sends
it to the other machine, so nobody copies an address by hand.

## Baseline & Audit Evidence

- Base: merge `0601328691` of `88978fb14a` (PR-7, #7700) and `origin/goat2` `0d1c424f0c` (with `until_page`, #7688), 2026-12-29.
- Observed: nothing called `SignInHandoffDriver`. For a remote sign-in the browser came back to a port nobody listened on.
  `ProviderOAuthRelay` in `goat2-host-ws` serves only sign-ins that this machine's own window created.
- Observed: on the machine that owns the account, the provider's own program listens for the callback. `accepts_callback` is
  set only when the engine proved that its process owns the port.
- Observed: ChatGPT onboarding adds a suffix to `state`. The relay and Codex accept it, the driver did not.

## Decisions

Made by the lane within the owner's brief.

1. Only a sign-in on another machine gets a listener. A second listener for a local one could take the callback from the
   provider's own program. Local sign-ins are unchanged.
2. `handoff_receiver.rs` keeps the listeners of a host, one for each account, outside `goat2-host-core`. It holds only weak
   handles of the host. The listener opens before Aside starts.
3. `run_until_terminal` runs in a task that the host tracks. A dropped tool call, a cancel or the end of the run does not stop
   a delivery that began. The end of the host does.
4. The answer of a start and of `action: "status"` has `callbackHandoff` with `outcome` (`listening`, `delivering`,
   `unavailable`, `accepted`, `rejected` with `reason`, `expired`, `unknownOutcome`). It carries no address, code or state.
5. A port that is taken does not stop the page: it opens as before and the answer says `unavailable`.
6. A callback that was used is never sent again. For 2 minutes a new start of the same sign-in opens nothing and answers
   `rejected` with `replayed`.
7. A machine that cannot be reached before anything is sent is `rejected` with `host_unreachable`, not `unknownOutcome`.
8. A Vault fence that came on after the page opened refuses the delivery.
9. The suffix of `state` is accepted only for pages of `openai.com` and `chatgpt.com`, with the rule of
   `goat2_engine_api::loopback_callback`. The whole state is still required.
10. `provider.auth_respond` accepts the callback of a Terminal sign-in with `acceptsCallback`, as the contract says. Before, the
    hand-typed way that the answers point to was refused for it.
11. Notes of the PR-7 review: a claim that wins while the receiver leaves is delivered (checked after the last task is over, and
    handed over without an await), and a machine without IPv6 (`EAFNOSUPPORT`) listens on IPv4 alone.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ucp-p1-wire-handoff-driver` | UCP P1 wire-up lane | `provider_lifecycle/`, `provider.login` guide | see the branch (2026-12-29), on top of #7700 |

## Verification Proofs

- Red first, with the seams but neither the wiring nor the fixes: 12 new tests failed, the 35 others passed.
- Windows, final code: `cargo test --locked -p goat2-host-mcp-dispatch --lib provider_lifecycle`: 50 passed, 0 failed, on `562cc6f819`.
- Windows, `562cc6f819`: `cargo test --locked -p goat2-host --test provider_accounts_mcp --test remote_settings_mcp`: 9 and 10 passed, 0 failed.
- Linux, `f6368d37e0` (reported by a test worker): the same `provider_lifecycle` command 51 passed, 0 failed; clippy exit 0; 50 of 50 clean
  runs of `handoff_receiver_tests` and `edge_tests` with `RUST_TEST_THREADS=4` and a busy loop on every core. The final code differs
  from that commit by one static page text and a test helper.
- `cargo test --locked -p goat2-host-mcp-catalog`: 45 passed, 0 failed.
- `cargo clippy --locked --all-targets -p goat2-host-mcp-dispatch -p goat2-host-mcp-catalog -- -D warnings`: exit 0.
- `cargo fmt -p goat2-host-mcp-dispatch -p goat2-host-mcp-catalog -- --check`: exit 0.
- `check-discipline.ts origin/goat2 HEAD`: 0 findings. `check-ratchets.ts`: exit 0, prompt budget 14733 of 15129 bytes. Both ran
  on Node 22 with `--experimental-strip-types`.
- `goat2-host-core/src`: 0 lines changed. Largest changed production file: `handoff_driver.rs`, under 1,000 lines. No `.dSYM`.
- Plan audit (independent, Claude Opus 5.6): NEAR-PASS, its P1 fixed before the build. Review of the diff (independent, Claude
  Opus 5.6): NEAR-PASS with 0 P0 and 0 P1, findings fixed, second look PASS.
- NOT RUN: Linux on the final commit, and the two `goat2-host` suites on Linux (the worker ended while they compiled).
- NOT RUN: a real provider sign-in with the real Aside between two machines, macOS, `cargo test --workspace`.

## Open Gaps

1. The listener lives 2 minutes (the TTL of PR-7). Provider sign-ins live 5 minutes and the window's relay 6. A slow two-factor
   sign-in finds a closed port and has to be opened again. Raising it is a decision for the owner of PR-7.
2. A cancel or sign-out in GOAT's window does not reach this listener, because `goat2-host-ws` and `goat2-host-core` are outside
   this slice. It closes at the next status read of that sign-in or after 2 minutes. Until then the port can be busy for a new
   sign-in from the window.
3. `provider_oauth_relay.rs` has the same `EAFNOSUPPORT` gap that was fixed here.
