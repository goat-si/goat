# Login and onboarding audit across OS surfaces (2026-12-09)

Branch `goat2_login-onboarding-full-audit` from `origin/goat2` `fa78adffd97` (it includes #4819 and #4834). The trigger was a
report that Google sign-in fails on Windows. DESKTOP-7ITA50E runs the live Windows repro in parallel. This entry is the
code, contract and state-machine audit of the sign-in chain on desktop (Windows, macOS, Linux), web, hosted web,
mobile, `goat2-host-ws`/`goat2-host-kit` and Pen. The cloud side was read at `goat-si/goat-cloud` `d6e20a4786c`.

## Chain audited

1. Gate: `apps/web/src/auth/CloudAuthGate.tsx` -> `signInTab.ts` `startSignInFromTap` -> `cloudAccountClient.ts`
   `beginCloudSignIn` -> `POST /api/account/login` with `localCallbackOrigin` (from the desktop endpoint `ws://127.0.0.1:<port>`,
   `crates/goat2-host/src/server.rs:907`).
2. Host: `crates/goat2-host-ws/src/account_http.rs` `post_login` -> Pen `account.login` (`wait:false`) -> `directOAuthUrl` =
   `{loginUrl}/v1/oauth/<provider>/start?code&callback&state` (`account_oauth_handoff.rs` `build_direct_oauth_url`).
3. OS browser: preload `goat2Desktop.openExternal` -> IPC `goat2:open-external` -> `shell.openExternal` (`apps/desktop/src/main.ts`).
4. Cloud: `oauth.ts` start (302 to Google, `__Host-goat_oauth_state` cookie, `SameSite=Lax`) -> callback mints `g2h_` handoff ->
   meta refresh to `http://127.0.0.1:<port>/api/account/oauth/callback?state&handoff`.
5. Host callback: `http_guard` (navigate/document exemption) -> `take_by_nonce` -> `POST {loginUrl}/v1/device/complete-handoff` ->
   background Pen `account.login.complete`; meanwhile the app polls `/api/account/login/complete` and `/api/account/status`.
6. Pen: `pen/internal/daemon/login_flight.go` joins every completion of one device code into one flight on the daemon
   context; `redeemDeviceCode` registers, binds and stores state (#4834 fixed the token zeroing).

## Findings

No P0 is shown by the code.

**P1-1, fixed. A refused OS browser launch left desktop sign-in waiting silently.**
`apps/desktop/src/shell/openExternal.ts` swallowed the `shell.openExternal` error without a log. On `false`,
`apps/web/src/v1/seam/localApi.ts` fell back to `window.open`, which `main.ts` `setWindowOpenHandler` sends to the same
`shell.openExternal`. `signInTab.ts` returned `"opened"` without awaiting the result. In the direct OAuth flow the
waiting card hides the URL and the code. A machine whose OS opener rejects was stuck with no error, no link and no log
line. That covers Windows `ShellExecuteEx` and macOS `NSWorkspace` failures, such as no association or a policy, and
a missing `xdg-open` on Linux. On Linux, Electron counts `xdg-open` as success once it starts, so a missing default
browser there still looks opened, and the alert cannot show; the reverse-paste fallback remains. When
`shell.openExternal` rejects after it did
open a page, the fallback opens a second `/v1/oauth/<provider>/start`. That start replaces the cloud's
`__Host-goat_oauth_state` cookie (`goat-cloud oauth.ts:299-301,1317-1339`), so the first tab fails at the Google callback.
The live Windows repro should check this failure mode.
Fix: `openInDesktopBrowser` awaits the bridge, with no `window.open` retry. The gate shows
`authGate.browserOpenFailed` with a "Copy sign-in link" button, and main logs `open-external failed: <origin>: <error kind>`
(the error code or name only; the OS message can echo the URL or its query and is never logged).

**P2-1, fixed. A transient auth failure at the callback consumed the single-use state.** `get_oauth_callback` took the
state before redeeming. When the service answered 429 or could not be reached, reloading the tab said "already used or
expired". Often the handoff had not been used yet. Fix: `PendingHandoffStore::restore` puts the entry back unless it
expired or a sign-out cleared the store since the take (`generation`). The page asks for a reload. A retry is not
guaranteed to succeed: a 5xx or a lost answer can follow a redemption that landed. The service's atomic `consumed_at`
claim (`goat-cloud oauth.ts:1853-1864`) then answers 409 and never redeems twice, and Pen's poll still collects the
approved device code.

**P2-2, fixed. Callback outcomes were never logged.** Each callback failure and a background Pen completion that did not
answer now log a `warn` line with a category only (no state, code or URL).

**P2-3, open. A `localhost` callback origin is kept verbatim** (`validate_local_callback_origin`). The host listens on
`127.0.0.1` only, and Linux lets another server bind `[::1]:<port>` beside it (`server.rs` port tests). A browser that
resolves `localhost` to `::1` first can deliver the callback to that server. Desktop always sends `127.0.0.1`, so this
affects only web pages opened via `localhost`. Recommendation: canonicalize to `127.0.0.1`. That changes the expectation
in `login_start_generates_direct_oauth_url_and_rejects_non_loopback_callback`, so it needs an owner ruling.

**P2-4, open. The handoff redemption trusts only webpki roots.** `reqwest` uses `rustls-tls` (root `Cargo.toml:98`), while
Pen (Go) and the browser use the OS trust store. On networks with TLS inspection, common on managed Windows, the
Google step succeeds and only the callback fails with "Auth service unreachable". Recommendation: redeem through Pen or
add native roots. Both are dependency or contract decisions.

**P2-5, open, needs the live check. The built-in browser's Google identity is inconsistent.** `BrowserClientHints.ts`
sends Electron's own UA, including `Electron/<v>`, as the header to `accounts.google.com`, while `navigator.userAgent` there
is the clean Chromium UA. GOAT 1 strips `Electron/` only for Teams. The code cannot settle whether Google refuses this; the
live repro can.

**P2-6, open, cloud side. "Open browser again" during a running sign-in replaces the state cookie** that a tab already at
Google needs. This is the same mechanism as the double launch in P1-1.

## Checked and fine

- Start, callback and redeem parameters (`code`, `callback`, `state`, `handoff`; `deviceCode`/`handoffCode`) match
  `goat-cloud` `validateLoopbackCallback`, `LOCAL_STATE_PATTERN` (the 64-hex nonce fits) and `complete-handoff`.
- `http_guard` admits the meta-refresh navigation (`Sec-Fetch-Site: cross-site`, `navigate`, `document`, no Origin) and
  rejects cross-site fetch probes. Chrome's Local Network Access does not gate main-frame navigations (Chrome 142
  notes). Without Sec-Fetch headers the request passes as before.
- Pen's flight runs on the daemon context (`control.go` `handleControl`), so the host's 15 s/180 s call timeouts do not
  cancel a running poll. The callback's background completion and the app's poll share one flight.
- `expiresAt` is milliseconds end to end. The nonce has 128 bits of CSPRNG entropy and is compared in constant time.
- Gate state machine: `busyAction` is cleared on every path; polling stops on authentication, expiry, cancel and
  unsubscribe; Pen warm-up keeps a signed-in snapshot and retries five times; a status without `data` keeps the gate hidden.
- Mobile has no cloud OAuth (it pairs). Hosted web uses `web-start` with the `#web_auth` fragment, scrubbed at once.

## Verification (head of this branch)

- Red first: `d28896b9d7` (the gate tests then lived in `CloudAuthGate.test.tsx`; their move to
  `CloudAuthGate.desktopOpen.test.tsx` failed 2/3 again with the base `signInTab.ts`/`CloudAuthGate.tsx`), `ca98cbc3f3`
  (desktop: 0 reasons reported), `2afb0a7c0d` (host: reload answered 400).
- `pnpm exec vitest run src/auth/` (apps/web): 3 files, 27 passed. `pnpm run typecheck` (apps/web, apps/desktop): exit 0.
- `node --test src/shell/openExternal.test.ts src/preload.openExternal.test.ts` (apps/desktop): 4 passed.
- `cargo test -p goat2-host-ws --lib`: 264 passed. `cargo clippy -p goat2-host-ws --all-targets -- -D warnings`: clean.
- `pnpm check:ratchets`: exit 0. `python3 scripts/v1-lift.py --check`: 0 problems. `node scripts/check-discipline.ts origin/goat2`: 0 findings.

NOT RUN: a live Windows, Linux or macOS sign-in (DESKTOP-7ITA50E runs the Windows repro); `cargo test --workspace`; full CI.
