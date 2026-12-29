# Aside active-thread MCP bridge

> 2026-12-29: how a call finds its thread changed. Each call now names its turn, and decision 4 below no longer holds. See
> [Aside concurrent turns](./2026-12-29-aside-concurrent-turn-identity.md).

## Goal

An Aside turn that GOAT runs on this machine can use Aside's one registered `goat2` MCP server as the calling GOAT
thread, when the person turned that on for the Aside account. Off by default. Nothing is added to Aside's settings and
no token is written to disk.

## Baseline & Audit Evidence

Baseline `5720c5a7152` (2026-12-29). Read from code:

- `crates/goat2-host-mcp/src/mcp/http.rs:22` `auth` resolves every `/mcp` request on its own through `McpHost::grant`.
  The transport keeps no session, so a grant never outlives its request (a `subscriptions/listen` stream checks its
  caller again on a timer).
- `crates/goat2-host-mcp-dispatch/src/core/mcp_ops.rs:643` looks in the per-thread tokens first, then in the client
  token store, which gives `McpGrant::outside_client`.
- `crates/goat2-host-core/src/core/host_tokens.rs:7` `issue_token` makes the per-thread grant at engine start.
  `McpState::revoke_grants` drops it with the session.
- `crates/goat2-host-core/src/core/actor/finish.rs:134` is the only place that takes a running turn out of the actor.
  `ActiveRun` lives exactly as long as the turn, also when the actor is dropped.
- `crates/goat2-host-mcp/src/mcp/remote_mcp_policy.rs:409` builds its own outside-client grant for Remote MCP Connect and
  never calls `McpHost::grant`.
- `crates/goat2-aside-acp/src/state.rs:102` locks one session at a time (`session-<acp_session_id>.lock`), so turns of different
  sessions of one account run together. Corrected 2026-12-29: this entry said that turns are serialized per profile.

## Decisions

1. The registry is `crates/goat2-host-ports/src/mcp/aside_turns.rs`, held by the host's existing MCP state. The lease is a
   value in `ActiveRun`. Dropping it removes the entry, so completion, Stop, failure, a failed log write
   (`actor/session.rs:119`) and a dropped actor all end it.
2. The HTTP auth step asks for the thread's grant only for a request with a loopback `Host` and no proxy header. Remote MCP
   Connect builds its own grants and is refused here as well.
3. The upgrade needs a full-access client token with every standard scope, so the token never holds less than the thread it
   acts as, and the thread keeps its own runtime mode and approvals. A confined API thread is never handed out.
4. Several Aside turns at once (replaced 2026-12-29): the only turn with output was taken for the calling one. That rested on
   the wrong statement above, and gave a call of a silent turn or of an outside conversation to another thread.
5. The grant remembers the lease, the run and the client token. Every use (`mcp_caller`) checks that the turn still runs,
   the token still counts and the setting is still on, because a code cell or a subscription outlives one request.
6. `provider.update` takes `shareActiveThreadMcp` on the machine that has the account. Turning it on always opens an
   approval card for that one change, in full access too. An outside MCP client is refused. While the Vault fence is on, only
   the person's own device can change it (it is not in `OPEN_TO_ALL`).
7. The setting is a key of the existing provider config map, and `ServerProviderEntry.shareActiveThreadMcp` shows its value.
   There is no new client frame.

### Audit of the plan (2026-12-29, independent, claude-opus-5-6)

Two findings changed the plan: decision 5 (a kept grant forgot what allowed it) and the approval card in decision 6 (a
full-access agent could turn the setting on by itself). One was not taken: filing idempotency keys under the client token
instead of the thread. Different threads often use the same short key, and would then get each other's answers.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `feat/aside-active-thread-mcp-bridge` | everything here | see the pull request |

## Verification Proofs

Run on macOS on `c01b342b32`, the last commit that changes code, unless a line says otherwise.

| Check | Result |
|---|---|
| `cargo test --locked --no-fail-fast -p goat2-contracts -p goat2-host-ports -p goat2-host-mcp -p goat2-host-engines` | 2976 passed, 0 failed, 1 ignored |
| `cargo test --locked -p goat2-host --test mcp_aside_thread_bridge` | 8 passed |
| `goat2-host` tests `account_health`, `artifacts_mcp`, `board_mcp`, `plan_children`, `mcp_client_tokens`, `provider_accounts_mcp` and the bridge test | 66 passed |
| `cargo test --no-fail-fast` of `goat2-host-core`, `goat2-host-mcp-dispatch`, `goat2-host-control-runtime`, `goat2-host-mcp-catalog`, `goat2-host-api` | 1820 passed, 2 failed, 4 ignored (below) |
| `cargo clippy --locked --all-targets ... -D warnings` for the nine crates above and `goat2-host` | exit 0 |
| `cargo fmt --all -- --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`, `pnpm check:ratchets` | exit 0, 0 findings, no ratchet over its ceiling |
| `pnpm --filter @goat2/web typecheck`, `pnpm check:i18n`, `AsideDetailsFields.test.tsx` (10 tests), on `0fb1847348` | exit 0 |
| `crates/goat2-host-core/src` net lines, `.dSYM` bundles | -1, 0 |

Failures seen, and why they are not from this change:

- `thread_groups::tests::force_stop_answers_when_the_engine_never_stops` fails now and then. Run alone five times it failed
  once here and once on the base `5720c5a7152`.
- `tui_tests::claude_tui_hands_off_a_private_instance_and_releases_it_on_exit` failed with `TMPDIR` under the home folder and
  passes with the default one.
- With the default macOS `TMPDIR` (`/var/folders`), 27 tests of these crates and 4 of `goat2-host` fail, because projects refuse a
  workspace root under `/var`. They pass with `TMPDIR` in the scratch folder, which the two wider runs above used.
- `stdio_pool::tests::timed_out_request_...` (an 80 ms limit) failed once on a loaded machine, then passed in the full run
  and five times alone.

NOT RUN: a real Aside turn against a packaged app. The tests use a fake Aside engine and real HTTP.
NOT RUN: the full workspace suite, Linux and Windows.
NOT RUN: the independent review of the finished code. The coordinator runs it on the pushed head.

## Open Gaps

- Closed 2026-12-29: any full-access MCP client on the computer got the thread during the turn. A call now has to name the turn.
- An SSH or raw TCP tunnel that keeps the loopback `Host` and adds no header looks local.
- A call retried with the same `clientRequestId` across the start or end of a turn comes from another caller, so it is a new
  call.
- Tools only for outside clients (`mailbox.register`, `mailbox.read`, `mailbox.wait`, `thread.replies_inbox`) are refused
  while the client acts as the thread, as they are for any thread.
- `shareActiveThreadMcp` cannot be changed on another machine through `provider.update`. Settings can.
