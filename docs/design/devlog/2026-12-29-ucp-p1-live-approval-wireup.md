# One click applies a change an agent asks for, and Settings shows it (UCP Track B wire-up)

## Goal

A person asks an agent to change GOAT. The agent sends a plan with `control.run`, GOAT asks once in that thread, and one click applies it. Settings > Security & System > Agent approvals shows what agents may do for a limited time, with Revoke, and what they changed, with Undo.

## Baseline & Audit Evidence

- PR #7724 answered every plan above R0 with `needs_human` and opened no card. It has since landed on `goat2` as `cc8837d6a9`.
- PR #7699 had signed offers and leases, with no caller. PR #7694 had the fleet preflight and the Settings view, both without live data. PR #7686 could compare accounts, and the control path did not.
- PR #7735 landed during this work and split the lease code. That split is kept.

## Decisions

1. **The click is the signature.** `control.run` with a step above R0 opens a card bound to the plan hash, the machines, the risk and every change. An accepted card makes the host's in-memory key sign the offer, and the gate checks binding, expiry and single use. PR #7735 refuses an in-app signature from the asking or the target device. The key for a click in this machine's own app has the reserved id `LOCAL_APP_DEVICE`, so the exception is visible in the code.
2. **Who may click.** The app of the machine itself, or a phone with owner trust. Typed words, linked machines and messenger buttons are refused. Slack gets a notice without buttons and without the plan.
3. **State is read again after the click.** A changed value, also a hidden one, refuses with `approval_state_changed`.
4. **Leases.** One hour, the same run, 10 uses. R1 with any value, R2 only as exactly the change shown. Never for R3, a change that widens access, `remoteLiveAccess` or `computerUseEnabled`. A plan that also has a routine step asks again.
5. **No lock is held while a plan is sent.** Every call with the same `clientRequestId` joins the one that runs. An id is never given to another plan.
6. **Linked machines.** `control.plan` shows the preflight, and `control.run` refuses when a machine of the plan is not ready. A linked machine goes before this one.
7. **Accounts.** A default switch can name the expected address. The owning machine compares it and answers `identity_unconfirmed` or `account_mismatch`, without an address.
8. **Hidden values.** What a person's setting was before stays in memory, for that person's Undo only. It is in no receipt and in no answer to an agent. After a restart such a change has no Undo, because nobody would know what to go back to.
9. **The Vault fence is in no plan.** GOAT takes it only from the person's own device, which a click on a card does not prove.
10. **Settings uses three HTTP routes** (`/api/control/approvals`, `/revoke`, `/undo`) with the UI token and `no-store`. No `ClientFrame` was added. They serve this machine only: a linked machine cannot prove a person's click.

Deleted because nothing live used them: `policy_prep.rs`, `has_no_request`, the second write gate of `control.run`, and the Settings box for unverified agent text.

## Review

Gemini 4 Neon (high), two rounds.

- Round 1 on `62f4b7ced0`: one P0 (a Slack button could approve a card), four P1 (a lock order that could stop the host, a receipt read while its run was going, a lease that carried routine steps along, an id used for two plans) and two P2. All fixed, each with a test.
- Round 2 on `d1f8f125ac`: all seven confirmed, one new P1 (an open card did not keep its id from another plan) and one P3. The P1 is fixed in `bfb37f828e` with a test that failed before. No reviewer has read that fix or `746191f440` yet.
- Open P3: `LOCAL_APP_DEVICE` is reserved by documentation. No enrolment exists today. The first one has to refuse that id.

## Verification Proofs

| Command | Commit | Result |
|---|---|---|
| `cargo test -p goat2-host-mcp-dispatch --lib control` | `746191f440` | 108 passed |
| `cargo test -p goat2-host-channels --lib slack` | tree of `ad2375479d` | 272 passed |
| `cargo clippy --all-targets -- -D warnings`, 13 crates | tree of `ad2375479d` | clean |
| the same for `goat2-host-core`, `goat2-host-mcp-dispatch` | tree of `d1f8f125ac` | clean |
| `cargo test -p goat2-contracts` | `bf67f616d6` | 1148 passed |
| `goat2-host-ports`, `-api`, `-mcp-catalog`, `-engines`, `-control-runtime` | `bf67f616d6` | 1447 passed |
| `goat2-host`: `pen_links_two_hosts`, `remote_settings_mcp`, `remote_settings`, `mcp_control_extended`, `control_cli`, `account_moves`, `vault_fence_callers` | `bf67f616d6` | 142 passed |
| web unit tests in `src/providers`, `src/settings`, `src/i18n` | tree of `62f4b7ced0` | 2047 passed |

Full library suites of `goat2-host-mcp`, `goat2-host-ws` and `goat2-host-mcp-dispatch` on `bf67f616d6`: 22 tests fail on this Mac. The same 22 fail on plain `goat2` `e690fe0976`.

By hand on a scratch host built from `746191f440`, with a scripted agent that calls the real MCP server: approve with a lease, a second change under the lease without a card, approve once, Revoke, and Undo.

- NOT RUN: the full suites after the review fixes and after the merge of #7735. Only the rows above.
- NOT RUN: `cargo test --workspace`, web browser tests, Linux and Windows.
- NOT RUN: an approval from a paired phone, and an account switch between two real machines.
