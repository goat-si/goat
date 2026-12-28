# Aside active-thread MCP bridge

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
- `crates/goat2-aside-acp/src/turn.rs:97` serializes turns per profile with an OS file lock that promises no order.

## Decisions

1. The registry is `crates/goat2-host-ports/src/mcp/aside_turns.rs`, held by the host's existing MCP state. The lease is a
   value in `ActiveRun`. Dropping it removes the entry, so completion, Stop, failure, a failed log write
   (`actor/session.rs:119`) and a dropped actor all end it.
2. The HTTP auth step asks for the thread's grant only for a request with a loopback `Host` and no proxy header. Remote MCP
   Connect builds its own grants and is refused here as well.
3. The upgrade needs a full-access client token with every standard scope, so the token never holds less than the thread it
   acts as, and the thread keeps its own runtime mode and approvals. A confined API thread is never handed out.
4. Several Aside turns at once: `aside-acp` runs the turns of one account one after the other, so among turns of one account
   the only one with output is at work and the queued ones wait. Turns of different accounts can run together, and then no
   one is picked. A turn that is not certain leaves the client an outside client.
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

@@PROOFS@@

## Open Gaps

- Any full-access MCP client on the computer gets the thread during the turn, because Aside's requests carry nothing that
  tells them apart from another program with a full-access token. The setting's text says so.
- An SSH or raw TCP tunnel that keeps the loopback `Host` and adds no header looks local.
- A call retried with the same `clientRequestId` across the start or end of a turn comes from another caller, so it is a new
  call.
- Tools only for outside clients (`mailbox.register`, `mailbox.read`, `mailbox.wait`, `thread.replies_inbox`) are refused
  while the client acts as the thread, as they are for any thread.
- `shareActiveThreadMcp` cannot be changed on another machine through `provider.update`. Settings can.
