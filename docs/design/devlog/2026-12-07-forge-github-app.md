# Forge L2: GitHub App device sign-in with refresh

Lane L2 (owner 2026-12-07: all large forge items in parallel; bar T3 Code / Orca level or better). Branch
`goat2_forge_github_app_signin`, base origin/goat2 `ddb7dce3885`. Design: docs/design/forge-github-app.md.
Port source: T3 Code @ `1516df5c74d` packages/source-control-github/src/server/GitHubAppSignIn.ts (MIT;
rows in docs/PROVENANCE.md).

## Decisions

- Precedence agreed with lane F (thread thr_ef89c9f9d6e444efb43452edd3e62230): the App user token is a stored
  forge credential for https://<host> (lane F's lookup step 1, so it outranks gh / GH_TOKEN as GOAT 1's Settings
  token did). L2 does not edit resolve_credential_source_typed. Entry point for lane F:
  `GithubAppCredentials::source_for_host(host) -> Option<Arc<dyn CredentialSource>>` (refresh on read), reached
  through `ForgeHost::github_app()`.
- Plan review r1 (terra xhigh): FAIL with three P1s, all folded into the plan before code:
  conditional sign-out on a stale refresh (`disconnect_if_generation`), generation-fenced device-flow commit plus
  sign-out under the flow lock, and a background refresher so the plain stored source stays fresh without
  waiting for lane F's wiring. P2s also taken: grant/interval/expiry bounds, exact verification origin,
  server-side phone/peer refusal with tests, rollback threat stated.
- Storage: the refresh token is sealed with AES-256-GCM (ring) under a key in `<data dir>/secrets` (separate
  folder from `<data dir>/forge-credentials`), AAD = record id + generation. The access token stays plain in
  the record like every stored credential (8 h lifetime). No OS keychain in the host today.
- Configuration: `<data dir>/github-app.json` or build-time `GOAT2_GITHUB_APP_CLIENT_ID`; nothing hard-coded.
  Without either, the Settings card shows "not set up" with the reason and no button.
- Sign-out is local: GitHub cannot revoke an App user token without the client secret; the card links to
  https://<host>/settings/apps/authorizations (as T3).

## Code review r2 (terra xhigh)

FAIL with two P1s (device-code request race; plain stored source not fail-closed for App records) and three
P2s; all fixed with tests, see docs/design/forge-github-app.md "Review round 2". Max two rounds: no third round.

## Verification (this VM, Linux)

- `cargo test -p goat2-host-forge`: 322 passed (20 new in forge::github_app, loopback fake GitHub).
- `cargo test -p goat2-host --test forge_wiring`: 65 passed (2 new: sign-in over the WebSocket serves a PR read
  with the App token, sign-out removes it, not-configured answers the reason).
- `cargo test -p goat2-contracts` after `GOAT2_CONTRACTS_BLESS=1` regeneration: all passed.
- `cargo test -p goat2-host-ports`: passed. `cargo test -p goat2-host-ws phone`: the new local-only test
  passed; `phone_frame_policy_enforces_required_scopes_for_narrowed_pairings` failed on base (its
  pull_request_check_log frame lacked checkUrl since #4188); fixed in this branch.
- Web: GithubAppSignInCard unit tests 4 passed; MachinesSettingsPage / SettingsScope.pages / SettingsUnifiedIA /
  i18n catalogs 42 passed; browser screenshots 6 passed (light/dark: pending, signed in, not configured);
  `apps/web` typecheck passed; `pnpm check:ratchets` passed.
- NOT RUN: live github.com device flow (needs a registered GOAT GitHub App client ID; never in tests),
  macOS / Windows host runs, full `pnpm -r typecheck` across every package, full CI.

## Not done / follow-ups

- Lane F wires `source_for_host` into the lookup order (optional now; the background refresher already keeps
  the stored token fresh) and T3's refused-token invalidate.
- App installation coverage per repository (T3 GitHubAppAccess.ts).
- What did not improve: refresh-token protection is only as strong as the user's file permissions on both
  folders; an OS keychain would be the next step.
