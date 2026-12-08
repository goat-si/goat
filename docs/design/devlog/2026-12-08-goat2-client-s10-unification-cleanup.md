# goat2-client slice 10: composer context, pull request wire and approval kind rules shared; legacy audit

## Goal

Tenth and last `@goat2/client` slice (Axis 1: one copy of host/client logic for the web app and the phone), plus
the cleanup of dead legacy Clerk / GOAT 1 HTTP pairing code in `packages/goat2-client`,
`packages/v1/client-runtime/src/goat2/` and `apps/web/src`. Lane `goat2_client_s10_unification_cleanup`, base
`origin/goat2` at `025fedd378`. No `apps/mobile/` file changes (lanes 1 and 2 own it); no edits to
`apps/web/src/v1/seam/components/files/useDirectoryEntries.ts` or `apps/web/src/v1/seam/goat2/timeline/`.

## Audit

A scan of function names defined both in `packages/v1/client-runtime/src/goat2/` and in `apps/web/src` (lifted
GOAT 1 files excluded), then a body comparison, left these duplicates:

| Duplicate | Web | Phone | Outcome |
|---|---|---|---|
| Composer context field rules (limits, control strip, code point cut, label and field sanitizers) | `v1/seam/goat2/composer/composerContextRecords.ts` | `goat2/commandMethod.ts` | moved: `composerContext.ts` |
| PR wire normalizers (state, mergeability, review decision, checks state, check status) and the read-only capability / permission set | `v1/seam/state/pullRequests.ts` | `goat2/prMethods.ts` (two summary mappers) | moved: `pullRequestWire.ts` |
| Approval kind clamp, `trimNonEmpty` | `v1/seam/goat2/inbox/feed.ts` | `goat2/decisionMethod.ts`, `goat2/usageMethods.ts` | moved: `approvalKind.ts`; `trimNonEmpty` already in `providerSanitize.ts` (slice 9) |
| Media path safety (`resolveSafeWorkspaceRelativePath`, ...) | `v1/seam/goat2/timeline/assetUrl.ts` | `goat2/mediaMethods.ts` | left: the web side is in `timeline/` (owned by cc-03); follow-up |
| `projectGoat2Thread` | `v1/seam/goat2/timeline/projectThread.ts` | `goat2/threadProjection.ts` | left: `timeline/`; follow-up |
| Browser tab owners | per-thread maps in the `HostClient` class (`host/client/threads.ts`, `frames.ts`) | reducer over an Effect stream (`goat2/browserOwners.ts`) | left: different state shapes; a shared reducer needs the web client reworked around it |
| PR summary/detail mapping beyond the normalizers | provider kind from the source control registry by url/host, `observedAt`, merged/closed times from state | provider kind by `gitlab` in the host name, schema decode, no merged/closed times | left per client; listed as drift below |

Legacy Clerk / GOAT 1 HTTP pairing: `packages/goat2-client`, `packages/v1/client-runtime/src/goat2/` and the live web
code have none. The Clerk references in `packages/v1/client-runtime/src/relay/*` and `authorization/*` are GOAT 1
modules that `apps/mobile` imports at runtime (`ManagedRelay`, `managedRelaySessionAtom`, `TokenStore`,
`RemoteEnvironmentAuthorization`; for example `apps/mobile/src/features/cloud/cloudAccountService.ts`,
`apps/mobile/src/connection/platform.ts`), so they are live and stay. The `/api/device/*` routes in
`apps/web/src/v1/seam/state/device.ts` (ADB pairing) are live device-hub routes, not GOAT 1 pairing. A scan for web
modules nothing imports found only test setup files and Vite alias targets. Nothing was removed.

## Change

- `packages/goat2-client/src/composerContext.ts`, `pullRequestWire.ts`, `approvalKind.ts`, exported from `index.ts`,
  each with a unit test.
- Web: `composerContextRecords.ts`, `state/pullRequests.ts` and `inbox/feed.ts` call the shared helpers;
  `composerContextRecords.ts` still exports `MAX_COMPOSER_CONTEXT_RECORDS`, `MAX_CONTEXT_ID_CHARS`,
  `MAX_CONTEXT_LABEL_CHARS` and `MAX_CONTEXT_FIELD_CHARS` (re-exports) for its importers.
- Phone: `commandMethod.ts`, `prMethods.ts`, `decisionMethod.ts` and `usageMethods.ts` call the shared helpers.
  No export of `packages/v1/client-runtime` changed, so `apps/mobile` needs no import change.

## Drift found and settled

1. Unknown PR check status: the web read it as `neutral`, the phone as `pending`. The host already maps forge states
   into the known set (unfinished runs arrive as `pending`), so an unknown value is one a newer host added. Both now read `neutral`, as GOAT 1's GitHub mapper does for a conclusion it does not know
   (`packages/v1/source-control-github/src/server/gitHubPullRequestJson.ts`). Regression:
   `packages/v1/client-runtime/src/goat2/prMethods.refresh.test.ts` "reads a check status it does not know as neutral
   on the phone like the web", failing on the old `prMethods.ts`
   (`expected [ [ 'ci', 'pending' ], …(1) ] to deeply equal [ [ 'ci', 'neutral' ], …(1) ]`) and passing after.

## Drift left (follow-ups)

- PR mapping beyond the normalizers (table above): phone provider kind by host substring against the web's source
  control registry; phone `mergedAt`/`closedAt` always null; phone drops a check's `placeholder`; `projectTitle` is
  the folder name on the phone and the repository on the web. Settling these changes what the phone shows and
  belongs with the mobile lanes.
- Media path safety and thread projection: share once `apps/web/src/v1/seam/goat2/timeline/` is free.
- Mobile import follow-ups: none needed for this slice.

## Verification (2026-12-08)

See the PR body for the commands and results on the final head.
