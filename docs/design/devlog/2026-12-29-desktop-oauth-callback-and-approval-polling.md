# Desktop OAuth callback canonicalization and background phone-approval polling

## Goal

1. Accept benign browser and Windows-shell OAuth redirect artifacts (`goat2://oauth/callback/?state=...&handoff=...` and bare empty trailing `#`) in the Desktop main-process deep-link parser while keeping `/callback/extra`, dot segments (`/callback/extra/..`, `/callback/%2e`), `/callback//`, and non-empty `#frag` / `##` fail-closed rejected.
2. Keep pending phone sign-in approval polling (`phoneAccountAdmitsStore`) gently alive while the Desktop window is hidden/minimized **only when signed into a cloud account**, and trigger immediate refreshes on window `focus` / `visibilitychange`, without regressing idle hidden-page guards (`apps/web/src/perf/idleWork.test.tsx`) or violating `check:ratchets`.

## Baseline & Audit Evidence

Baseline commit: `2123945b075` (`origin/goat2`, 2026-12-29). Reported by Opus 5.6 audit (`thr_99a3ceded9044eea98f719130681bcae`) and verified directly in code:

- **Desktop OAuth callback parsing (`apps/desktop/src/app/deepLinks.ts:164-215` at `2123945b075`):**
  - `parseOAuthCallbackDeepLink` rejected `parsed.pathname !== "/callback"`, so Windows Shell / browser redirects appending a trailing slash (`/callback/`) returned `null`.
  - Bare empty trailing `#` passed WHATWG `new URL(rawUrl).hash === ""`, leaving the trailing `#` in `link.url`, while `/callback/?...#` failed on the slash.
  - `classifyIncomingDeepLink` (`deepLinks.ts:322`) rejected bare trailing `#` on no-payload focus return links (`goat2://oauth/callback#`, `goat2://open/#`).
  - `openLaunchArguments` (`apps/desktop/src/app/oauthReturn.ts:4-13`) already safely unwraps one pair of Windows quotes without decoding embedded flags.
- **Background phone-approval polling (`apps/web/src/onboarding/phoneAccountAdmitsStore.ts:41-55` at `2123945b075`):**
  - Used `visibleInterval(poll, 3000)` only, pausing completely whenever `document.visibilityState === "hidden"`.
  - Inspected `crates/goat2-host-ws/src/account_pending_http.rs` and `crates/goat2-pen-node/src/clients/phoneadmit.rs` (read-only): Pen has `phone.account.watch` internally, but `goat2-host-ws` currently exposes only `GET /api/account/phone-admits` (HTTP poll-only, no WS push frame yet; matches `docs/design/devlog/2026-12-25-web-spin-guard.md`).
  - Inspected `apps/web/src/perf/idleWork.test.tsx:253-286`, `scripts/lib/perf-guards-web-wakes.ts`, `scripts/lib/os-side-effects.ts`, `apps/web/src/notifications/ThreadNotifications.tsx`, `apps/web/src/notifications/badge.ts`, and `apps/desktop/src/notifications/desktopNotificationIpc.ts`.

## Decisions

1. **Strict fail-closed OAuth canonicalization (`apps/desktop/src/app/deepLinks.ts`):**
   - Reject any `#` that is not a single bare trailing `#` (`firstHashIndex !== rawUrl.length - 1`), then validate the raw authority+path prefix (`/^[a-zA-Z0-9-]+:\/\/[oO][aA][uU][tT][hH]\/callback\/?\?/`) *before* `new URL()` runs so dot segments (`/callback/extra/..`, `/callback/%2e`, `/x/../callback`) cannot fold into `/callback`.
   - Canonicalize the returned `url` to `${scheme}://oauth/callback${parsed.search}` so downstream `evaluateAuthCallbackGate` receives the canonical form without trailing `/` or bare `#`.
   - Allow optional bare trailing `#` (`\/?#?$`) on no-payload focus return links in `classifyIncomingDeepLink` while keeping `#x` and `##` rejected.
2. **Signed-in gentle background polling (`apps/web/src/onboarding/phoneAccountAdmitsStore.ts`):**
   - Keep `visibleInterval(poll, 3_000)` for visible foreground polling.
   - While hidden and **signed into a cloud account** (`getCloudAccountHttpBridge().snapshot.data?.authenticated === true` with non-null `accountId`), arm a single non-overlapping chained `setTimeout` every `15_000` ms (`BACKGROUND_POLL_INTERVAL_MS`). Keep the timer armed across transient missing endpoints while hidden and signed in so polling recovers automatically.
   - While hidden and **not signed into a cloud account**, hold zero timers and make zero requests (preserving `apps/web/src/perf/idleWork.test.tsx` and zero idle wakeups for local-only sessions).
   - Refresh immediately on `window` `focus` (coalesced with `visibilitychange` via `inFlight`) so an already-visible unfocused window updates immediately on activation.
   - Subscribe to `onAccountBoundary` (`apps/web/src/host/hostIdentity.ts`): track `lastAccountId` and on account change (sign-out, sign-in, or direct account A -> B switch), bump `pollGeneration`, reset `inFlight`, clear stale `requests` to `EMPTY`, and re-sync the background timer. Same-account token rotations preserve current requests without flicker.
3. **OS notification and window badge intentionally deferred (within strict write scope):**
   - `ThreadNotifications.tsx` (`watchNeedsYouCount`) owns `setNotificationBadge` under the inbox-count invariant; writing to it from `phoneAccountAdmitsStore.ts` would race and be overwritten.
   - `window.goat2Desktop.showNotification` requires a `threadId` (`apps/desktop/src/notifications/desktopNotificationIpc.ts:82`) and `ThreadNotifications.tsx:66-73` navigates to `open(threadId)` on click for unknown ids.
   - Raw renderer `new Notification(...)` is guarded by the `os-side-effect-apis` ratchet (`scripts/lib/os-side-effects.ts:35`, `max: 0` outside allowlisted notification modules).
   - This PR therefore keeps pending requests pre-fetched and ready in `AccountJoinDock` and does not claim OS banner alerts while hidden.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/desktop-oauth-callback-and-approval-polling` | Scoped `$cxc-loop` lane | `apps/desktop/src/app/`, `apps/web/src/onboarding/` (+ tests & devlog) | Based on `2123945b075` (2026-12-29) |

## Cross-Model C4 Pre-PR Review

- Reviewer: Codex `anthropic/claude-opus-5-6` (`reasoningEffort: "high"`, `runtimeMode: "full-access"`).
- Verdict: **`APPROVE`** (0 P0, 0 P1, 2 P2, 3 P3).
- Addressed all actionable review findings before final verification:
  - **P2-1** (late in-flight fetch after sign-out): bump `pollGeneration` and reset `inFlight` on `accountId` change + added deferred-fetch regression test.
  - **P2-2** (direct account A -> B switch): track `lastAccountId` and clear on account change while preserving same-account token refresh + added regression test.
  - **P3-1** (dot-segment folding in `new URL()`): raw prefix check before `new URL()` + added rejection tests for `/callback/extra/..`, `/callback/%2e`, `/x/../callback`.
  - **P3-2** (transient missing host endpoint while hidden): keep 15 s background timer armed while hidden & signed in + added recovery test.
  - **P3-3** (accurate claim scope): documented clearly that OS notifications/badges are out of scope here.

## Verification Proofs

Observed fresh on final HEAD after applying all review fixes:

- Red -> green before fixes:
  - `node --test apps/desktop/src/app/deepLinks.test.ts apps/desktop/src/app/oauthReturn.test.ts`: 3 failed before fix (`goat2://oauth/callback/?...`, `GOAT2://open/#`, Windows argv quoted `/callback/?...`).
  - `pnpm --filter @goat2/web exec vitest run --project unit src/onboarding/phoneAccountAdmitsStore.test.ts`: 4 failed before fix (hidden signed-in polling, account-boundary arm/cancel, focus refresh, notification).
- Fresh green checks on final HEAD:
  - `node --test apps/desktop/src/app/deepLinks.test.ts apps/desktop/src/app/oauthReturn.test.ts apps/desktop/src/app/oauthCallbackGate.test.ts` -> pass (19/19)
  - `pnpm --filter @goat2/desktop typecheck` -> pass
  - `pnpm --filter @goat2/web typecheck` -> pass
  - `pnpm --filter @goat2/web exec vitest run src/onboarding/phoneAccountAdmitsStore.test.ts src/perf/idleWork.test.tsx src/onboarding/accountJoinDock.test.tsx src/onboarding/deferredDocks.test.tsx src/test/entryIsolation.test.ts` -> pass
  - `pnpm check:frontend` -> pass
  - `pnpm check:i18n` -> pass
  - `pnpm check:ratchets` -> pass
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass (0 findings)

NOT RUN: Rust host tests/clippy (zero Rust edits), mobile iOS/Android builds (zero mobile edits), packaged Electron Windows protocol launch E2E, live phone pairing E2E.

## Open Gaps

1. **P2 — Host WS push for `phone.account.watch`:** `crates/goat2-host-ws` still serves `phone.account.pending` only over HTTP polling; wiring `goat2-pen-node`'s existing `phone.account.watch` stream into a WS host frame will eliminate both the 3 s visible poll and the 15 s hidden poll.
2. **P2 — OS notification for background phone approvals:** Add a non-thread / account-admission notification kind in `apps/desktop/src/notifications/desktopNotificationIpc.ts` and `apps/web/src/notifications/ThreadNotifications.tsx` (respecting user notification preferences and never echoing the 6-digit SAS code) so users are alerted while Desktop is minimized.
