# Channel OAuth, Account popup and speech bearer E2E fixes (#5583, #5552, #5554, #5539, #5538)

## Goal

Five Devin E2E issues are fixed with a regression test each that fails on the baseline and passes after the fix:

- #5583: a Slack/Discord browser callback that reaches the host loopback route with the bridge's
  `handoff` + `platform` + `state_ref` completes the connection; an unknown or replayed `state_ref` fails.
- #5552: hosted web (a browser on another device) never gets the host's own loopback URL as its OAuth
  callback; it gets the bridge's manual handoff page and finishes by pasting the code.
- #5554: every OAuth callback in scope checks its state before acting on a provider `error`:
  the goat-cloud Google/GitHub callback (`auth.trygoat.ai`, repo `goat-si/goat-cloud`), the channels
  bridge Slack/Discord callbacks and the host loopback callback route.
- #5539: Settings > Account drops the popup-blocked warning once "Open sign-in page" opens the tab,
  keeps it when the retry is refused too, and keeps the pending sign-in and Cancel.
- #5538: the composer's `GET /api/speech/status` probe (and the Voice settings page, same resolver)
  sends the host bearer captured from `#token=`.

Class: C4 (OAuth state handling across host, bridge and the cloud auth service).
Out of scope (another lane): #5558, #5560, #5561, #5572, #5578.

## Baseline & Audit Evidence

Baseline `origin/goat2` `bd5406ab42` (contains `a99696f0cce6`), goat-cloud `main` `3e55f9cf98df`.
All findings below are observed by reading code at those commits.

- #5583: `packages/channels-bridge/src/oauthState.ts:301-307` appends `state_ref=<outer jti>` for loopback,
  custom-scheme and hosted targets. `crates/goat2-host-ws/src/channel_oauth_http.rs:115-135` parses only
  `state`, `handoff`, `platform`, `error`; `crates/goat2-host-channels/src/unified_manager.rs:316-318`
  then fails "Missing OAuth state". `crates/goat2-host-channels/src/bridge_client.rs:546-576` drops the init
  response's `stateJti`, and `PendingChannelOAuth` (`bridge_client.rs:110-122`) has no field for it.
  Mobile already maps `state_ref` to its own expected state (`apps/mobile/src/features/settings/mobileBotChannels.ts:108-112`).
- #5552: `apps/web/src/settings/botChannelHostAdapter.ts:97-122` returns `undefined` for hosted origins;
  `unified_manager.rs:1411-1429` then picks the host loopback whenever `local_host_base_url` is set, and
  `unified_manager_tests.rs:2568-2571` pins `https://nightly.app.trygoat.ai` -> host loopback. `apps/web/src`
  has no `channel_oauth` fragment handler. The pending banner already accepts a pasted handoff code
  (`apps/web/src/settings/ChannelCommonParts.tsx:240`, `manualHandoffSupported: true` from `bridge_client.rs:574`).
- #5554: goat-cloud `apps/goat-cloud/src/oauth.ts:1616-1625` renders "Sign-in cancelled" and clears the
  `__Host-goat_oauth_state` cookie before the cookie/state checks at `:1638-1652`; every state failure also
  clears a still-valid cookie, so a cross-site `code=x&state=wrong` navigation (SameSite=Lax) cancels a
  sign-in the same way. Same ordering in this repo: `packages/channels-bridge/src/oauth.ts` Slack and Discord
  callbacks throw `oauth_denied` before `verifyOuterState`; `channel_oauth_http.rs:160-169` renders
  "Connection canceled" for any `error` without asking the host.
- #5539: `apps/web/src/settings/AccountSettingsPage.tsx:327-336` sets `signInTabBlocked`; `:742-745` shows the
  warning while signing in; `apps/web/src/settings/AccountSignInSheet.tsx:229-235` reopens through
  `openSafeExternalUrl` and never tells the page. CloudAuthGate already clears/re-reports on reopen
  (`apps/web/src/auth/CloudAuthGate.tsx:467-472`).
- #5538: `apps/web/src/components/chat/ComposerVoiceButton.tsx:75-83` and
  `apps/web/src/settings/VoiceSettingsPage.tsx:65-73` read the desktop bridge or `?token=` only; bootstrap has
  already scrubbed `#token=` into `hostAuthToken()` (`apps/web/src/host/hostHttpBase.ts:121-128`).

## Decisions

1. #5583: keep `state_ref` on the wire (the raw host state never appears in browser-visible URLs). The host
   stores the bridge `stateJti` on the pending entry (`bridge_state_ref`, serde-default, so older
   `pending_oauth.json` files still load) and the loopback callback resolves the entry by `state` or
   `state_ref`; redemption always uses the stored raw `state`. When both are sent they must name the same entry.
2. #5552: hosted web asks for `"manual"`: any http(s) page origin that is not loopback resolves to `"manual"`
   in the web client, and the host maps a non-loopback http(s) `callbackOrigin` to `"manual"` too (version skew).
   Desktop shells still let the host use its loopback. A 1-click hosted fragment handler stays out of scope:
   the bridge allowlist entry remains, the design doc says hosted web uses the manual page today.
3. #5554, goat-cloud: validate the cookie (present, signature, expiry) and then `state` against the cookie
   before reading `error`, provider mismatch or `code`. A request that cannot prove the state renders
   "State mismatch" / "Invalid callback" and leaves a valid cookie in place; invalid or expired cookies are
   still cleared, and every failure after the state matched still clears. This is a deliberate change to the
   existing "always clear" test case for state mismatch: clearing there is the cross-site cancel itself.
4. #5554, bridge: verify the signed outer state (signature, platform, expiry) before honoring `error`; the
   error response stays `oauth_denied` for a verified state and becomes `missing_oauth_params` /
   `invalid_state` otherwise. No nonce is consumed on a provider error (unchanged).
5. #5554, host: the loopback route no longer short-circuits on `error`; `complete_loopback_callback`
   resolves the pending entry first (unknown -> "Session expired or invalid"), then a provider error returns
   a new `Denied` outcome rendered as the existing "Connection canceled" page. No pending state changes.
6. #5539: new `reopenSignInPageFromTap` in `apps/web/src/auth/signInTab.ts` reports whether the page opened
   (embedder hook: true; desktop opener: its answer; plain browser: a tab reserved inside the tap, like the
   first attempt). Account clears the warning on tap and sets it again only when the retry was refused.
7. #5538: both voice clients use the shared `hostAuthToken()`; their private resolvers are removed.
8. A-gate (codex gpt-6.1-terra xhigh, NEAR-PASS, one P1): the `state_ref` lookup is only safe because the bridge
   binds each handoff to the host-state hash, platform and host identity (`packages/channels-bridge/src/oauth.ts`
   `handleOAuthRedeem`). Folded: tests for a valid `state_ref` paired with another transaction's handoff (no
   connection), wrong platform, expired entry, restart persistence, and a failed persist of the reference
   (`start_oauth` errors before any authorize URL is returned). P2s folded: version-skew limits below, extra
   origin cases (IPv4/IPv6 loopback, desktop schemes, custom schemes, malformed), transcription bearer tests,
   and an explicit RED run for every new test.

Version skew (documented limits): a hosted web build older than this change sends no `callbackOrigin`, so a
new host cannot tell it from desktop and still picks its loopback; hosted web is redeployed from `goat2`, so the
fix reaches users with the web deploy. A new hosted web against an older host works (the older host already
accepts `"manual"`). Pending entries created before the upgrade have no `bridge_state_ref`; they still complete
by manual paste (the banner holds the raw state) or by starting again.

9. C-gate round 1 on `df904ac238`: xai/grok-4.7 xhigh PASS (0 P0/P1), anthropic/claude-opus-5-5 xhigh PASS (0 P0/P1).
   Fixed forward in this PR: (P2, grok) a slow refusal from an earlier Account tap could bring the blocked notice
   back after a later tap opened the page: each start/reopen tap now owns a fresh token in state and only the latest
   tap's answer may raise the notice (a ref counter made React Compiler bail out on `AccountSettingsMain`), with a
   test that fails without the guard; (P3, opus) a Slack/Discord start whose bridge init has no `stateJti` and a
   browser callback (loopback or deep link) is refused and its pending entry removed (manual still works), with a
   test that fails without the check (the bridge has sent `stateJti` since it shipped in #5436); (P3, opus) other
   spellings of this machine (`127.0.0.0/8`, `::ffff:127.x`, `*.localhost`, `localhost.`) keep the host loopback on
   both the host and web sides (the unspecified `0.0.0.0`/`::` stay remote, i.e. manual, on both: Chrome blocks such
   pages and the `os-side-effect-apis` ratchet reserves those literals for listeners); (P3, opus) the route test's fake host returns the real
   "Missing OAuth state" request error for a bare `error=`. Left as is: (P3, grok) the desktop deep-link parser
   (`apps/desktop/src/app/deepLinks.ts`) still requires `state`; desktop asks for the loopback callback, so that
   path is unused (Open Gaps).

## Plan (diff level)

Rust (`goat2-host-ports`, `goat2-host-channels`, `goat2-host-ws`, `goat2-host-core`):
- `crates/goat2-host-ports/src/api.rs`: `ChannelOAuthCallbackQuery.state_ref: Option<String>` (Debug redacts it);
  `ChannelOAuthCallbackError::Denied`.
- `crates/goat2-host-channels/src/bridge_client.rs`: `PendingChannelOAuth.bridge_state_ref` (`#[serde(default)]`);
  `PendingChannelOAuthStore::{attach_bridge_state_ref, peek_by_bridge_state_ref}`; `init_oauth` returns
  `BridgeOAuthInit { start, state_ref }` with `state_ref` read from `stateJti`.
- `crates/goat2-host-channels/src/unified_manager.rs`: `start_oauth` attaches the ref; new
  `LoopbackOAuthCallback<'_>` input; `complete_loopback_callback` resolves by state/state_ref, then error
  (`UnifiedChannelError::OAuthDenied`), then handoff; `resolve_callback_target` maps non-loopback http(s)
  origins to `"manual"`.
- `crates/goat2-host-ws/src/channel_oauth_http.rs`: parse `state_ref` (duplicate -> 400), drop the early `error`
  branch, render `Denied` as "Connection canceled".
- `crates/goat2-host-core/src/core/host_bot.rs`: pass `state_ref`/`error`, map `OAuthDenied` -> `Denied`.

TypeScript:
- `packages/channels-bridge/src/oauth.ts`: Slack and Discord callbacks verify state before `error`.
- `apps/web/src/settings/botChannelHostAdapter.ts`: `resolveWebOAuthCallbackOrigin` returns `"manual"` for
  non-loopback http(s) origins.
- `apps/web/src/auth/signInTab.ts`, `apps/web/src/settings/{AccountSignInSheet,AccountProfileCard,AccountSettingsPage}.tsx`:
  `reopenSignInPageFromTap` + `onOpenSignInPage` prop wired for the live cloud account.
- `apps/web/src/components/chat/ComposerVoiceButton.tsx`, `apps/web/src/settings/VoiceSettingsPage.tsx`: `hostAuthToken()`.
- `docs/design/unified-bot-channels-oauth-bridge.md` section 5.2: state_ref contract, hosted web uses manual.

goat-cloud (separate PR in `goat-si/goat-cloud`): `apps/goat-cloud/src/oauth.ts` callback order and cookie rule,
`apps/goat-cloud/test/oauth.test.ts` cases.

## Regression tests (each RED on baseline, GREEN after)

| Issue | Test |
|---|---|
| #5583 | `unified_manager_tests.rs`: start Slack/Discord, complete through `state_ref` only; bridge redeem sees the raw host state; replay and unknown ref -> `InvalidState`; mismatched `state`+`state_ref` -> `InvalidState`. `channel_oauth_http.rs`: `state_ref` reaches the API, duplicate `state_ref` -> 400. |
| #5552 | `unified_manager_tests.rs` table: hosted and other non-loopback https origins -> `manual`. `DiscordSettingsPage.test.tsx`: `resolveWebOAuthCallbackOrigin` hosted -> `"manual"`, desktop shells -> undefined. |
| #5554 | goat-cloud `oauth.test.ts`: wrong-state `error=access_denied` -> "State mismatch", cookie kept, the real callback then completes. `packages/channels-bridge/src/oauth.test.ts`: forged state + error -> `invalid_state`, valid state + error -> `oauth_denied`. `channel_oauth_http.rs`: `error` with unknown state -> `invalid_state` page; `unified_manager_tests.rs`: error with known state -> `OAuthDenied`, entry kept. |
| #5539 | `AccountSettingsPage.test.tsx`: blocked, then retry opens -> warning gone, code and Cancel stay; retry refused again -> warning stays; desktop refusal then success -> cleared. |
| #5538 | `ComposerVoiceButton.test.tsx`, `VoiceSettingsPage.test.tsx`: scrubbed `#token=` is sent as `Authorization: Bearer`. |

## Verification commands

- `cargo test -p goat2-host-channels`, `cargo test -p goat2-host-ws`, `cargo test -p goat2-host-ports`, `cargo check -p goat2-host-core --all-targets`
- `cargo fmt --check`, `cargo clippy -p goat2-host-channels -p goat2-host-ws -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings`
- `pnpm --filter @goat2/channels-bridge test`, `pnpm --filter @goat2/web exec vitest run --project unit <changed tests>`
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:frontend --changed origin/goat2`, `node scripts/check-discipline.ts`, `node scripts/check-surface-parity.ts`
- goat-cloud: `npm ci && npm run typecheck && npm test` in `apps/goat-cloud`
- PR labels: `ci:rust-test`, `ci:rust-full`, `ci:web` (no mobile, pen or desktop production paths change).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| this lane's worktree branch | channel OAuth E2E lane | goat repo fixes | (pending) |
| goat-cloud fix branch | channel OAuth E2E lane | #5554 auth callback | (pending) |

## Verification Proofs

RED (observed on the baseline behavior, before each fix):

- #5538: `ComposerVoiceButton.test.tsx` (status + transcribe) and `VoiceSettingsPage.test.tsx`: 3 failed,
  `expected undefined to be 'Bearer frag-tok'`.
- #5539: `AccountSettingsPage.test.tsx -t 5539`: 2 failed, the page still contains "Your browser didn't open the
  sign-in page" after the retry opened the tab (plain browser and desktop opener); the refused-retry case passes.
- #5552: `DiscordSettingsPage.test.tsx -t 5552`: `expected undefined to be 'manual'`; host table under the RED probe:
  `input="https://nightly.app.trygoat.ai" produced wrong callbackTarget`.
- #5554: bridge `oauth.test.ts`: `expected 'oauth_denied' to be 'invalid_state'` (Slack and Discord); goat-cloud
  `oauth.test.ts -t 5554`: wrong-state error page did not contain "State mismatch"; host route under the RED probe:
  unknown-state error rendered "Connection canceled".
- #5583: under the RED probe (stored reference and `state_ref` parsing removed, early `error` branch restored), the
  route returned 400 instead of 200 for `handoff+platform+state_ref`, a duplicate `state_ref` was accepted, and the
  manager lookup failed with `Err(InvalidState)`; 4 manager tests and 3 route tests failed. The probe was reverted
  (`git checkout`) before any commit.

GREEN on `df904ac238` (goat) and `3fdf247` (goat-cloud):

- `cargo test -p goat2-host-channels -p goat2-host-ws`: 236 + 393 passed (plus integration binaries), 0 failed.
- `cargo fmt --check`: exit 0. `cargo clippy -p goat2-host-channels -p goat2-host-ws -p goat2-host-ports -p goat2-host-core --all-targets -- -D warnings`: no findings.
- `pnpm --filter @goat2/channels-bridge test`: 39 passed; its `tsc`: exit 0.
- `cd apps/web && pnpm exec vitest run --project unit`: 1108 files, 7482 passed, 1 skipped.
- `cd apps/web && pnpm exec vitest run --project browser src/AccountPopupRetry.browser.test.tsx`: 2 passed in headless
  Chromium (light and dark captures, uploaded with the PR).
- `pnpm typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `pnpm check:frontend --changed origin/goat2`: ok, 0 new.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings. `pnpm check:parity`: 0 findings.
  `pnpm check:i18n`: 9 languages, 0 problems. oxlint on the touched folders: exit 0.
- goat-cloud `apps/goat-cloud`: `npm run typecheck` exit 0, `npx vitest run` 58 passed, `wrangler deploy --dry-run` exit 0.

NOT RUN: a real Slack/Discord/Google consent (no provider credentials in this lane); a live cross-device hosted-web
session against a real host; `cargo test --workspace` and the `goat2-host-core` test suite (its change is the
callback adapter, covered by `cargo check`/Clippy and the route and manager tests; CI `ci:rust-test`/`ci:rust-full`
cover the rest); the goat-cloud production deploy (owner-only).

After the C-gate follow-ups, on `837e1498b3`: `cargo test -p goat2-host-channels -p goat2-host-ws` 237 + 393 passed;
`cargo fmt --check` exit 0; Clippy `-D warnings` on the touched crates clean; web unit project 1108 files, 7483 passed,
1 skipped; `AccountPopupRetry.browser.test.tsx` 2 passed (captures regenerated); `pnpm check:ratchets` exit 0
(`react-compiler-bailouts` and `os-side-effect-apis` back at 0 after the follow-up fix); web typecheck exit 0;
discipline 0 findings. RED probes: the slow-refusal Account test and the missing-`stateJti` start test each failed
with their guard removed.

goat-cloud PR: goat-si/goat-cloud#4 (head `3fdf247`).

## Open Gaps

- Hosted-web 1-click (a `#channel_oauth` handler) is not built; hosted web uses the manual handoff page.
- Desktop custom-scheme deep links (`apps/desktop/src/app/deepLinks.ts:96-152`) still require `state`; no
  current client asks for a custom-scheme callback on desktop, so the path is unused.
- The goat-cloud fix reaches `auth.trygoat.ai` only after its PR merges and the owner deploys the Worker.

