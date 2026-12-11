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
| goat2_oauth-mcp | OAuth sweep | findings 1, 2 | see PR |
| goat2_oauth-ws | OAuth sweep | finding 3 | see PR |
| goat2_oauth-cursor | OAuth sweep | finding 4 | see PR |
| goat2_oauth-web | OAuth sweep | findings 5, 6 | see PR |

## Verification Proofs
- RED before each fix: `cargo test -p goat2-host-mcp --lib oauth::tests` (4 new tests failed: sign-out undone,
  older exchange won (both completion orders), `Refresh` error on a 30 s token, repeated refresh), `cargo test -p goat2-engine-cursor
  --lib auth::tests` (stop timed out), `cargo test -p goat2-host-ws --lib manual_paste_handoff`
  (`hasHostPhones` missing), `vitest run` on both web test files (no further poll after a failure).
- GREEN after: `cargo test -p goat2-host-mcp -p goat2-engine-cursor -p goat2-host-ws` (251, 43, 340 passed);
  `cargo clippy ... --all-targets -- -D warnings` clean; `cargo fmt`; `pnpm --filter ./apps/web typecheck`;
  `pnpm check:ratchets`; `pnpm check:i18n` (9 languages, 0 missing); `python3 scripts/check-layers.py
  --manifests`; `node scripts/check-discipline.ts` 0 findings per branch.
- Cursor fake-child test: 50/50 runs with `RUST_TEST_THREADS=4` and a busy loop on every core (Linux lane machine).
- NOT RUN: Light/Dark screenshots (no visual change: only polling timing in two Settings components).

## Open Gaps
- Coordinator-assigned follow-ups in this sweep: account handoff fencing and caches (PR-004), MCP net guard and
  discovery (PR-006), MCP enabled flag, revoke on removal or URL edit and 401 UI sync (PR-008), chat bridge
  configure and socket recovery (PR-012).
