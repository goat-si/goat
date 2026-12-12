# macOS launch env, auth and onboarding modal bundle (#5591 #5613 #5611 #5612 #5616 #5588 #5587)

## Goal

Seven E2E-macOS findings from the nightly 20261212.3 casebook, fixed in one PR against goat2:

- #5591 / #5613: a Finder/Dock launch gets the Claude credential variables and the proxy family the person exports in
  the login shell, exactly as a Terminal launch does, without persisting a credential or a proxy URL anywhere.
- #5611: an EC2-style hostname (and Pen's 32-byte cut of it) is flagged as a shared image hostname on first run, so the
  identity step offers the computer's own label; Pen no longer cuts a long FQDN mid-word.
- #5612: Settings > Account shows the expired device code state and a way to get a new code.
- #5616: keyboard focus stays inside the onboarding dialog across step changes.
- #5588: the local host throttles rapid sign-in starts with a 429 and Retry-After; a 429 from the login service reaches
  the person as the readable rate-limit message.
- #5587: GOAT's hosted web client always sends a canonical lowercase return origin. The case-sensitive allowlist itself
  is in goat-cloud (follow-up below); this repo cannot fix the live service.

## Baseline & audit evidence

Baseline: origin/goat2 a08afd3be7 (2026-12-13). Every finding below is read from code at that commit (inferred) unless
labelled observed.

- #5591/#5613: apps/desktop/src/shell/DesktopShellEnvironment.ts:21-48 (LOGIN_SHELL_ENV_NAMES) and :57-73
  (FILL_IF_MISSING) carry no ANTHROPIC_* / CLAUDE_CODE_OAUTH_TOKEN and no *_PROXY / CODEX_CA_CERTIFICATE names. The
  Claude probe reads exactly those credential names (crates/goat2-engine-claude/src/probe/auth_status.rs:182-198).
  The capture builder rejects lowercase names (apps/desktop/src/shell/shellEnvironmentCapture.ts:5, /^[A-Z0-9_]+$/),
  so http_proxy & co. cannot be asked for today. With a cache the host starts at once from the cached answer
  (apps/desktop/src/mainReady.ts:90,110-114), so a value that is never cached would miss every cached launch's host.
- #5611: crates/goat2-fleet/src/naming.rs:87-100 checks the ip- rule on the whole name; "ip-172-16-255-2.us-west-2.comput"
  splits into 6 dash parts and is not flagged. pen/internal/cli/common.go:104-124 cuts the hostname at 32 bytes mid-label.
- #5612: cloudAccountClient.ts:404-425 sets loginExpired; apps/web/src/auth/cloudAccountCodec.ts:488-497 drops it when it
  builds the Settings flow; AccountSignInSheet.tsx:201-215 renders only the static expiry line.
- #5616: apps/web/src/onboarding/WelcomeShell.tsx:18-33 focuses the dialog once on mount and wraps Tab only at the edges;
  when a step unmounts the focused button, focus falls to body and the background composer can take it.
- #5588: crates/goat2-host-ws/src/account_login_http.rs:48-111 forwards every authenticated start to Pen; Pen's
  startDeviceFlow (pen/internal/login/client.go:305-339) turns a 429 into "login service answered 429: <raw body>",
  which pen_error_response (crates/goat2-host-ws/src/account_status_http.rs:423-462) does not recognise as rate limiting.
- #5587: apps/web/src/hosted/hostedAuth.ts:183-191 percent-encodes returnOrigin as given. The rejecting comparison is in
  goat-cloud's /v1/oauth/<provider>/web-start (not in this repository; reported live by the issue). Pen's
  ValidTempWebOrigin (pen/internal/login/qr_transcript.go:247-259) is a deliberate strict canonical check on a signed
  transcript and stays as is.

## Classification

C4 overall (login-shell secrets and their persistence, an auth throttle, an auth origin). #5611, #5612 and #5616 alone
are C2/C3. Independent A-gate before building; dual C-gate review before the PR.

## Plan

1. Desktop env (#5591, #5613), apps/desktop/src/shell/:
   - Ask the login shell for two groups: Claude credentials (ANTHROPIC_API_KEY, ANTHROPIC_AUTH_TOKEN,
     CLAUDE_CODE_OAUTH_TOKEN, plus ANTHROPIC_BASE_URL so a gateway key is not sent to the default endpoint) and the
     proxy family (HTTP_PROXY, HTTPS_PROXY, ALL_PROXY, NO_PROXY and their lowercase spellings). Each group is applied
     whole and only when the launch environment sets none of it (same rule as the Android SDK and locale groups), so a
     launchctl or Terminal value is never mixed with or replaced by the shell's.
   - CODEX_CA_CERTIFICATE and REQUESTS_CA_BUNDLE join the CA paths (fill if missing, cached like SSL_CERT_FILE).
   - The two groups are never written to shell-environment-cache.json. The cache records only the names the shell
     exported (shellOnly). When the cache lists a name the launch lacks, or predates the field, the host start waits
     for the live login-shell answer (bounded by the existing 10 s probe deadline) instead of starting from the cache.
   - The capture name rule widens to /^[A-Za-z_][A-Za-z0-9_]*$/ (still no shell metacharacters).
   - Nothing logs values; the log lines stay name-free.
2. #5611: naming.rs judges a dotted name by its first DNS label too (ip-a-b-c-d, image names, container ids); Pen's
   defaultName drops whole trailing DNS labels when a hostname is over 32 bytes and trims trailing separators.
3. #5612: AccountSignInFlow gains expired; toAccountSessionState sets it from loginExpired; the sheet shows
   authGate.codeExpired + authGate.codeExpiredHint, hides the dead code, copy and open-browser actions and offers
   authGate.generateNewCode (restarts through onStartSignIn); the status pill reads "Code expired". Existing keys only,
   so the nine locales stay at parity.
4. #5616: WelcomeShell's mount effect also watches the dialog's subtree and document focusin: focus that ends up
   outside the dialog (body after a step change, or a background control) returns to the dialog; focus inside another
   modal layer outside it (aria-modal, dialog, alertdialog, menu, listbox) is left alone.
5. #5588: the account router state of one data dir (desktop and phone routers) shares a sign-in start limiter: at most
   5 forwarded starts per rolling 60 s; the next gets 429 {error: rate_limited} with Retry-After and never reaches
   Pen. Pen's startDeviceFlow maps a service 429 to ErrRateLimited, which the host already answers as 429 rate_limited.
6. #5587: buildHostedWebOAuthStartUrl sends new URL(o).origin when it differs from the input only by letter case; any
   other input goes unchanged so the server keeps rejecting it.

## Verification

- pnpm --filter @goat2/desktop exec node --test src/shell/DesktopShellEnvironment.test.ts (RED on base for capture,
  no-cache, group precedence, shellOnly wait).
- cargo test -p goat2-fleet naming; cargo test -p goat2-host-mesh identity; cargo test -p goat2-host-ws account.
- go test ./internal/cli/ ./internal/login/ (in pen/).
- vitest: AccountSignInSheet, cloudAccountCodec, WelcomeShell, hostedAuth tests.
- pnpm -r typecheck, pnpm check:ratchets, pnpm check:i18n, pnpm check:frontend --changed origin/goat2,
  node scripts/check-discipline.ts origin/goat2.

## goat-cloud follow-ups (outside this repository)

- #5587: /v1/oauth/<provider>/web-start must parse return_to with the URL parser and compare the canonical origin
  (lowercase host, https, no userinfo/path/query/fragment) against the allowlist; test matrix from the issue.
- #5588: /v1/device/start needs its own server-side limit (node key + IP), 429 with Retry-After; the host limiter added
  here bounds what one GOAT host sends but cannot stop a caller that skips the host.

## A-gate (gpt-6.1-terra xhigh, 2026-12-13): FAIL, folded

- P1 cached launch misses an export added after the cache was written: every cached launch now gives the login
  shell a bounded grace (2 s) before the host starts from the cache; a cache that lists credential or proxy names
  (or predates that list) waits up to the probe deadline (10 s). Both waits are overall bounds (race with a timer),
  so several candidate shells can no longer stretch them; the no-cache launch keeps waiting for the first answer.
- P1 limiter boundary: the slot is reserved under one lock immediately before the Pen call, after authentication,
  body, provider, URL and deletion checks, in the per-data-dir shared caches. Tests: concurrent starts, both URL
  aliases, 401s that burn nothing, rolling window expiry (injected clock), separate data dirs. The phone router
  mounts no login start today.
- P2 Settings restart: the sheet's "Generate new code" calls onStartSignIn for store-backed and supplied sessions.
- P2 focus layers: only a layer (dialog, alertdialog, aria-modal, menu, listbox) opened after the welcome dialog
  mounted keeps focus; layers already on the page count as background. The guard watches the document body so
  focus that falls to body after any removal comes back.
- P2 deadline: covered by the bounded waits above.
- #5611 single label over 32 bytes: hard cut, trailing separators trimmed. #5587: tests for userinfo, path, port,
  Unicode and malformed input; Pen's ValidTempWebOrigin untouched.

## Build (2026-12-13)

Commits on top of a08afd3be7, each with a regression test that failed before its fix:

| Commit | Issue | RED on the old code | GREEN |
|---|---|---|---|
| 61f50f5923 | #5591 #5613 | DesktopShellEnvironment.test.ts: 8 of 33 fail (incl. real zsh and bash capturing a lowercase name) | 33/33 |
| 8823ea35fb | #5611 | goat2-fleet naming test and goat2-host-mesh EC2 identity test fail; Go TestNodeNameFromHost shows "ip-172-16-255-2.us-west-2.comput" | pass |
| 174475c976 | #5612 | 4 new vitest cases fail | pass |
| 17fa249788 | #5616 | 3 WelcomeShell vitest cases fail; Playwright "keyboard Continue" fails ("Tab after Continue left the welcome dialog") | pass |
| 7f720b7e3f | #5588 | host limiter tests fail without the reservation; Go device-start 429 returns the raw body | pass |
| 908fa25885 | #5587 (client half) | builder sends "https://NIGHTLY..." unchanged | pass |
| 47a153b9ca | C-gate follow-ups | restart-provider and failed-restart cases fail; slot-release case fails | pass |

## C-gate (dual review, read-only, on 908fa25885)

- xai/grok-4.7 xhigh: PASS, no P0/P1. P2: a failed restart showed the dead code as "Signing in"; restart always used
  Google. P3: a service 429 loses Retry-After through Pen; a slow shell misses a new export within the 2 s grace.
- anthropic/claude-opus-5-5 xhigh: PASS, no P0/P1. P2: restart provider; the 2 s grace and no hint for a late
  answer. P3: Pen-unavailable starts spend budget; background layers mounted after the dialog count as above it;
  __MISE_DIFF is cached (pre-existing); Unicode case folding in the origin helper; Bedrock/Vertex env family; devlog
  receipts.
- Folded in 47a153b9ca: restart with the expired code's provider, keep the expired state and show the start error,
  release a start Pen never took, fold case for printable ASCII only. The rest is listed under follow-ups.

## Check (fresh, code at 47a153b9ca)

- pnpm -r typecheck: exit 0. pnpm lint:oxlint: exit 0 (warnings only in untouched files).
- pnpm check:ratchets: exit 0. pnpm check:i18n: 9 languages, 0 missing keys, 0 problems.
- pnpm check:frontend --changed origin/goat2: exit 0. node scripts/check-discipline.ts origin/goat2: 0 findings.
- pnpm check:parity: 0 findings.
- apps/desktop node --test "src/**/*.test.ts": 1794 tests, 1787 pass, 6 skipped, 1 fail (compileCache, below).
- apps/web vitest src/settings src/auth src/hosted src/onboarding: 933 tests, 931 pass; the 2 failures are timeouts
  in untouched files that pass alone (39/39).
- apps/web Playwright e2e/welcome-popup.spec.ts: 10 passed.
- cargo test -p goat2-fleet: 101 passed. cargo test -p goat2-host-ws --lib: 414 passed, 1 ignored.
- cargo test -p goat2-host-mesh (skipping the pen_dial hang below): 287 passed, 1 ignored.
- cargo clippy -p goat2-fleet -p goat2-host-mesh -p goat2-host-ws --all-targets -- -D warnings: clean.
  cargo fmt --check on the same crates: clean.
- go test ./internal/login/ ./internal/cli/ (pen): ok; go vet and gofmt clean.

Failures that reproduce on origin/goat2 sources on this machine (not caused by this change):

- apps/desktop src/runtime/compileCache.test.ts "a launch uses the shipped entry as it is": fails with base sources.
- crates/goat2-host-ws tests/wire_budget.rs wire_budget_30_scenarios: flaky, 2 of 4 base runs and 1 of 3 head runs fail.
- crates/goat2-host-mesh pen_dial::tests::a_short_write_can_be_followed_by_shutdown_at_once: hangs past 60 s on base
  and head. control_plane hub_ops three_voter_cluster test failed once under load and passes alone.

Local toolchain notes: the Command Line Tools linker here cannot read the newest macOS SDK's stubs, so cargo ran
with SDKROOT set to the 26.5 SDK per command; Go 1.26.12 ran from a lane scratch folder. Nothing global changed.

NOT RUN: fish and nu real login-shell probes (not installed); their command builders are unit-tested.
NOT RUN: a packaged-app Finder launch (manual MAC-19 / MAC-W01); covered by fake and real zsh/bash shell tests.
NOT RUN: an EC2 Mac first run; covered by naming, identity and Pen tests.
NOT RUN: goat-cloud changes for #5587 and #5588 (other repository).
NOT RUN: Windows and Linux runs of the desktop and host changes.
NOT RUN: ci:* opt-in jobs, per the coordinator's 2026-12-13 instruction (fast CI plus these local receipts).

## Follow-ups

- goat-cloud #5587: compare the canonical return_to origin (lowercase ASCII host, https, no userinfo/path/query/fragment).
- goat-cloud #5588: a server-side /v1/device/start limit with Retry-After; Pen could carry that Retry-After to the host.
- Claude Bedrock/Vertex/Foundry variables (CLAUDE_CODE_USE_* and the cloud credentials they need) and Codex's
  OPENAI_API_KEY are not imported from the login shell yet.
- __MISE_DIFF is cached as before; mise [env] values inside it can include credentials.
- A first login-shell answer that arrives after a cached host start gives no restart hint.
- The focus guard treats a background dialog, menu or listbox that mounts after the welcome dialog as a layer above it.
- The host's own 429 message is English only.

## Merge with goat2 65621485a3 and post-merge check

- Merged origin/goat2 65621485a3. Conflicts in WelcomeShell.test.tsx, AccountProfileCard.tsx and AccountSignInSheet.tsx
  were additive (upstream's IME Escape tests and onOpenSignInPage next to this branch's focus tests and onRestart);
  both sides kept.
- The #5612 page-level tests moved to apps/web/src/settings/AccountSettingsPage.expired.test.tsx, so
  AccountSettingsPage.test.tsx stays under the 1000-line ratchet (it is now identical to goat2's).
- Post-merge, fresh: cargo test goat2-fleet 101 passed, goat2-host-ws --lib 416 passed, goat2-host-mesh --lib 287 passed
  (pen_dial hang skipped); clippy -D warnings and fmt --check clean; go test pen login and cli ok; pnpm -r typecheck,
  lint:oxlint, check:i18n (0 problems), check:frontend --changed, check-discipline (0), check:parity (0) all exit 0;
  apps/desktop 1796 tests, 1790 pass, 0 fail, 6 skipped (compileCache passes after the merge); apps/web vitest
  settings/auth/hosted/onboarding: the only failures are timeouts in untouched files that pass alone (23/23);
  Playwright welcome-popup.spec.ts 10 passed.
- pnpm check:ratchets: the only regression is host-core-src-lines 119811 / 119810, which fails on origin/goat2 itself
  (goat2-host-core is untouched here; the same base failure is recorded on open PRs #5698 and #5714).
