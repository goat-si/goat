# MCP session recovery, argument preflight, OAuth request headers and schema quarantine

## Goal

An external MCP server that forgets its session, or lists one broken tool, no longer costs the person a turn. A call the
server is certain to refuse never leaves. OAuth requests behind a proxy carry the headers the proxy needs, and nobody
else gets them.

## Baseline & Audit Evidence

Baseline `a36883c2ef` (2026-12-28). Observed by reading the code and by tests that failed on it:

- `crates/goat2-host-mcp/src/oauth/gateway.rs` and `crates/goat2-acp-mcp-bridge/src/lib.rs` handed a 404 for a named
  session to the engine as an error. No side opened a new session.
- Both reported a tool call that left and got no answer like a server that could not be reached.
- `crates/goat2-acp-mcp-bridge/src/lazy_stdio.rs` started a server for calls with missing arguments.
- One tool whose `required` names an undefined argument went on to the engine with the others.
- `oauth/flow.rs` and `oauth/refresh.rs` ended the sign-in on `invalid_client`, and the next sign-in reused the client id
  the server had forgotten.
- `oauth/net_guard.rs` took `https://host:/` and host names outside ASCII after the URL parser had repaired them.
- A discovery could take 20 s per document plus the name lookup.

## Decisions

- The gateway keeps the engine's session id and puts the server's current one in its place, because engines do not take a
  new id from an answer that is no `initialize`.
- Only requests are sent again. Notifications and answers belong to the old session. A new session with another protocol
  version than the engine holds is not used.
- After 3 failed recoveries in a row a server is left alone for 60 s, across all threads.
- The stdio bridge does not check arguments for GOAT's own endpoint: that endpoint checks them, and it accepts spellings
  its schema does not list (goat_call takes {name, arguments} and {tool, input} beside {path, args}). The gateway checks
  external servers, and so does lazy-stdio. The bridge checks calls to any other address itself. It leaves tools with an
  impossible schema out of a direct list and refuses calls to them. A test keeps every tool of GOAT clear of that rule.
- A request is checked again right before it is sent a second time, after the last name lookup: the bot's policy
  version, server, account and tools, the approval rules of the called tools, standing approvals, and transfer consent.
- A call that sends a stored email draft is never sent again. The person approved the content, and the draft can change at
  the server while a new session opens.
- A write without a readable answer (a broken or finished event stream, an empty body, no JSON, another id, a peer's proxied
  call) is answered with unknown_outcome. Unreadable answers to a write were a 502 before. Answers of the same batch that
  arrived are kept, and each request gets exactly one answer. A stream with event ids is left to the engine, which can
  take it up again.
- When the engine ends its session while a new one opens, the gateway and the bridge end the new one too and
  send nothing again.
- Quarantine looks at the top level of an input schema only. A nested mistake stays the server's business.
- Configured headers whose name or value looks like a credential, and values from a password manager, never go along with
  OAuth requests, not even to the server's own origin.
- A forgotten client registration is marked by clearing the record's redirect address, which no sign-in matches. The record
  format in `goat2-host-secrets` is unchanged.
- The health check is a library call and the `mcp-check` command of the bridge binary. `goat2 doctor` does not call it yet.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/mcp-404-recovery-strict-preflight-oauth-headers-and-schema-quarantine` | Stage 2, Wave B3a | `goat2-host-mcp`, `goat2-acp-mcp-bridge` | see the branch |

## Verification Proofs

The commands, counts and the list of tests that failed on the baseline are in the pull request text.

Two independent reviews (the limit) each found three P1 and three P2 problems in the session recovery and the bridge. Each
fix has a test that failed on the reviewed commit. No independent review covers the fixes of the second one.

## Open Gaps

- `goat2 doctor` could run the health check for every configured HTTP server. That needs `goat2-host-cli`.
