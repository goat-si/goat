# Auth, MCP OAuth and account lifecycle: E2E bug bundle (#5558, #5560, #5561, #5572, #5578)

## Goal
Fix five issues Devin's cross-platform E2E filed against `goat2`, each with a regression test that fails on the
base and passes with the fix, in one PR. Class **C4** (authentication, OAuth tokens, account room key freshness,
secret store): full plan, A-Gate before the build, dual C-Gate before the PR, every relevant gate.

Base: `origin/goat2` `a99696f0cce6` (includes #5582 sharded opt-in CI). Branch: GOAT-managed worktree branch.

## Verified on the base (path:line at `a99696f0cce6`)

| Issue | Confirmed defect |
|---|---|
| #5558 (P1) | `pen/internal/daemon/login_flight.go:132` `forget()` marks only flights already in the map. `account.login.complete` (`control.go:523`) has no fence, so a request Pen reads after `account.logout` (`account.go:1840`) creates a new flight and polls `/v1/device/token`. The host's own fence (`account_oauth_handoff.rs:384-387`) says Pen must enforce it. |
| #5560 (P2) | `crates/goat2-host-mcp/src/oauth/flow.rs:564` `revoke` is the only path that deletes a record and calls RFC 7009. Removing a server or changing its URL only makes the record unusable (`oauth/mod.rs:186-193` exact URL match); the sealed record stays and the tokens are never revoked. Records are named and sealed by server name (`goat2-host-secrets/src/mcp_oauth_store.rs:150-160`, AAD), so a removed server's record cannot be found or opened without its name. |
| #5561 (P3) | `crates/goat2-host-mcp/src/oauth/discovery.rs:52` `same_ignoring_trailing_slash` is used for the metadata issuer (`:134`); `flow.rs:349` strips trailing slashes from the RFC 9207 `iss` callback parameter. RFC 8414 section 3.3 and RFC 9207 section 2.4 require exact string equality. |
| #5572 (P2) | `apps/web/src/settings/mcp/mcpOAuthClient.ts:43` types `openUrl` as `(url) => void`; `:213` calls it fire-and-forget and returns `true`. `apps/web/src/McpOAuthRow.tsx:44-47` discards the open result and the `window.open` fallback. The row never keeps the authorization URL. Also: `window.open(url, "_blank", "noopener,…")` returns `null` even when it opens, so its result cannot tell a blocked tab from an opened one. |
| #5578 (P2) | `pen/internal/daemon/account_room_key.go:846` takes `since := d.now()`, `:649` stamps `peerSyncAt[node] = d.now()`, `:324` accepts `!at.Before(since)`. A sync stamped on the same clock tick as the request start counts as fresh (Windows clock: 20 µs ticks, identical samples observed). `account_room_key_test.go:146-149` asserts that equality passes. |

No part of these is fixed on the base. #5559 (open PR, MCP OAuth loopback relay) edits `McpOAuthRow.tsx`,
`mcpOAuthClient.ts` and the nine `settings.skillsMcp.json` files; this bundle keeps out of its hunks and names its
row test `McpOAuthRow.browserOpen.test.tsx` (#5559 adds `McpOAuthRow.test.tsx`). GOAT 1 (`916b5ccc1b2`
`apps/server/src/auth/McpOAuth.ts`) is GOAT as an MCP authorization server, not an MCP OAuth client: nothing to lift.

## Plan

### #5558 Pen fences stale `account.login.complete` (Pen only, no wire change)
- `deviceLoginFlights` gains a fence epoch, bumped by `forget()` (sign-out, account deletion, unbind: every
  caller at `account.go:1840,2060,2267`), and a bounded registry of device codes this daemon started, keyed by
  `sha256(deviceCode)` (no normalization drift between start and completion) and tagged with the epoch read
  **before** `StartWithProvider` (`account.go:1739`), for both `account.login` and `account.login wait`.
- The fence is checked inside `acquire` under `fs.mu`, the lock `forget()` takes, so no completion can pass the
  check and then create its flight after a sign-out. A code started in an older epoch is refused with
  `errLoginFlightForgotten` and never polls. A code this process did not start is refused once any fence ran in
  this process (it cannot be dated); before the first fence it is let through (Pen restarted mid sign-in).
- Registry: entries expire with the code (`expiresIn`, default 600 s), capped at 64, oldest-expiring evicted.
- The host already maps this refusal (`errLoginFlightForgotten` text) on every path, so no host change.

### #5578 Room-key freshness by a sync sequence, not the wall clock
- `roomKeyBook` replaces `peerSyncAt map[string]time.Time` with a monotonic `syncSeq` and
  `peerSyncSeq map[string]uint64`; `markRoomKeyPeerSynced` stores `++syncSeq`. A request snapshots `syncSeq` at its
  start (and again after minting) and needs every other non-revoked member at a strictly greater sequence.
  `clear()` drops the per-peer map and keeps `syncSeq` (never reused).
- Integration test: after `b.d.Stop()` it waits for B's `Run` to return (removes the "B may still answer" caveat).

### #5561 Exact issuer comparison
- `discovery.rs`: `advertised == issuer` (the identifier from `authorization_servers`, or the origin for a
  pre-RFC 9728 server). `flow.rs`: `iss == p.discovered.issuer`. Delete `same_ignoring_trailing_slash`.

### #5560 Revoke and delete records of removed or retargeted servers
- Store: a sealed index of server names with a record (`mcp-oauth-index`, own AAD domain), maintained by `save`
  (index first) and `remove` (record first) under one store mutex; `servers()` reads it; an unreadable index reads
  as empty. Plus `remove_unindexed_records(known)` for records saved before the index existed.
- Broker: `reconcile_records()`: for every indexed or configured server with a record whose server is gone, is not
  HTTP, or has another URL, take that server's refresh lock, re-read settings and record, and if still stale
  delete the record, drop its pending logins for another URL and its gateway grants, then revoke upstream (same
  best-effort RFC 7009 code as sign-out, factored into one helper) and announce the change. No sign-in epoch bump,
  so a sign-in already started at the new URL survives. Then remove records of no known server (legacy, cannot be
  unsealed without the name: deleted locally, not revocable).
- `complete_login`: before saving under the refresh lock, also require the configured URL to still be
  `p.server_url`; otherwise revoke the fresh tokens upstream (best effort) and return `invalid_state`.
- Host: `McpOAuthBroker::spawn_record_reconcile` subscribes to `SettingsStore::watch` and reconciles at start and
  after every settings change (state based, so coalesced changes are fine); `Host::start` spawns and tracks it.

### #5572 Browser-open failure keeps a reopen link and copy fallback
- `McpOAuthStoreDeps.openUrl` returns `boolean | Promise<boolean>` (opened or not). The store keeps
  `authorization: { server, url, opened }` in the snapshot for the sign-in it started, cleared on a new sign-in,
  a sign-out, or a status read that started after the login and shows the server no longer pending.
- Default opener: desktop app uses the preload bridge (`openInDesktopBrowser`, true only when the OS took it,
  never retried through `window.open`, as `auth/signInTab.ts` does); a plain browser opens a blank tab, clears
  `opener`, then navigates (`null` = blocked).
- Row: while pending and the open failed, an alert says the browser did not open, with a real link to the
  sign-in page and a Copy link button. New keys in `settings.skillsMcp.json` for all nine languages.

## Acceptance criteria and proving commands
1. #5558: `go test ./internal/daemon -run 'TestDeviceLoginFence' -count=1` (in `pen/`): a code started before a
   sign-out, and an unknown code after one, are refused with zero `/v1/device/token` polls; a code started after
   the sign-out signs in. Fails on the base.
2. #5578: `go test ./internal/daemon -run 'TestAccountRoomKey' -count=1`: with A's clock frozen, a pre-request
   exchange with a stopped B is not fresh (`ErrRevocationSyncRequired`). Fails on the base.
3. #5561: `cargo test -p goat2-host-mcp --lib oauth`: trailing-slash issuer variants (metadata and `iss`) refused.
4. #5560: `cargo test -p goat2-host-mcp --lib oauth` and `cargo test -p goat2-host-secrets --lib mcp_oauth`:
   removal and URL change revoke (2 RFC 7009 calls) and delete; a sign-in started at the new URL survives; a code
   exchange finishing after a URL change stores nothing; legacy unindexed records are removed.
   `cargo test -p goat2-host-core --lib mcp_oauth_reconcile`: a started host removes a stored record of a server
   absent from its settings (wiring proof). Fails on the base.
5. #5572: `pnpm --filter ./apps/web exec vitest run src/settings/mcp src/McpOAuthRow.browserOpen.test.tsx`; Light and
   Dark screenshots of the row in the failed-open state.
6. Gates: `cargo fmt --check`, `cargo clippy -p <changed crates> --all-targets -- -D warnings`, `go vet` and
   `go test ./...` in `pen/` for the touched packages, `pnpm -r typecheck`, `pnpm check:ratchets`,
   `pnpm check:frontend --changed origin/goat2`, `pnpm check:i18n`, `node scripts/check-discipline.ts origin/goat2 HEAD`,
   `node scripts/check-surface-parity.ts`.

## Decisions
- Fence in Pen keyed by device code, no protocol field: every caller (host HTTP, OAuth callback, CLI) gets its code
  from this Pen's own `account.login`, so Pen can date each code without a host or client change.
- Freshness by sequence: equality on any clock is no longer a question; a sync counts only if it finished after the
  request began.
- Exact issuer match also for the pre-RFC 9728 origin issuer: RFC 8414 section 3.3 names no exception.
- State-based reconcile with an index (the dropped diff watcher missed coalesced changes and restarts).

## Verification Proofs
(filled in during B and C)

## Open Gaps
(filled in during C)

## A-Gate round 1 (codex gpt-6.1-terra xhigh, CHANGES REQUIRED) and resolutions
All six findings adopted; the plan sections above are superseded where these differ.

1. **P1 #5578, a mark after the request can certify an exchange begun before it.** Resolution: the sequence is
   taken when an outbound exchange *starts* (`beginRoomKeyExchange`, before the dial) and recorded with the scope's
   account generation; a peer counts only with `gen == sc.gen && seq > since`. Inbound `serveAccountRoomKey` no longer
   marks a peer (the peer's frame may have been sent before the request). The post-mint re-sync snapshots again.
   Tests: a paused outbound exchange that started before the request and finishes after it does not count; an inbound
   sync does not count; the frozen-clock pre-request sync does not count.
2. **P1 #5560, a quick sign-in at the new URL overwrites the old record before reconcile.** Resolution: under the
   server's refresh lock, `begin_login` retires (revokes upstream, deletes) a stored record whose URL is not the
   current one before it reads the previous registration, and `complete_login` does the same for any record with
   another URL before it saves; it also refuses (and revokes the fresh tokens) when the configured URL is no longer
   its own. Tests: URL change then immediate sign-in at the new URL with reconcile delayed, refresh racing a URL
   change, A to B to A.
3. **P1 #5560, an unreadable index could delete live records.** Resolution: fail closed. An index read error
   (I/O or unseal) skips the removed-server pass and the orphan sweep; `save`/`remove` leave an unreadable index
   untouched (the sign-in still saves). The orphan sweep runs only with a readable index, under the store's index
   lock, only on names matching `mcp-oauth-record-<64 hex>` exactly, and never on a configured server's name.
   Reconcile does nothing while `settings.json` is unreadable or newer (`SettingsStore` would serve defaults with no
   MCP servers): new read-only `SettingsStore::is_authoritative()`. Known configured records are migrated into the
   index. Tests: corrupt index, unreadable settings, an unrelated secret and a configured server's record survive.
4. **P1 #5558, a Pen restart forgets the fence.** Resolution: the started-code registry (sha256 of each device code
   started in the current fence, with its expiry) is persisted in `login-starts.json` (0600) on each start and
   removed by `forget()`; it is loaded at `New`. A code not in the registry is always refused (every caller gets its
   code from this Pen's `account.login`). A start whose fence changed during `StartWithProvider` is not registered.
   Tests: delayed completion after sign-out, unknown code, restart after sign-out, restart mid sign-in (allowed),
   `wait=true`, all three `forget` callers, sign-in after sign-out.
5. **P2 #5572, opening the tab after an await loses user activation.** Resolution: a two-phase opener prepared
   synchronously at the top of `signIn` (before any await): a plain browser reserves a blank tab in the click, then
   navigates it or closes it; the desktop app uses its bridge at any time. The validated URL is kept on opener
   exceptions and status read failures.
6. **P2 #5561, exact match breaks pre-RFC 9728 servers whose metadata says `https://origin/`.** Resolution: with a
   protected-resource document the issuer must equal the declared identifier exactly. Without one, the derived
   origin's two spellings (`origin`, `origin/`) are both candidates and the metadata's issuer, which must be one of
   them exactly, becomes the bound issuer; the callback `iss` must equal it exactly. Tests for both.
