# Automated External TestFlight Distribution (`scripts/mobile-testflight.ts`)

## Goal
Automate GOAT 2 external TestFlight distribution (`GOAT 2 Beta`) right after `scripts/mobile-testflight.ts` uploads an iOS build using pure Node (`node:crypto` ES256 JWT + `fetch`) against App Store Connect REST API v1, with clean fallback when no ASC API key is configured and a `--distribute-only` mode for already-uploaded builds.

## Baseline & Audit Evidence
- Baseline commit: fast-forwarded `95d7eba3ee1` -> `0fc24d50e77` -> `3676f7f336e` (`origin/goat2`, includes PR #4780 `3d1cbbc1fa7`), opened 2026-12-09.
- Observed baseline files:
  - `scripts/mobile-testflight.ts`: previously supported archive/export/upload/simulator builds with optional `ASC_KEY_PATH`/`ASC_KEY_ID`/`ASC_ISSUER_ID` for `xcodebuild` only; no external TestFlight API step.
  - `scripts/lib/public-config.ts`: `loadRepoEnv()` merges `.env` < `.env.local` < `process.env`.
  - `docs/operations/mobile-testflight-goat2.md`: documented Xcode account signing and env/repo `.env.local` ASC keys.
- Pre-build C4 A-Gate audit (`codex` / `gpt-6.1-terra`, `xhigh`, read-only on `95d7eba3ee1`) returned 6 P1 corrections, all incorporated in Phase B:
  1. Build lookup filters `filter[preReleaseVersion.platform]=IOS` plus `filter[preReleaseVersion.version]` (or explicit `filter[id]` via `--asc-build-id`), paginates, and fails closed if multiple builds match.
  2. Group membership reconciliation on 409 / ambiguous attach uses documented `GET /v1/builds?filter[id]=<buildId>&filter[betaGroups]=<groupId>&limit=1`.
  3. Enables `autoNotifyEnabled: true` on `buildBetaDetail` BEFORE attaching the build to an external group, and re-reads `buildBetaDetail` after mutations.
  4. Distinguishes `in_beta_testing` / `beta_approved` / `notified` / `in_review` / `submitted`, verifies `GET /v1/builds/{id}/betaAppReviewSubmission` before treating 409 on submission as idempotent, and fails closed on terminal or unknown states.
  5. Auto-retries transient 429/5xx/network errors strictly on `GET` requests only; never auto-retries `POST` or `PATCH` mutations (reconciles remote state or reports ambiguous outcomes cleanly).
  6. Enforces `redirect: "manual"` (rejects 3xx), validates every `links.next` against exact ASC origin/protocol/`/v1/`, allowlists JSON:API error fields, and sanitizes all errors/logs with zero raw response bodies or unsanitized `Error.cause`.
- C-Gate Rounds 1 & 2 (`codex` / `gpt-6.1-terra`, `xhigh`, `continueFrom`) identified 4 P1s + 2 P2s (all resolved):
  1. Required `shortVersion` or `ascBuildId` in `distributeBuildToExternalGroup`; failed closed on missing `.xcarchive` `CFBundleShortVersionString`; in `--distribute-only`, required explicit `--short-version <X.Y.Z>` or `--asc-build-id <id>` (never fabricating `"1.0.0"` or injecting a default version when `--asc-build-id` is passed).
  2. Removed pre-PATCH `wasAlreadyApprovedWithAutoNotifyOff` forced notification; decide `POST /v1/buildBetaNotifications` strictly from post-attachment refreshed `detail.autoNotifyEnabled`.
  3. Kept `AbortController` timer armed through `response.json()` / error body reads so stalled bodies abort within request timeout and mark mutation body timeouts as ambiguous.
  4. Re-checked terminal and unknown `externalBuildState` before every success path in `resolveObservedPostSubmission` and `handleBetaApproved`.
  5. Restricted HTTP 429 auto-retry strictly to `GET` (never `POST`/`PATCH`), and fast-forwarded branch base to `3676f7f336e` (`origin/goat2`).
- Reported live ASC API v1 edge case (coordinator, 2026-12-09): an external group with 0 individual testers and an open Public Link returns `externalBuildState: "BETA_APPROVED"` with `autoNotifyEnabled: true` rather than `"IN_BETA_TESTING"`. Handled cleanly by succeeding without redundant `buildBetaNotifications` when refreshed `autoNotifyEnabled` is `true`, and triggering `POST /v1/buildBetaNotifications` once when `false`.

## Decisions
- Zero new npm dependencies: pure Node `node:crypto` ES256 (`dsaEncoding: "ieee-p1363"`, `exp <= iat + 900s`, minted fresh on every request) and native `fetch` in `scripts/lib/asc-testflight.ts`.
- Env precedence: `process.env` > `.env.local` > `.env` > optional `ASC_ENV_FILE` or `~/.appstoreconnect/goat2.env`, importing only allowlisted `ASC_*` keys so user env files cannot perturb `expo prebuild`.
- Keep PR scope strictly `scripts/` + tests + `docs/` (no `.github/workflows/` or `apps/mobile/src/` changes).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
| --- | --- | --- | --- |
| `goat2_testflight_auto_external` | C4 TestFlight automation lane | `scripts/lib/asc-testflight{,.test}.ts`, `scripts/mobile-testflight{,.test}.ts`, `docs/operations/mobile-testflight-goat2.md`, devlog | Based on `3676f7f336e` (2026-12-09) |

## Verification Proofs
- Observed now on final tree (base `3676f7f336e`):
  - `node --test scripts/mobile-testflight.test.ts scripts/lib/asc-testflight.test.ts` -> exit 0 (42/42 passed).
  - Strict `tsc --noEmit` on `scripts/lib/asc-testflight{,.test}.ts` and `scripts/mobile-testflight{,.test}.ts` -> exit 0.
  - `pnpm -r typecheck` -> exit 0 across workspace packages.
  - `pnpm check:ratchets` -> exit 0 (all ratchets including `file-lines-over-1000` 9/9, `scripts/lib/**/*.test.ts`, `mcp-catalog-codegen`, and `audit-unwired-seams`).
  - `node scripts/mobile-testflight.ts --dry-run` and `--distribute-only --build-number 42 --asc-build-id build-abc --dry-run` -> exit 0, key flags `[REDACTED]`.
  - `node scripts/check-discipline.ts origin/goat2 HEAD` -> run after commit (0 findings).
- `NOT RUN:` live App Store Connect write/mutation against real builds (unit + mocked HTTP tests verify all API transitions; local `.env`/`.p8` secrets are never read in tests or logs).

## Open Gaps
- Awaiting coordinator squash-merge once PR fast CI turns green on the pushed head.
