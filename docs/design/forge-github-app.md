# Forge: GitHub App device sign-in with token refresh (lane L2)

Status: built, 2026-12-07 (plan review r1 FAIL; its three P1s and the P2s are folded in below). Verification, in the retired devlog: `git show 1ad71be510c:docs/design/devlog/2026-12-07-forge-github-app.md`. Base: origin/goat2 ddb7dce3885. Benchmark row: docs/design/forge-benchmark.md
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
- Remote scope (Settings pointed at another machine): that machine runs the sign-in and keeps the token; only the
  states, the user code and the verification URL come back (`ui_remote_settings.source_control/1`). A home host without
  `remoteSourceControl` shows a notice instead.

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
  disconnect() keeps the App marker (client id, host) so the next sign-in reuses the record, and drops the sealed
  refresh token and expiries; the plain rotate() clears `app`; `disconnect_if_generation(id, expected)` is the
  conditional sign-out used by refresh failures and the orphan sweep. find_for_origin/find_any are unchanged.
- Encryption: the refresh token (valid 6 months) is sealed with AES-256-GCM (ring, already a workspace
  dependency) under a 32-byte key kept in the host's main secret store (`<data dir>/secrets`, name
  `forge-app-session-key`, FileSecretStore::get_or_create_random), a different owner-only directory from
  the ciphertext in `<data dir>/forge-credentials`. Nonce random per write; the record id and generation
  are the AAD, so a ciphertext cannot be moved to another record or to another generation of it. Rolling a whole
  record back to an older file needs write access to the user's data dir, which already owns the host; that is
  out of scope (r1 P2). A copy
  of the forge-credentials folder alone (backup, support bundle, an agent reading a file) reveals no refresh
  token. The access token (8 h) stays in the record like every stored credential so the existing
  ConfiguredCredentialSource and helper dispatch keep working unchanged. Limitation stated plainly: anyone who
  can read both folders as the user can decrypt; there is no OS keychain in the host today.

## Keeping the token fresh (works with lane F's order as it is today)

Review r1 P1: host.rs:1043-1053 and :1061-1092 hand out the plain ConfiguredCredentialSource for every stored
record, so a refresh that only happens inside a new source would never run until lane F wires it. Two paths
share one refresh routine:

1. Background refresher (primary, no wiring needed). The forge host starts one task (production: when the host
   opens inside a tokio runtime; test configs opt in). It wakes at min(earliest accessExpiresAt - 5 min,
   5 min from now), never sooner than 30 s, re-reads the store and refreshes each app record that is due.
   Wall-clock expiry is re-checked on every wake, so a laptop that slept past expiry refreshes on the first
   tick after waking. A sign-in or sign-out wakes it at once. The plain stored source then always finds a fresh
   access token, for host-specific and hostless lookups alike.
2. Refresh on read (entry point for lane F). `GithubAppCredentials::source_for_host(host) ->
   Option<Arc<dyn CredentialSource>>` is Some when the stored record for https://<host> carries an app
   session; its snapshot refreshes first when due (same routine, same lock), then returns the configured
   snapshot (fence + verified account). Lane F may put it in front of the plain source to close the window
   between expiry and the next tick; nothing depends on it.

Disallowed or orphaned sessions (r1 P1): on open and on every refresher tick, an app record whose host is not
in the configured allowlist, whose clientId differs from the configured one, or that exists while no app is
configured is disconnected (conditional on the generation read), so the plain source never serves it. Status
reports it as signed out with the reason.

Refresh routine (T3 token :249-296, refresh :182-247), under a per-record async lock:

1. Re-read the record (another path may have refreshed). Not an app record, a tombstone, or fresh
   (now < accessExpiresAt - 5 min) -> nothing to do. A session with a refresh token must have an access
   expiry; a non-expiring token (a grant with neither expires_in nor refresh_token: the app has expiry off) is
   the only session treated as always fresh (r1 P2).
2. POST https://<web>/login/oauth/access_token grant_type=refresh_token (client_id, refresh_token).
3. A well-formed grant (access token; expires_in 60 s..1 year; refresh_token with refresh_token_expires_in;
   anything else is malformed and handled like a network failure): verify the new token's account with
   GET <api>/user. It must equal the stored account, else the result is discarded and the record disconnected
   (conditional) with "signed in as a different account; sign in again". Then
   rotate_app_session(id, expected_generation = the generation read in step 1); Changed -> drop the result
   (a sign-out or newer sign-in won).
4. bad_refresh_token, incorrect_client_credentials, or a refresh token past its expiry ->
   disconnect_if_generation(id, expected_generation) (r1 P1: conditional, under the store lock, so a stale
   refresh never signs out a newer sign-in); status "GitHub ended the sign-in; sign in again".
5. Network error, timeout, 5xx or malformed grant -> keep the record; the current token is served until it
   expires (T3 :285-291) and the refresher retries on the next tick. Failures are never cached for reads.

T3's refused-token invalidate (:298-306) and GOAT 1's host-enabled check with CLI cache invalidation
(packages/v1/source-control-github/src/server/GitHubCredentials.ts:259-281) are not in this slice; they belong
with lane F's retry path and per-host account choice (fix forward).

## Device flow (host-bound)

Host state: at most one pending flow per host, each with a random flow id (T3 start :378-443). start replaces
an older pending flow (it ends "replaced by a newer sign-in"); cancel and sign-out end it.

1. POST <web>/login/device/code (client_id). Accept only: device_code 1..=256 printable ASCII bytes,
   user_code matching [A-Z0-9-]{4,32}, expires_in 1..=1800 s, interval 1..=60 s (default 5).
   verification_uri must be https with exactly the web origin of this host (scheme, host and port equal, no
   userinfo, query or fragment) (r1 P2); otherwise the sign-in fails.
2. A tokio task polls POST <web>/login/oauth/access_token (grant_type
   urn:ietf:params:oauth:grant-type:device_code) every interval: authorization_pending -> continue;
   slow_down -> interval = response.interval clamped to 1..=60, else +5 (max 60); expired_token or the
   deadline -> expired; access_denied -> denied; any other error -> failed with GitHub's error code only
   (error_description can echo request input and is not shown). A dropped poll retries on the next tick until
   the deadline; a flow that is no longer current stops.
3. On a token: validate the grant as in the refresh routine, then GET <api>/user (identity check, fail closed:
   no valid login -> failed, nothing stored).
4. Commit (r1 P1): under the pending-flow lock, check this flow id is still current for the host (not
   cancelled, replaced or signed out) and, while holding it, write the store with a compare on the record state
   seen when the flow started: store_app_session(expected) creates a record when none existed and none exists,
   or rotates the app record whose generation is unchanged. Anything else (a sign-out tombstoned it, a newer
   sign-in rotated it, a non-app credential appeared) stores nothing; outcome "changed; start again".
   Sign-out takes the same lock, ends the pending flow, then disconnects, so a flow can never store after a
   sign-out. An active non-app stored credential for the origin makes start refuse ("a token saved for <host>
   already takes precedence"), since find_for_origin picks one record per origin.

All requests: 15 s timeout, Accept: application/json, User-Agent GOAT2, redirects off (a 3xx is a failure),
response bodies capped at 64 KiB, https only in production. The device_code never leaves the host.

Sign-out: end the pending flow, then disconnect the record (tombstone, app field cleared). GitHub cannot revoke
an App user token without the client secret, which a public device client does not have (T3 does the same);
the card links to https://<host>/settings/apps/authorizations to revoke it there.

## Host API

One client frame, `forge_github_app` {reqId, clientRequestId, action: status|start|cancel|signOut, host?}
answered by `command_result` with `forgeGithubApp`:
`{configured, unavailableReason?, appName?, installUrl?, hosts: [{host, state: signedOut|pending|signedIn,
account?, accessExpiresAt?, prompt?: {userCode, verificationUri, expiresAt}, lastResult?:
{outcome: signedIn|expired|denied|cancelled|failed|replaced, message}}]}`.
The phone router refuses it. With `machine` it runs on that machine under `ManageSettings`, as a remote settings
frame; the remote panel router does not forward it.
It runs outside the command lock like the other forge reads and PR writes, deduped by clientRequestId. No token, device_code or refresh token appears in any frame,
log, error or Debug.

## Tests

- Rust (crates/goat2-host-forge, github_app_tests.rs, loopback fake GitHub; never a real forge): config
  parsing and allowlist; device flow happy path stores a record with the verified account and an encrypted
  refresh token (the record file contains neither the refresh token nor the device code; the access token is
  stored as for every stored credential); malformed grants and out-of-range expiry/interval values; a
  verification_uri on another origin, port or with userinfo is refused; a flow cancelled, replaced or signed out
  before commit stores nothing; a stale bad_refresh_token does not tombstone a newer sign-in; the background
  refresher rotates a due record and the plain configured source then serves the new token; a record for a
  disallowed host or another client id is disconnected; pending/slow_down/expired/denied; identity failure stores
  nothing; refresh before expiry rotates the record and advances the generation; bad_refresh_token tombstones;
  network failure with a still-valid token serves it, with an expired one fails; account mismatch fails closed;
  sign-out during a refresh is not undone; AAD binding (ciphertext moved to another record fails); Debug and
  errors contain no token.
- Host frame: a host-handler test for each action (not configured, start, status, sign out) and the phone and
  peer refusals.
- Web: SourceControl GitHub App card tests (not configured, signed out, pending code, signed in, remote scope)
  plus screenshots in the PR.

## Not in this slice

App installation coverage per repository (T3 GitHubAppAccess.ts) and the refused-token invalidate path;
several accounts per host (lane F).


## Review round 2 (code, terra xhigh): FAIL, fixed in this branch

- P1 sign-in race: start awaited the device-code request before registering the flow, so a cancel or sign-out
  during that request was missed. Now the flow id is reserved under the flow lock before any network call
  (status shows Pending without a code); the answer is published only if the same flow is still current;
  cancel/sign-out end even a pre-code flow. Test: sign_out_during_the_device_code_request_wins (fake GitHub
  holds the device-code answer until the sign-out returned).
- P1 fail-closed for the plain stored source: lane F's step 1 hands out ConfiguredCredentialSource, which
  could serve an expired App token during an outage or a session the configuration no longer covers until
  the sweep ran. Now credentials.rs has an AppGate registered per store folder by the App sign-in; the
  configured source refuses an App record unless the gate admits it (current client id, allowlisted host,
  origin matches, access token not expired; a token within 5 min of expiry wakes the refresher). No gate
  registered -> App records are never served. Test: the_plain_stored_source_fails_closed_for_app_records.
- P2s: one configuration snapshot per refresh (the refresh token is only sent with the client id it was
  issued to); commit rechecks the code deadline and the configuration (a_late_or_reconfigured_commit_stores_nothing);
  an expiring grant without a refresh token is refused.
- Per the review rules (at most two rounds) these fixes were verified by tests here, not by a third round.
