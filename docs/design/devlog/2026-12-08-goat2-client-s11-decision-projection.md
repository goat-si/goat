# goat2-client slice 11: one inbox decision projection for web and phone

## Goal

Lane S11 (`goat2_client_s11_decision_projection`), base `origin/goat2` at `025fedd378`. Started as the S10 audit; the
coordinator moved S10 (composer context field rules, PR wire normalizers, approval kind clamp) to another lane, so this
branch keeps only the part S10 does not cover: the pure field rules of projecting a host `DecisionItem` into v1's
decision shape.

## Audit

A scan of function names defined in both `packages/v1/client-runtime/src/goat2/` and the web (`apps/web/src/host`,
`apps/web/src/v1/seam/goat2`, `lib`, `providers`) and not yet in `@goat2/client` found:

| Duplicate | Web | Phone | Disposition |
|---|---|---|---|
| question sanitizer | `inbox/feed.ts` `sanitizeHostQuestion` | `decisionMethod.ts` `sanitizeQuestion` | **this slice** |
| decision option sanitizer, common fields | `inbox/feed.ts` `projectHostDecisionItem` | `decisionMethod.ts` `projectGoat2DecisionItem` | **this slice** |
| `clampApprovalKind` | `inbox/feed.ts` | `decisionMethod.ts` | S10 (left untouched here) |
| `stripControlChars`, `truncateCodePoints`, context label/field rules | `composer/composerContextRecords.ts` | `commandMethod.ts` | S10 |
| `hasUnsafeScheme`, `resolveSafe*Path`, `projectGoat2Thread` | `timeline/` | `mediaMethods.ts`, `threadProjection.ts` | timeline is owned by another lane; not touched |

Clerk / GOAT 1 HTTP pairing: none left in `packages/goat2-client`, `packages/v1/client-runtime/src/goat2` or
`apps/web/src`. Web `auth/` is GOAT 2's own cloud account (`/api/account/*`), `phone_pairing` frames are the live
GOAT 2 phone flow, and Clerk code lives only in `packages/v1/*` relay/authorization, which `apps/mobile`'s cloud relay
still imports (`apps/mobile/src/features/cloud/`). Nothing removed.

Exports with no reference anywhere outside their own definition (web, mobile, desktop, packages, tests), none of them
Clerk or pairing code, left for the owner to decide: `shellProjection.ts` `skippedShellCardCount`, `deviceMethods.ts`
`getGoat2DeviceHttpContext`, `threadProjection.ts` `Goat2ToolOutputKind`, `providersConfig.ts`
`subscribeGoat2ProviderStatuses`, `botMethods.ts` `applyGoat2BotsSnapshot`, `botModelPolicyMethods.ts`
`goat2ReplyOverrideAttempt`, `prMethods.ts` `subscribeGoat2PullRequest`.

## Change

- `packages/goat2-client/src/decisionProjection.ts`: `sanitizeDecisionOptions`, `sanitizeUserInputQuestion`,
  `decisionItemCommonFields` (title, context, recommended, requiredProfile, expiresAt, answer, answeredBy(+Label),
  timestamps, humanRequired, escalation).
- Web `inbox/feed.ts` and phone `decisionMethod.ts` call them. Each keeps its own `from` addressing, `status`,
  `source`, `routedTo` default, pending approval and the phone's option rewrites (sign-in, Computer Use, single call).

## Behavior

No change. The two question copies read the same once expanded (header and text fall back to each other, then to
"Question"); the only difference was `multiSelect`: the web always sets a boolean (missing reads as `false`), the
phone carries it only when the host sent one. The shared helper keeps the phone shape and the web wraps it with
`multiSelect: question.multiSelect === true`. A throwaway fuzz test (not committed) ran the removed copies verbatim
from `origin/goat2` against the shared helpers on 20,000 random inputs (control characters, surrogates, blank and
wrong-typed fields): identical output for questions (both shapes) and options.

One exception on malformed data, found by the Terra review: a `null` entry in `item.options` used to throw (the phone
caught it and skipped the whole decision; the web feed threw). The shared sanitizer skips only that option. The host
contract and GOAT 1's schema never send a null option, and skipping it is the safer reading, so it stays.

## Review

Codex `gpt-6.1-terra` xhigh on `47338199e3`: APPROVE. P2 the null-option case above (recorded, kept). P3 no
caller-level test of absent/false `multiSelect` and optional-key parity (covered by the helper tests and the existing
`feed.test.ts` / `decisionMethod*.test.ts`; not added).

## Verification (2026-12-08)

On `47338199e3` (code unchanged after it; this entry is docs only):

- `@goat2/client`: `tsc -p tsconfig.json` exit 0; `vitest run` 25 files, 184 tests passed.
- `packages/v1/client-runtime`: `tsc --noEmit` exit 0; `vp test run` 5146 passed.
- `apps/web`: `pnpm run typecheck` exit 0; `vitest run --project unit src/v1/seam/goat2/inbox src/v1/seam/state src/inbox`
  22 files, 125 passed.
- `apps/mobile`: `tsc --noEmit` exit 0.
- `python3 scripts/v1-lift.py --check` 0 problems; `pnpm check:ratchets` pass; `node scripts/check-discipline.ts
  origin/goat2 HEAD` 0 findings.

NOT RUN: full `apps/web` unit suite, Playwright/browser projects, mobile simulator (no `apps/mobile` file changed),
full CI (`scripts/ci-full.sh`).
