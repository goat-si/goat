# MCP OAuth refresh, loopback and session scope hardening

## Goal

An external MCP server keeps its sign-in through network trouble and through two hosts that share a data
folder. A bot whose tool list is empty can call no tool of that server, directly or through another thread.

Class C4 (credentials, authorization). Lane W1-L2.

## Baseline & Audit Evidence

Base: goat2 `e7168acd8a8a2929fe41827ebed43528faf96bf0`. Read from code at that commit.

| # | Finding | Where |
|---|---|---|
| 1 | `rmcp` is declared `3.12` while the lock file holds 3.16.0 | Cargo.toml:130 |
| 2 | Dynamic registration always sends `scope` | goat2-host-mcp/src/oauth/flow.rs:232 |
| 3 | The refresh lock is a map of in-process mutexes. A second process sends the same rotating refresh token, is refused, and marks a good sign-in as ended | flow.rs:653, 765 |
| 4 | A failed refresh has one error for every cause, so the gateway asks for a new sign-in after a 503 or a lost connection. A token that is still valid is not used when an early refresh fails | flow.rs:736-807, gateway.rs handle_gateway |
| 5 | `invalid_scope` is not treated as final, so it is retried on every call | flow.rs is_grant_refused |
| 6 | A server with its own `Authorization` header and an OAuth record silently loses the header. A header-only managed connector is refused when its tool list must be checked first, and otherwise sent without a credential | gateway.rs mint_gateway_token, verify_and_sync_connector_surface |
| 7 | Refusal texts hold the server name, account id, tool name and inner errors as received, without a size limit | gateway.rs:855-885 and later refusals |
| 8 | The callback listener opens 127.0.0.1 only, while `is_loopback_callback_uri` already accepts `[::1]` | goat2-host-ws/src/mcp_oauth_loopback.rs |
| 9 | `allowedTools` is checked only for registered connectors. An OAuth server without a connector record ignores it, also when it is `[]` | gateway.rs handle_gateway |
| 10 | A server that is mounted directly (stdio, or HTTP without OAuth) ignores `allowedTools` and read-only access | oauth/inject.rs |
| 11 | The check on messages between threads compares `tools` and not `connectors`. A bot with an empty tool list can ask a thread without limits to make the call | goat2-host-ports/src/core/cross_thread.rs |
| 12 | A scheduled task that is not bound to a thread starts a new user thread without the bot's limits. Update and run compare project and runtime mode only | goat2-host-mcp-dispatch/src/core/mcp_ops/schedules.rs:306, scheduled_tasks/gate.rs:272 |
| 13 | Queue writes for another machine are forwarded without a look at the bot's limits | extra_dispatch/queue.rs queue_with_host |
| 14 | The record index and the sealed bundle are read, changed and written under an in-process mutex. Two processes can lose an entry, and the next reconcile then deletes that named account's record | goat2-host-secrets/src/mcp_oauth_store.rs save, remove_unindexed_records |

`SessionScope` and `McpHttpAuthMode` do not exist at the base. The searched MCP, dispatch, ports, connector and gateway crates name no
plugin. Plugins appear in the skill crate only, so every external server reaches a session through findings 9 and 10.

Findings 12 to 14 and the correction of 6 come from the plan audit (independent reviewer, two rounds: GO-WITH-FIXES, all six blocking
points taken into the decisions below).

## Decisions

1. **rmcp**: declare `3.16`. The lock file does not change.
2. **Registration scope**: left out when the metadata has `client_id_metadata_document_supported`. The authorization URL keeps its scope.
3. **Record lock** (new `oauth/record_lock.rs`): the in-process mutex first, then an exclusive advisory lock (`std::fs::File::try_lock`) on
   `<dataDir>/secrets/mcp-oauth-record-<sha256 of the storage key>.lock`. The secrets folder is already owner-only and known to a purge. Every
   user of the old lock takes both, in the order server, then account. The key is the one the record is
   stored under, also when a named account still uses the older single record. The record is read again under the lock. The file is never deleted,
   because deleting it would let two holders lock different files. Release is an explicit unlock, since a child forked at that moment can
   hold a copy of the descriptor. The wait is polled and ends after 60 seconds, three times the longest token request. When it ends:
   an early refresh uses the current token while it is valid, any other refresh is transient, a sign-in that cannot be stored revokes its
   new tokens, a sign-out returns an error and leaves the record, and a reconcile runs again after a minute.
   **Store lock** (new module of the token store): one file lock around each change of the index and the bundle, the sweep included. It is taken
   last and never held across a network call. The sealing key is loaded before it, because a keyring can be slow. A store that stays busy counts
   as transient, never as a damaged record. A renewed token is offered to the store up to six times after any error, for at least 6 seconds. A
   refresh is a task of its own, so it stores the new token also when the call that asked for it is gone.
   A token is given out only for the address its record was made for, checked again under the lock and before a retry after a 401.
4. **Refresh result** (internal `TokenFailure`). The current token is used while it is valid when an early refresh ends transient.

   | Outcome | Cases | Record | Gateway answer |
   |---|---|---|---|
   | Final | 400 or 401 with `invalid_grant`, `invalid_client`, `unauthorized_client` or `invalid_scope` | needs sign-in | sign-in action |
   | Transient | no connection, DNS, 408, 429, 5xx whatever the body says, lock wait ended, malformed 2xx without `error` | unchanged | 503 `mcp_oauth_refresh_unavailable` |
   | Rejected | other 4xx, 2xx with `error`, address refused, answer too large | unchanged | sign-in action |

   `invalid_scope` leaves the refresh token unspent, so a sign-out still revokes it.
5. **McpHttpAuthMode** (contracts, not on the wire): `StaticHeader` when the server has an `Authorization` header, else `OAuth`. With
   `StaticHeader` no sign-in starts or finishes, no token is refreshed or sent, and the stored record stays as it is. One resolver returns the
   credential and the address policy for all five upstream paths (gateway call, tool list check, approved draft send, draft read, peer proxy).
   In header mode it uses the header held by the session's gateway grant, in a field of its own that only the resolver reads and that is
   registered for redaction while the grant lives. A path without a grant (the peer proxy, or a session opened
   before the change) is refused with a clear text. The header is bound to the address it was configured for and is refused for any other. A conflict or a transient failure never becomes a call without a credential. The policy
   is the one of the stored record when there is one for this URL, else public addresses only, as today. A sign-in is refused with the
   existing `invalid_request` code.
6. **Refusal texts**: a server name that is not valid is reduced to its allowed characters and 40 bytes. `refusal` and the approval tier refusal
   remove control and direction characters and keep the whole JSON body at 512 bytes or less. A sign-in error has the same limit, for each
   answer of a JSON-RPC batch. Its optional fields (challenge details, hint, scopes) go first, then the message is cut. The kind of action, the
   server and the reason always stay. The broker keeps the whole challenge for the sign-in. A request id longer than 64 bytes goes back as it came and is not counted.
   The answers that ask a person for an approval (drafts and tool tiers) hold one entry of ids and hashes for each held call, because the retry
   needs all of them. They can be larger than 512 bytes. Besides ids and hashes they hold the name of the tool only.
7. **Two address families** for the relayed sign-in listener (new `mcp_oauth_loopback_socket.rs`): it binds 127.0.0.1 and then, at the same port,
   `[::1]`. When `[::1]` is missing or its port is taken, it goes on with IPv4. IPv4 stays the redirect, so client registrations stay valid. `[::1]` is
   the redirect only when the IPv4 address itself is not available, never for a port in use or a refused permission. `Host` must name the address
   of the socket that took the connection. No wildcard address and no `localhost`. The host's own callback stays on the host's IPv4 port.
8. **SessionScope** (contracts): `All` or `Only(names)`, with no default. A missing list is `All`, `[]` is `Only({})`, access Off is `Only({})`. A name
   with a wildcard matches nothing. The gateway checks every `tools/call` of a request or batch before anything is sent, for registered
   and unregistered servers. Read-only access to an unregistered server allows no tool, because nothing verified says which tools only
   read. The bindings are read before the thread's permission is checked, so a bot deleted in between is refused. A direct mount is left
   out when the scope is not `All` or access is not read-write, because GOAT cannot see its calls.
   Access Off and a list of accounts hold for every request to an unregistered server and not only for tool calls.
   For a limited bot the server gets the request as it was checked: written again from the parsed value, and refused when it has another spelling
   of `method`, `params` or `name`. A missing, blank or non-text tool name is refused under every scope that is not `All`. A left-out server is written to the log with the reason.
9. **No borrowed scope**: the message check takes the owning bots and compares `connectors` too (new axis `connectors`, asked or refused
   like `tools`). A pending approval stores both bindings and ends when they change. One helper in the dispatch crate compares a caller's external
   tools with a target's. An orphaned bot counts as allowed nothing. It refuses with `session_scope_escalation`:
   - `queue.edit`, `queue.reorder`, `queue.resume`, `queue.promote_to_steer` and `queued_run.start` on a wider thread. `queue.cancel` and setting a hold stay allowed, releasing one does not.
   - The same queue writes, `thread.send` and schedule writes naming another machine, when the caller is limited. This machine cannot read limits there.
   - `schedule.create` and `schedule.update` that leave a task without a bound thread, and update or run of a task that has none or a wider one.
     Delete stays allowed. A task that cannot be read is refused.
   - A task whose prompt is a team routine (create, update, run). Its steps go to other bots before the bound thread is used.

host-core changes stay at zero added lines in total.

## Tests that must fail first

- Registration body: with client metadata support no `scope`, without it `scope` stays.
- Two brokers on one data folder refresh at once: one request, both get the new token, state stays connected.
- A lock held by another process: the refresh waits for it, and gives up after the limit with the record unchanged.
- Two stores save different accounts at once, then reconcile: both records remain.
- 503, 503 with `invalid_grant` in the body, 429, malformed 200 and a closed port keep the record connected. A token inside the early window is still used.
- 404, 400 `invalid_target` and 200 with `error` keep the record and offer a sign-in.
- `invalid_scope` ends the sign-in and keeps the refresh token for revocation.
- Gateway: a transient failure answers 503 without a sign-in action.
- Header mode: sign-in refused, record kept, configured header sent, no OAuth token sent, a tool call with an empty tool cache works, the peer path is refused.
- Refusals with a long, multi-line or bidirectional server, account or tool name stay at 512 bytes and one line. A sign-in error with 12 long scopes, a long realm, description and address does too.
- Listener: both addresses answer with their own `Host`. The other family's `Host`, `localhost` and a mapped address are refused. A taken `[::1]` port leaves IPv4 working.
- `allowedTools: []` on an unregistered OAuth server refuses a call, a nameless call and a batch with nothing sent upstream. A direct mount is left out for `[]` and for read-only, and stays for read-write.
- Message, queue (here and on another machine) and schedule (create, update, run, both team routine forms) calls from a bot with `[]` to a wider thread are refused or ask the person.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w1_l2_mcp_oauth_scope` | W1-L2 | all of the above | see the pull request (2026-12-24) |

## Verification Proofs

Code tested: `01aa8d3a35f33d4632116d1985def960d64f0946` on goat2 `f2430869aff7241564c3ea1912a699d6ce4355c1`, Linux. The commits after it change this file only.

- Plan audit: two rounds by an independent reviewer. All six blocking points are in the decisions.
- Code review round 1: FAIL with one P1, an approved draft send could take the old `Authorization` header to an edited address. Fixed.
- Code review round 2 on `f6d7585f03`: PASS, 0 P0, 0 P1, 3 P2. The P2 and most P3 findings are fixed after it, so no reviewer has seen
  those fixes: the token bound to its address, a busy store that no longer counts as a damaged record, more tries to store a renewed token, refused key
  spellings and an unreadable scheduled task. The rest is under Open Gaps.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --all -- --check`: clean for contracts, host-secrets, host-ports, host-mcp,
  host-mcp-dispatch, host-ws, host-core and host-service.
- `cargo test --lib` for the same eight crates: all green but one test in host-mcp (425 passed, 1 failed).
  The size test in `crates/goat2-host-mcp/src/mcp/describe/tests.rs` (line 317) finds `appearance.theme_set` at 7633 bytes, over its 7500. This change does not touch
  that schema, which last changed in #7270 and #7281.
- With each of these fixes switched off its new test fails: the token address, the busy store, the repeated store tries, the key spellings. The test of
  the 512 byte limit failed before its fix with a sign-in error of 5596 bytes.
- `check:ratchets`, `check:parity`, `check:regex-linear`, `check-layers.py --manifests` and `check-discipline.ts`: green. host-core/src 10 lines added, 10
  removed. `scripts/ratchets.json` and `Cargo.lock` unchanged.

NOT RUN: `cargo test --workspace` and the integration tests of these crates.
NOT RUN: the failing size test on goat2 without this change.
NOT RUN: file locks and the `[::1]` listener on macOS and Windows.
NOT RUN: a sign-in with a real MCP server, and the packaged app.
NOT RUN: vitest, because no TypeScript file changed.

## Open Gaps

- The sign-in generation is kept in memory. A sign-out in one process does not stop a code exchange that another process has already started.
- A queued message is checked when it is accepted. If the person widens the recipient before it runs, it runs with the wider scope.
- Tasks without a bound thread that a limited bot created before this change keep running without limits.
- `tools/list` still shows tools that the scope refuses.
- A sign-in for a server with its own `Authorization` header is refused with the general text for a malformed request. A code of its own is a change of the
  wire contract and of three clients.
- Connections through GOAT that a bot with read-only access had to a direct server end with this change. The log names the server and the reason, the
  settings page does not.
- A renewed token that cannot be stored after six tries (a disk that stays full) is lost, and the next refresh asks for a sign-in.
- A sign-in writes the record before the sealed bundle. When only the bundle fails, the tokens are revoked and the record stays until the next use.
- A wait for the store lock blocks its thread, for 5 seconds at most.
- Error texts of the peer proxy (`peer_mcp_proxy.rs`) are not limited in size.
