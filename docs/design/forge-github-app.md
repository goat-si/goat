# Forge: GitHub App device sign-in with token refresh (lane L2)

Status: plan, 2026-12-07. Base: origin/goat2 ddb7dce3885. Benchmark row: docs/design/forge-benchmark.md
"GitHub App device sign-in + refresh". Port source: T3 Code (github.com/pingdotgg/t3code, MIT) @ 1516df5c74d,
packages/source-control-github/src/server/GitHubAppSignIn.ts:1-468 (session shape :30-36, token grant
schemas :44-63, refresh :182-247, token :249-296, poll :308-376, start :378-443, cancel :455-465).

## Problem

GOAT 2 reads GitHub with a token from its own credential store, the GitHub CLI or GH_TOKEN (#4148). A user
without gh and without a personal token has no way to sign in. T3 Code offers "Sign in with GitHub" through a
GitHub App device flow whose user tokens expire after 8 hours and are refreshed with a refresh token.

## Behavior

Settings › Projects & Git › Source control shows a "GitHub App" card when the host has a GitHub App
configured. The card lists each allowed host (github.com by default) with its state:

- Signed out: a "Sign in" button. Clicking it asks the host to start a device flow; the card shows the user
  code (copy button) and an "Open GitHub" link to the verification page, reusing the device-code box of
  Settings › Account (AccountSignInSheet.tsx). The host polls GitHub; the card polls the host status every
  2 s until the sign-in ends: signed in, expired, denied, cancelled or failed (reason shown).
- Signed in: "Signed in as <login>", token expiry, "Sign out" and a "Review access on GitHub" link
  (https://<host>/settings/apps/authorizations).
- Not configured: the card shows one muted line, "GitHub App sign-in is not set up on this machine" with the
  reason ("no GitHub App client ID is configured"), and no button.
- Remote scope (Settings pointed at another machine): the card says sign-in is available on this machine only,
  like the forge providers card does today.

## Configuration (no secrets in code)

A GitHub App device flow needs only the public client ID (no client secret). Source, first match wins:

1. `<data dir>/github-app.json`: `{"clientId": "Iv23...", "appName": "...", "hosts": ["github.com"],
   "installUrl": "https://github.com/apps/<slug>/installations/new"}` (all but clientId optional;
   deny_unknown_fields; read when the forge host opens and again on each status/start so an edit needs no
   restart).
2. Build-time `option_env!("GOAT2_GITHUB_APP_CLIENT_ID")` (with optional `GOAT2_GITHUB_APP_NAME`,
   `GOAT2_GITHUB_APP_INSTALL_URL`), so a release build can ship GOAT's own app. Nothing is hard-coded.

Neither set: the feature is off and every action answers `not_configured` with the reason above.
clientId must match `[A-Za-z0-9._-]{1,64}`.

Host allowlist: `hosts` (default `["github.com"]`), each a bare lowercase host name with an optional port,
validated like cli_credentials.rs. Sign-in to a host outside the list is refused ("<app> only signs in to
github.com"). Endpoints per host: github.com -> web https://github.com, API https://api.github.com;
`<tenant>.ghe.com` -> web https://<tenant>.ghe.com, API https://api.<tenant>.ghe.com; any other host
(GHES) -> web https://H, API https://H/api/v3. Production always uses https; tests inject a loopback base
through a test-only constructor that is not reachable from the config file.

## Storage and the credential order (lane F contract)

Lane F owns the lookup order (host.rs resolve_credential_source_typed): (1) stored credential for
https://<host>, (2) gh / env login, (3) glab (in progress), (4) error. This lane does not edit that order.

- The App user access token is stored as a normal stored credential (CredentialStore record, provider
  "github", origin https://<host>, account = verified login). Step 1 therefore already serves it, and it
  outranks the gh login for that host, as GOAT 1's Settings token did.
- The refresh state lives in the same record, so a refresh is one atomic file write under the store lock
  and advances the record generation (the existing generation fence and cache invalidation fire as for any
  rotation). credentials.rs gets one optional, serde-defaulted field on Record, `app`:
  `{clientId, accessExpiresAt, refreshExpiresAt, refresh: {nonce, ciphertext}}` and three small methods:
  `create_app_session`, `rotate_app_session(id, expected_generation, ...)` (refuses with Changed when the
  generation moved, so a sign-out or newer sign-in during a refresh is never undone; T3 replaceSession
  :154-165), and `app_session(id)` (metadata plus decrypted refresh token, for the refreshing source only).
  disconnect() also clears `app`. find_for_origin/find_any are unchanged.
- Encryption: the refresh token (valid 6 months) is sealed with AES-256-GCM (ring, already a workspace
  dependency) under a 32-byte key kept in the host's main secret store (`<data dir>/secrets`, name
  `forge-app-session-key`, FileSecretStore::get_or_create_random), a different owner-only directory from
  the ciphertext in `<data dir>/forge-credentials`. Nonce random per write; the record id and generation
  are the AAD, so a ciphertext cannot be moved to another record or replayed into an older generation. A copy
  of the forge-credentials folder alone (backup, support bundle, an agent reading a file) reveals no refresh
  token. The access token (8 h) stays in the record like every stored credential so the existing
  ConfiguredCredentialSource and helper dispatch keep working unchanged. Limitation stated plainly: anyone who
  can read both folders as the user can decrypt; there is no OS keychain in the host today.

## Refreshing source (entry point for lane F)

`forge::github_app::GithubAppCredentials::source_for_host(&self, host) -> Option<Arc<dyn CredentialSource>>`:
Some when the stored record for https://<host> carries an app session and the host is allowed; lane F puts
it in front of the plain configured source in step 1.

`snapshot()` (T3 token :249-296):
1. Read the record. No app session -> the plain configured snapshot (nothing to refresh).
2. Access token fresh (now < accessExpiresAt - 5 min, or no expiry) -> configured snapshot (fence + account).
3. Otherwise take the per-credential async lock, re-read (another caller may have refreshed), and refresh:
   POST https://<web>/login/oauth/access_token grant_type=refresh_token (client_id, refresh_token).
   - Success: verify the new token's account with GET <api>/user; it must equal the stored account, or the
     refresh is discarded and the source fails closed (Unavailable, "signed in as a different account; sign
     in again"). Then rotate_app_session with the generation read in step 3; Changed (sign-out/sign-in
     meanwhile) -> serve whatever is stored now.
   - `bad_refresh_token` / `incorrect_client_credentials` / refresh token expired -> disconnect the record
     (tombstone) and fail Unavailable with "GitHub ended the sign-in; sign in again in Settings".
   - Network error or other refusal -> if the current access token has not yet expired, serve it (T3
     :285-291); else fail Unavailable. Failures are never cached.
4. Every snapshot carries the verified account and the store fence; a refresh failure never yields a token
   without an account.

T3's `invalidate` (refused-token set, :298-306) is not ported in this slice: a 401 on a fresh token is
reported like any rejected stored credential; lane F's retry path can call a later `invalidate`.

## Device flow (host-bound)

Host state: one pending sign-in per host (T3 start :378-443): start replaces an older pending one (the old
one ends "replaced by a newer sign-in"). Flow: POST <web>/login/device/code (client_id) -> device_code,
user_code, verification_uri, expires_in, interval. verification_uri must be https on the web host of the
sign-in (else failed). A tokio task polls POST <web>/login/oauth/access_token
(grant_type urn:ietf:params:oauth:grant-type:device_code) every `interval` s: authorization_pending ->
continue; slow_down -> interval = response.interval or +5; expired_token / deadline -> expired;
access_denied -> denied; other -> failed with GitHub's error code only (error_description is not shown
verbatim; it can echo request input). A dropped poll retries on the next tick. On a token: GET <api>/user
(identity check, fail closed: no login -> failed, nothing stored), then create or rotate the host's app record
(an existing app record for the origin is rotated; a non-app stored credential for the origin makes start
refuse: "a token saved for <host> already takes precedence"). The device_code never leaves the host.
Requests: 15 s timeout, Accept: application/json, User-Agent GOAT2, bodies capped at 64 KiB, no redirects.

Sign-out: cancel any pending flow, disconnect the record (tombstone, app field cleared). GitHub cannot revoke an
App user token without the client secret, which a public device client does not have (T3 does the same);
the card links to the authorizations page to revoke there.

## Host API

One client frame, `forge_github_app` {reqId, clientRequestId, action: status|start|cancel|signOut, host?}
answered by `command_result` with `forgeGithubApp`:
`{configured, unavailableReason?, appName?, installUrl?, hosts: [{host, state: signedOut|pending|signedIn,
account?, accessExpiresAt?, prompt?: {userCode, verificationUri, expiresAt}, lastResult?:
{outcome: signedIn|expired|denied|cancelled|failed|replaced, message}}]}`.
Local machine only (not forwarded to peers or remote panels, not on the phone router); start/cancel/signOut
take the normal command dedupe by clientRequestId. No token, device_code or refresh token appears in any frame,
log, error or Debug.

## Tests

- Rust (crates/goat2-host-forge, github_app_tests.rs, loopback fake GitHub; never a real forge): config
  parsing and allowlist; device flow happy path stores a record with the verified account and an encrypted
  refresh token (file bytes contain neither token); pending/slow_down/expired/denied; identity failure stores
  nothing; refresh before expiry rotates the record and advances the generation; bad_refresh_token tombstones;
  network failure with a still-valid token serves it, with an expired one fails; account mismatch fails closed;
  sign-out during a refresh is not undone; AAD binding (ciphertext moved to another record fails); Debug and
  errors contain no token.
- Host frame: a host-handler test for each action (not configured, start, status, sign out).
- Web: SourceControl GitHub App card tests (not configured, signed out, pending code, signed in, remote scope)
  plus screenshots in the PR.

## Not in this slice

App installation coverage per repository (T3 GitHubAppAccess.ts) and the refused-token invalidate path;
several accounts per host (lane F).

