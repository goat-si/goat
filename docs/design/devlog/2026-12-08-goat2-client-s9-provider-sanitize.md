# goat2-client slice 9: one provider entry sanitizer for web and phone

## Goal

Ninth `@goat2/client` slice (Axis 1: one copy of host/client logic for the web app and the phone). Lane
`REFACTOR-CLIENT-S9-MACHINE-METHODS`, base `origin/goat2` at `8a2bd3f997`. Held PRs #4474 (slice 7), #4471
(slice 8) and #4475 own other files; this slice touches none of them.

## Audit of the named candidates

| Candidate | Finding |
|---|---|
| `launcherOwner.ts` | already a re-export of `@goat2/client` cardSync (slice 6) |
| `folderPlacement.ts` | rules already in `@goat2/contracts-rs`; only the phone's v1 stand-in identity is left (phone only) |
| `machineIdentity.ts` | an Effect service of the phone session; the web has no counterpart |
| `fleetInterest.ts` / `fleetFeed.ts` | pure parts already in `@goat2/client` fleet/machineInterest; what is left is the phone's Effect and session glue |
| `gitPullCapability.ts`, `remotePanelCapability.ts`, web `*Capability.ts` | already thin over `createOwnedFlags` / `createClientWatch` |
| `botModelPolicy.ts` | already re-exports `@goat2/contracts-rs` |
| `browserOwners.ts` | the web twin lives inside `apps/web/src/host/client.ts` (held by #4474) |
| `remoteThreadIdentity.ts` | thread identity belongs to #4474 |

A scan of functions defined on both sides found the largest remaining duplicate: the provider entry sanitizer,
copied three times (about 300 lines each) in `apps/web/src/providers/sanitize.ts` (host feed),
`apps/web/src/v1/seam/goat2/providerPort.ts` (v1 seam) and
`packages/v1/client-runtime/src/goat2/providersConfig.ts` (phone), plus `safeHttpUrl`.

## Change

- `packages/goat2-client/src/providerSanitize.ts`: the field helpers (strings, cli, setup, auth, option
  descriptors, models, slash commands, skills, workspace snapshots), the instance id log label, the schema error
  field and the one dropped-fields warning. Pure; it returns the warning text and each caller logs it.
- `packages/goat2-client/src/safeHttpUrl.ts` (test moved with it); `apps/web/src/lib/safeHttpUrl.ts` re-exports it.
- The three callers keep their own entry-level rules (required-field checks, v1 schema decode, phone-only
  handoff/usage/rollback fields) and call the shared helpers.

## Drift found and settled

1. Links a client opens: the web kept `auth.action.url` and `setup.documentationUrl` only as safe http(s)
   links; the phone kept any non-blank string (`javascript:`, `file:`, credentials). The phone now uses
   `safeHttpUrl` like the web. Regression:
   `packages/v1/client-runtime/src/goat2/providersConfig.test.ts` "drops unsafe provider sign-in and documentation
   links on the phone like the web", failing on the old `providersConfig.ts`
   (`expected { elicitationId: 'e1', …(2) } to be undefined`) and passing after.
2. Warning text: the phone named wrong-typed optional booleans, lists and objects (`auth.canLogout`,
   `models.aliases`, `slashCommands.input`, ...) in its warning; the web dropped them silently. Values were the same;
   every client now names them (`packages/goat2-client/src/providerSanitize.test.ts`).

## Verification (2026-12-08)

- `@goat2/client`: `vitest run` 15 files, 95 tests passed; `tsc -p tsconfig.json` exit 0.
- `packages/v1/client-runtime`: `tsc --noEmit` exit 0; `vp test run` 5099 passed.
- `apps/web`: `pnpm run typecheck` (both configs) exit 0; `vitest run --project unit` 795 files, 5457 passed, 1 skipped.
- `apps/mobile`: `tsc --noEmit` exit 0; `vp test run --project unit --project react` 807 files, 7850 passed, 1 skipped.
- `pnpm run check:ratchets` exit 0; `node scripts/check-discipline.ts` see the PR.

NOT RUN: mobile simulator pass (no UI change), Playwright/browser projects, full CI (`scripts/ci-full.sh`).
