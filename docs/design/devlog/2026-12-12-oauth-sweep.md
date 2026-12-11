# OAuth flow stability and security sweep

## Goal
Every sign-in path in GOAT 2 (account sign-in, provider sign-in, GitHub App and MCP OAuth, deep links and
the web/mobile callbacks) survives cancellation, races, transient network failures and sign-out without
leaving a stuck UI, a resurrected session or a silent failure. Each concrete bug ships as a small PR with a
test that failed before the fix.

## Baseline & Audit Evidence
Baseline `d00f54238d` (goat2, 2026-12-12); branches rebased on `ed7ad3b5ac`.
Inferred from reading code (three read-only audits plus the account handlers), each confirmed by a red test:

1. MCP OAuth: `crates/goat2-host-mcp/src/oauth/flow.rs` `complete_login` took the pending login, exchanged
   the code, then took the per-server lock to save. A sign-out during the exchange, or a newer sign-in that
   finished first, was overwritten (P1).
2. MCP OAuth: `expiring` used a fixed 60 s margin, so tokens living 60 s or less were always "expiring":
   without a refresh token the first gateway call marked the server as needing sign-in; with one, every waiter
   refreshed again (P2).
3. Account: `crates/goat2-host-ws/src/account_oauth_handoff.rs` paste-code handoff omitted `hasHostPhones`
   on `account.login.complete`, unlike the loopback callback and login/complete (P3, defense in depth).
4. Cursor sign-in: `crates/goat2-engine-cursor/src/auth.rs` cancel, replacement and sign-out wait for the flow
   task's stop acknowledgment while holding the flow table; a CLI exiting at that moment left the task waiting
   for the table, so both hung until the host's 30 s bound (P1).
5. Web: `apps/web/src/settings/GithubAppSignInCard.tsx` stopped polling a pending device sign-in after one
   failed status read (P2).
6. Web: `apps/web/src/settings/mcp/mcpOAuthClient.ts` stopped polling a pending MCP sign-in after one failed
   status read (P2).

Checked and already correct (audits): MCP callback state is single use with PKCE and issuer checks; refresh
and sign-out share a per-server lock; mobile callback checks scheme, host, path and state; hosted sign-in
scrubs the authorization fragment; desktop deep links accept only same-origin or validated thread links;
stored Cursor credentials reject expiry at or before now.

## Decisions
- One PR per area so each can land alone (coordinator merges on green CI).
- Each MCP sign-in takes a per-server epoch when it starts (sign-out bumps it too); its code exchange stores tokens only while that epoch is current, so the newest started sign-in or a later sign-out always wins (review round 1 moved the bump from completion to start).
- Superseded MCP code exchanges return `invalid_state` (no contract change) and their tokens are dropped.
- Not changed: the Claude probe reports a cloud API provider as signed in even when the status command says
  `loggedIn: false`; an existing test asserts this on purpose. Left for an owner decision.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_oauth-mcp | OAuth sweep | findings 1, 2 | #5312, landed 2026-12-12 |
| goat2_oauth-ws | OAuth sweep | finding 3 | #5313 |
| goat2_oauth-cursor | OAuth sweep | finding 4 | #5314 |
| goat2_oauth-web | OAuth sweep | findings 5, 6 | #5315, landed 2026-12-12 |
| goat2_oauth-netguard | OAuth sweep | findings 7-9 | #5319 |
| goat2_oauth-mcp-lifecycle | OAuth sweep | findings 10-12 | #5327 |
| goat2_oauth-account-fence | OAuth sweep | findings 13-15 | #5348 |

## Later findings (2026-12-12, coordinator items PR-004, PR-006, PR-008)
Inferred from reading code, each confirmed by a red test:

7. `crates/goat2-host-mcp/src/oauth/net_guard.rs` `check` allowed plain http when the worst resolved class was
   loopback; a name with a public and a loopback answer passed and was pinned to the first answer (P1).
8. `::ffff:0:a.b.c.d` (IPv4-translated) addresses were classified as public whatever their IPv4 end (P2).
9. `crates/goat2-host-mcp/src/oauth/discovery.rs` read root metadata for a path issuer and stopped at the first
   issuer mismatch, so a tenant issuer failed when the origin served another issuer at the root (P2).
10. `crates/goat2-host-mcp/src/oauth/gateway.rs` never checked the server's `enabled` flag (P1).
11. A refused refresh marked needs-sign-in without announcing a change to Settings (P2).
12. A server refusing a freshly refreshed token was never marked as needing sign-in (P2).
13. The phone account router (`crates/goat2-host-ws/src/account_manage_http.rs`) had its own handoff store and
    caches, so a phone sign-out left a desktop-started OAuth sign-in live (P1).
14. `crates/goat2-host-ws/src/account_oauth_handoff.rs` callback asked Pen to finish a sign-in after a sign-out
    during the redemption (P1).
15. The callback skipped the account-deletion check every other sign-in route makes (P2).

## Verification Proofs
- RED before each fix: `cargo test -p goat2-host-mcp --lib oauth::tests` (4 new tests failed: sign-out undone,
  older exchange won (both completion orders), `Refresh` error on a 30 s token, repeated refresh), `cargo test -p goat2-engine-cursor
  --lib auth::tests` (stop timed out), `cargo test -p goat2-host-ws --lib manual_paste_handoff`
  (`hasHostPhones` missing), `vitest run` on both web test files (no further poll after a failure).
  Later: `cargo test -p goat2-host-mcp --lib net_guard` and `discovery` (3 failed), `--lib lifecycle` (3 failed),
  `cargo test -p goat2-host-ws --lib fence` (5 failed).
- GREEN after: `cargo test -p goat2-host-mcp -p goat2-engine-cursor -p goat2-host-ws` (251, 43, 340 passed);
  `cargo clippy ... --all-targets -- -D warnings` clean; `cargo fmt`; `pnpm --filter ./apps/web typecheck`;
  `pnpm check:ratchets`; `pnpm check:i18n` (9 languages, 0 missing); `python3 scripts/check-layers.py
  --manifests`; `node scripts/check-discipline.ts` 0 findings per branch. Later branches: host-mcp 249 and 250,
  host-ws 350 passed; clippy with `--no-deps` because `goat2-host-kit` fails a lint on `goat2` at `907259c81e`.
- Cursor fake-child test: 50/50 runs with `RUST_TEST_THREADS=4` and a busy loop on every core (Linux lane machine).
- Reviews: Codex gpt-6.1-terra (high), at most 2 rounds per PR; all approved except #5348 (see Open Gaps).
- NOT RUN: Light/Dark screenshots (no visual change: only polling timing in two Settings components).

## Open Gaps
- P1, #5348 residual: a Pen login completion request processed after the 15 s client timeout, and after a
  sign-out, can still start a login flight (same window exists for the app's own login/complete poll). Next step:
  a sign-out generation enforced by Pen on `account.login.complete` (Pen protocol change).
- P2: revoke and delete an MCP server's OAuth record when the server is removed or its URL changes. A diff-based
  settings watcher was tried and dropped in review (it misses coalesced changes and races new sign-ins). Records are
  stored under a hash of the server name and sealed with it as associated data, so a state-based reconcile needs a
  record index or a server identity in the config. Next step: add an index of record names to server names.
- P2 (review note on #5319): issuer comparison ignores a trailing slash; RFC 8414 asks for exact equality.
- Owner decision: the Claude probe reports a cloud API provider as signed in even when the status says
  `loggedIn: false` (an existing test asserts it).
- PR-012 (chat bridge configure, link codes and socket idle) is in progress in a separate worktree.
