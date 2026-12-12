# P15-5: remote-host MCP OAuth, one loopback listener per relayed sign-in

## Goal
A sign-in for an HTTP MCP server configured on another machine (the owner) runs in the browser of
the machine the person uses (the home host). Its answer must come back to this machine on a
loopback port that exists for that sign-in alone, be handed to the owner once over the
authenticated Pen 2 peer channel, and let the owner exchange the code and keep the tokens. No
state, code or token may reach a log, the chat or the home host's disk. Local MCP sign-ins (this
host's own servers) keep working unchanged.

## Baseline & Audit Evidence
Baseline `origin/goat2` `41e5670357` (2026-12-12). The Part 15 PRD was not available to this lane,
so the scope follows the lane brief.

Observed by reading code at baseline:
- The relay of #5417 (`crates/goat2-host-ws/src/mcp_oauth_relay.rs` at `41e5670357`) already sends
  status, login and revoke to the owner's `/peer/mcp/oauth/*` routes (`ManageSettings`) and keeps
  the PKCE verifier and tokens on the owner. A relayed login named the home host's own long-lived
  port as its redirect (`mcp_oauth_http.rs` `redirect_uri`), and `RelayedSignIns` (a
  `HashMap<state, machine>`, 64 entries, the soonest-expiring one silently evicted, lookup by hash)
  decided which machine the home host's `/api/mcp/oauth/callback` forwarded an answer to.
- The owner's broker reuses its dynamic client registration only while the redirect URI is
  unchanged (`crates/goat2-host-mcp/src/oauth/flow.rs`, `begin_login`), and it drops an older
  pending sign-in of the same server when a newer one starts.
- The callback page (`callback_page`) already renders fixed words only, escapes names, sends
  `default-src 'none'` with the one style allowed by hash, `no-referrer` and `DENY`.
- The Electron app opens authorization URLs through `openExternalUrlSafe`
  (`apps/desktop/src/shell/openExternal.ts`), which logs only the URL's origin on failure; its test
  already covers a `state=` canary. The Desktop has no Pen 2 channel of its own: the UI talks only to
  its home host.

## Decisions
- Plan (P), class C4 (OAuth callback, public error code, listener lifecycle). Scope: the home host's
  relayed path only. Acceptance: loopback-only per-sign-in listener; 8 per owner machine and 32 in
  all, refused with a structured error before the owner is called; constant-time single-use state;
  a 30 s bound on the browser tab's wait for the owner; teardown on answer, expiry, replacement,
  sign-out, repeated refusals and router drop with no surviving socket or timer; no secret in logs;
  strict CSP and escaping; Settings explains the new refusal in nine languages.
- A-check (quick, against the plan, run mid-Build after the owner's PABCD directive): the listener
  lives in the home host (`crates/goat2-host-ws/src/mcp_oauth_loopback.rs`), not in the Electron
  main process. The home host is the Desktop's own local host and already owns the Pen 2 channel,
  the relay and the callback page; a listener in Electron would have to forward the code to the home
  host over one more hop and duplicate the page and its nine languages. The independent C-Gate
  reviews below check the design as well as the code.
- "Owner" in the caps means the machine that owns the servers (the term of #5417). The caps count
  reserved listeners too (while the owner call is in flight). A newer sign-in of the same server
  replaces its listener instead of taking a slot, as the owner replaces its pending sign-in.
- "30 s browser tab hold" is read as the bound on how long the callback request waits for the
  owner's code exchange (`CALLBACK_HOLD`); the listener's own lifetime is the sign-in's expiry,
  at most 10 minutes (the owner's `LOGIN_TTL_MS`; was up to 30 minutes in `RelayedSignIns`).
- Only `127.0.0.1` is bound: the owner accepts only `http://127.0.0.1:<port>/api/mcp/oauth/callback`
  as a relayed redirect (`is_loopback_callback_uri`), RFC 8252 section 7.3 names the IP literal, so
  `[::1]` would never be asked for.
- The listener serves one fixed route with a small HTTP/1.1 reader (64 KiB, 10 s head, one request
  per connection, `connection: close`, at most 8 connections) instead of `axum::serve`: an aborted
  `axum::serve` leaves its spawned connection tasks (and keep-alive sockets) running, while here
  every connection is a task of the listener's `JoinSet` and dies with it. `peer_http_proxy.rs`
  is the same kind of bounded hand-written HTTP/1.1 in this crate.
- A relayed sign-in first tries a port derived from (machine, server) in 49152-65535 and falls back
  to a system-picked port. A newer sign-in of the same server closes the waiting one and waits
  until its socket is gone before binding, so a retry keeps the port. Without it every relayed sign-in would register a new OAuth client at the
  provider (the redirect changes every time); the old relay kept one by reusing the home host's fixed
  port. Knowing the port gives nothing without the 256-bit state.
- New public code `McpOAuthErrorCode::TooManySignIns` (HTTP 429). Older web clients map an unknown
  code to their generic failure; owners never send it. A failed bind answers 503
  `callback_unavailable` (the ad-hoc shape of the other `remote_*` relay errors).
- The home host's `/api/mcp/oauth/callback` now finishes only this host's own sign-ins.
- Known limit: a static client id used for another machine's server must allow any loopback port
  (RFC 8252 section 7.3), as the port is no longer the home host's.

Review round 1 (C-Gate on `c70b0c916b`):
- Codex `xai/grok-4.7` xhigh: APPROVE, no findings.
- Codex `anthropic/claude-opus-5-5` xhigh: APPROVE, no P0/P1, five fix-forward findings, all taken:
  - P2 (retry rebinding): a newer sign-in of the same server aborted the old listener and bound
    the preferred port in the same call, while tokio drops an aborted task's socket later on another
    worker (the reviewer's probe: 8 of 200 rebinds on a multi-thread runtime), and an unarmed
    reservation kept its socket in the older handler until its owner call returned. The socket of
    a reservation now waits in the registry slot (closed with the slot), and `reserve` / `cancel`
    await the replaced listener's task before binding or returning.
  - P3 (stray requests): every refusal counted toward closing the listener after 16, so anything
    that can reach the port could cancel a waiting sign-in. Refusals no longer end a sign-in (GOAT 1
    `CodexChatGptAuth.ts` at `916b5ccc1b2` does the same); a failed accept backs off 50 ms instead of
    counting. When 8 connections are open, the oldest one without a whole request head is closed to
    let a new one in, so stalled connections cannot keep the browser out.
  - P3 (no deadline once answered): a hard deadline (TTL + head + hold + write time) holds in every
    state, and a panicked answering connection closes the listener.
  - P3 (8 KiB head): browsers send every cookie of 127.0.0.1 to every port; the head limit is
    64 KiB (16 MiB worst case over 8 connections x 32 listeners).
  - P3 (shutdown path): the registry lives in the host's router state, and an in-process shutdown
    that leaves UI keep-alive connections open keeps it until they close (a process exit closes
    everything). The test is renamed to what it proves (dropping the registry) and the module docs
    say so; the hard deadline bounds any listener that outlives a shutdown.

Review round 2 (C-Gate on `e163930148`, both reviewers continued from round 1):
- Codex `xai/grok-4.7` xhigh: APPROVE, no findings.
- Codex `anthropic/claude-opus-5-5` xhigh: APPROVE; all five round-1 findings closed; two P3, both taken:
  - A sign-in request dropped while `reserve` waited for the listener it replaces left its placeholder
    slot counting against the caps. The reservation now exists from the moment its slot does, so its
    drop frees the slot on every way out (RED first: `a_sign_in_dropped_while_replacing_leaves_no_slot`
    failed with `left: 1, right: 0` on `e163930148`).
  - `a_retried_sign_in_gets_the_same_port_back` now keeps every unarmed reservation alive until the
    next retry replaces it, so both replacement kinds are port-checked.
- Left as they are (reviewer agreed): two sign-ins of the same server started within the old
  listener's cancel window can cost one extra client registration (the web store runs one sign-in
  at a time); a newer sign-in closes the older one before its owner accepts it; a continuous local
  connection flood can evict the browser's connection before its head is read (the state is not
  taken, so reloading the callback tab still finishes the sign-in).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/p15-5-mcp-oauth-loopback-relay` | P15-5 lane | goat2-contracts, goat2-host-ws, web MCP OAuth row | base `41e5670357`; RED `00ed5cbc44`; tip in the PR (2026-12-12) |

## Verification Proofs
Observed on macOS, base `41e5670357`:
- RED before the fix (`00ed5cbc44`): `cargo test -p goat2-host-ws --lib mcp_oauth_relay` failed
  `a_remote_machines_server_signs_in_through_its_own_loopback_listener` (the owner was handed
  `http://127.0.0.1:4123/api/mcp/oauth/callback`) and `relayed_sign_ins_are_capped_per_machine_and_in_total`
  (left 200, right 429). `mcpOAuthClient.test.ts` failed (`network` instead of `too_many_sign_ins`).
  The first `McpOAuthRow.test.tsx` failed on gt-i18n setup, not on its assertion; the corrected
  test, run against the base `McpOAuthRow.tsx` swapped in for one run, failed with
  `Received: "Sign-in failed. Try again."`.
- GREEN: `cargo test -p goat2-host-ws --lib mcp_oauth` 20 passed, 5 consecutive runs (round 1 head).
- Fix round 2: 25 passed, 5 consecutive runs. Fix round 1: 24 passed. Each new test was checked against a mutation of the fixed code (one temporary
  edit at a time, restored after): the 8 KiB head limit fails `a_large_cookie_header_still_reaches_the_owner`,
  never evicting fails `stalled_connections_make_room_for_the_browser`, closing on a refusal fails
  `stray_requests_never_end_a_waiting_sign_in`, and dropping the panic teardown makes
  `a_failed_answer_closes_its_listener` hang until killed (exit 124). The retry race of the P2 is
  timing dependent; `a_retried_sign_in_gets_the_same_port_back` runs 40 replacements on a 4-worker
  runtime and asserts the same port each time.

