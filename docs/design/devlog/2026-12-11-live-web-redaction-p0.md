# Live Web Browser Redaction P0/P1 Fixes

## Goal

Resolve three live commercial-website redaction failures in the desktop preview automation & capture pipeline (`apps/desktop/src/preview/**`) without weakening fail-closed secret protection:

1. **[P0] Thread browser bricking (`redaction_history_lost`)**: Visiting 5–12 commercial websites filled `DeliverySession` past `maxValues: 512 / maxForms: 4096` with non-credential cookies and refused even tab housekeeping (`list_tabs`, `select_tab`, `close_tab`, `status`, `emulate({ reset: true })`).
2. **[P1] Public-page over-redaction**: Common public preference/locale/currency/boolean/city/domain/short-number cookies entered `DeliverySession` masking and `waitInPage` witness checks, shredding public webpage text and falsely refusing public text waits.
3. **[P1] False `redaction_refused` on hidden empty password fields**: Logged-out public pages containing genuinely hidden (`display:none`, `visibility:hidden`, `0x0`, `opacity:0`, offscreen/clipped) AND strictly empty (`value === ""`) `#CustomerPassword` login forms triggered phantom redaction rects and `verification-mismatch` / `redaction_refused`.

## Baseline & Audit Evidence

- **Baseline**: `origin/goat2` @ `853902ddd3c` (2026-12-11, post-`#5249`).
- **Observed from reading code (`853902ddd3c`)**:
  - `apps/desktop/src/preview/automation/DeliverySession.ts`: enrolled every cookie into `session.cookies` and `valueChars` regardless of credential eligibility, with `DEFAULT_DELIVERY_LIMITS` capped at `maxValues: 512`, `maxForms: 4096`, `maxTotalValueChars: 262_144`.
  - `apps/desktop/src/preview/automation/AutomationActions.ts` & `AutomationPopupBridge.ts`: `listTabs`, direct-key `selectTab`, `tabStatus`, and popup summaries called `maskStrings`/`maskAndAdmitStrings` unconditionally, returning `redaction_history_lost` and blocking tab listing/closing once a session lost redaction history.
  - `apps/desktop/src/preview/automation/AutomationWitnessActions.ts`: `waitInPage` checked `args.text` against all raw `readCookies` values, causing public text waits (e.g. city names, currencies, short store IDs) to refuse.
  - `apps/desktop/src/preview/captureRedactionPage.ts`, `captureRedactionDecide.ts`, `RecordingRedaction.ts`: emitted redaction rects and marked pages sensitive for hidden empty password inputs, causing phantom `verification-mismatch` refusals when hidden drawers shifted or iframes lacked offset geometry.
- **RED-first regression evidence (observed on baseline `853902ddd3c`)**:
  - 8/8 new regression tests in `apps/desktop/src/preview/automation/LiveWebRedactionP0.test.ts` and `apps/desktop/src/preview/CaptureRedactionHiddenPassword.test.ts` failed on `853902ddd3c` before implementation.

## Decisions

1. **Zero ambient cookie eviction in `DeliverySession` (strict fail-closed)**:
   - Early drafts (`e31c61e91e8`, `0f46c3f812d`, `c2dc88fa764`) attempted ambient cookie eviction (rotated / closed-tab). Independent C-Gate reviews (Rounds 1–3) demonstrated that closing a browser tab or rotating a cookie does not revoke the browser cookie jar or guarantee the prior value will not be reflected elsewhere in the thread.
   - Final decision (`f1e3fcb4c48`): remove ambient eviction entirely. Multi-site commercial browsing stays within bounds via pre-enrollment filtering (`shouldRedactCookie`) plus 4× raised bounded limits (`maxValues: 2048`, `maxForms: 16_384`, `maxTotalValueChars: 1_048_576`, `maxHistoryTokens: 250_000`, `maxHistoryChars: 10_000_000`). If real eligible secrets genuinely exceed caps, `DeliverySession` fails closed (`redaction_history_lost`).
2. **Decoupled safe tab housekeeping under `redaction_history_lost`**:
   - `DeliverySession.isLost(recipient)` allows `listTabs`, direct-key `selectTab`, `tabStatus`, popup summaries, `close`, and `emulate({ reset: true })` to return `{ url: REDACTION_REPLACEMENT, title: "" }` with zero raw URL/title disclosure while `selectTab({ url })` and all page-content reads/observations/evaluations remain refused.
3. **Strict two-factor default-allow cookie eligibility (`cookieEligibility.ts`)**:
   - Iterated across C-Gate Rounds 1–10 (`e31c61e91e8` -> `e968bf06833`):
     - `filled: true`, JWTs, `@goat2/secret-redaction` matches, and `SECRET_COOKIE_NAME` cookies (`>= 3` chars) are always protected.
     - No cookie is excluded by name alone or by value shape alone. Any other cookie (`>= 3` chars) is protected by default unless BOTH its name matches `UI_PREFERENCE_COOKIE_NAME` AND its value matches an explicit finite public metadata grammar (`isFinitePublicMetadataValue` for `httpOnly: true`; `isPublicPreferenceValue` for `httpOnly: false`, including per-segment validation for structured `k=v` strings).
     - `expandRedactedCookies` extracts every non-public segment (`>= 3` chars) of an eligible structured `k=v` cookie so standalone segment appearances are masked, coverage-tracked, and `waitInPage` witness-guarded alongside the composite cookie.
4. **Hidden empty password field handling (`hiddenEmpty`)**:
   - `captureRedactionPage.ts` marks password inputs/textareas as `hiddenEmpty` ONLY when genuinely invisible (`display:none`, `visibility:hidden`, `opacity:0`, `0x0`, or offscreen/clipped) AND strictly empty (`value === ""`).
   - `captureRedactionDecide.ts` and `RecordingRedaction.ts` exclude `hiddenEmpty` fields from phantom redaction rects and public-page sensitivity while preserving full fail-closed redaction whenever a field is visible, non-empty, or becomes visible/filled mid-capture or mid-recording.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `goat2_fix-live-web-redaction-p0` | Live Web Browser Redaction P0/P1 lane | `apps/desktop/src/preview/**` + devlog | `e968bf06833` (code, C-Gate R10 APPROVE, 2026-12-11) |

## Verification Proofs

- **Independent C-Gate security review** (Codex `gpt-6.1-terra`, `reasoningEffort: high`, Rounds 1–10 on the same reviewer):
  - Rounds 1–9 caught and verified fixes for ambient eviction disclosure, eviction/historyComplete TOCTOU, short/low-entropy/slash/dot/lowercase/hyphenated/numeric/phrase/structured-segment cookie eligibility gaps, and clean-room test domains.
  - Round 10 verdict on `e968bf06833` vs `853902ddd3c`: **APPROVE** (0 P0, 0 P1; 36/36 targeted tests passed; `git diff --check` passed).
- **Observed on `e968bf06833`**:
  - `pnpm --filter @goat2/desktop typecheck` -> exit 0.
  - `node --test apps/desktop/src/preview/automation/DeliverySession.test.ts apps/desktop/src/preview/automation/LiveWebRedactionP0.test.ts apps/desktop/src/preview/CaptureRedactionHiddenPassword.test.ts` -> 36 passed, 0 failed, 0 skipped.
  - `node scripts/check-discipline.ts 853902ddd3c HEAD` -> `discipline: 0 finding(s)`.
- Full workspace checks (`node --test apps/desktop/src/preview/*.test.ts apps/desktop/src/preview/automation/*.test.ts apps/desktop/src/screen/*.test.ts`, `pnpm -r typecheck`, `pnpm check:ratchets`, `node scripts/check-discipline.ts origin/goat2 HEAD`) are run on the final PR head commit after adding this devlog and reported in the PR body and final lane report.
- **NOT RUN**: Live Electron browser / real commercial website E2E run; Rust workspace tests (no Rust files changed); GitHub Actions CI (runs after push).

## Open Gaps

- **Policy assumption (non-blocking residual noted in C-Gate R10)**: Two-factor exclusion of `UI_PREFERENCE_COOKIE_NAME` cookies with public-shaped values assumes sites do not store credentials that match public preference metadata (such as `"en-US"`, `"SAR"`, `"Chicago"`, or `"light"`) inside preference-named cookies. Any opaque token or non-public `k=v` segment under those names stays redacted fail-closed.
- **Follow-up**: Coordinator merges serially once fast CI is green on the exact PR head.
