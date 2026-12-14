# Mobile bot roster during startup and reconnect

On 2026-12-14 the clean base was `385c147beca4e205ea30b9072452d591817016fb`.
Inferred from that revision under `apps/mobile/src/features/goat-bot/`, the disabled read in
`useMobileBotRoster.ts:26-37` missed both the in-memory fallback in `useKeptPerComputer.ts:215-218`
and the scoped projection. The offline reader in `useOfflineBotSummary.ts:49-65` stopped displaying
it on connect. The shared `packages/client-runtime/src/goatBot/botRoster.ts:39-47` correctly
honors false. Mobile conflated unknown and false.

## Decisions and audit

- Restore only for the selected computer through the existing scoped SQLite store. The hot shell's
  pinned IDs are preferences. They cannot prove the active pairing or replace the complete roster.
  Keep the five-field projection. `keptPerComputerStore.test.ts:72-101` excludes private thread
  IDs and purpose. The tab can show a fallback subtitle and count matching ask metadata. Chat,
  management, thread previews, chat tabs and send eligibility still require full profiles.
- Retain saved and hand-picked Home precedence. Only the roster may fall back to a sole pairing
  while config loads. The independent plan audit found two risks. Bind a projected tap and its
  conversation prefetch to the original computer and reject mismatched prepared routes. The
  second plan audit accepted both corrections.
- Sign-out and temporary detach both clear the account atom. The cloud service owns the durable
  sign-out purge. Preserve the existing refusal, lease and catalog fences. Never cache question
  text in the offline projection.

## Observed evidence

- At test commit `789e094857` with unchanged product code, `pnpm --filter @goat/mobile test
  --maxWorkers=6 useMobileBotRoster.hydration BotsTabScreen prepare-conversation` failed 13 cases
  and passed 36. The two member lists were empty, a projected row threw on purpose and the
  conversation lookup selected another computer.
- At `f6d43d28a2275163d1d347144ae71530b7c12023`, the same command with
  `useMobileBotRoster.test useKeptPerComputer keptSummaryPersistence keptPerComputerStore
  MobileNeedsYouStrip MobileBotRoster cloudAccountService` passed 190 tests across 14 files.
  `pnpm --filter @goat/mobile typecheck` exited 0 and
  `node scripts/check-discipline.ts 385c147bec HEAD` reported zero findings.
- NOT RUN: Release Hermes simulator and screenshot upload. The coordinator owns verification on
  the final PR head before merge. No merge or CI labels in this lane.

## Review corrections

At `36fdcc76ed` the wider suite exposed two compatibility cases. Settings expects an enabled,
idled query to load again. A legacy server without profiles can admit a main-chat preview again
on reconnect. At `b7c4f19b2c` explicit disabled reads and a separate summary restart guard passed
the expanded mobile suite including Settings, previews, i18n, render isolation and compiler coverage
(3,600 tests in 178 files).

The first Astra review also found that Pen uses null HTTP authorization
(`packages/client-runtime/src/connection/driver.ts:338-345` on the base) and that a transient
missing route could overwrite the retained pairing. Both reproduced before the fix with
`pnpm --filter @goat/mobile test --maxWorkers=6 keptSummaryPersistence useMobileBotRoster.hydration`
(2 failed, 26 passed). At `c6ebdc1981` Pen verifies a listed, matching machine and its current
keychain item before saving or reading a summary. Only digests reach the cache key. A retained
answer keeps its original route through a gap. The same command plus `src/startupModuleGraph
src/connection/penMachines src/connection/penPairing` passed 118 tests in 6 files, including
the SQLite relaunch, connected render before config, key rotation, refusal and removal.

## Same-account reconnect and Pen account changes

At `abe269fa7a`, Grok identified a sticky restart after transient relay detach. Two new checks
reproduced it with disk and warm profiles. Three more reproduced an independent sign-out path
for account-approved Pen machines before catalog removal. The persistence and hydration tests
failed five cases and passed 28 before correction.

At `021cacbe0bed0831f756bea0e06ac746e26642fe`, keep the last non-null relay identity for
comparison on reattach and clear both reads when the account changes. The app wires its separate
Pen account subscription into the cache installer. Only machines using that account's phone
key are refused on sign-out, replacement or individual revocation. A direct feature import
would have created a frontend cycle. Wiring through the app keeps the layers intact.
Observed 306 passing tests in 23 files (focused command above plus Settings, preview, startup
graph, mobile cloud session, Pen machines, splash and cloud provider), mobile typecheck exit 0,
and zero new frontend layer violations.

## Pairing invalidation while mounted

Grok cleared the detach finding on `fb9be3a552`. Further review found an alternate Pen route
behind a preferred LAN route and live state surviving a write under the same key name. Five
additional persistence tests failed before the fix. At `d24c5191de2f252fa40e9d66e449cfa50d100ef9`
the installer follows the same routes as the scope resolver. Successful writes and deletions of
the corresponding keychain item invalidate the roster without passing the secret to a listener.
Refused, removed or replaced machine records also invalidate the lease, memory and disk. Observed
`pnpm --filter @goat/mobile test --maxWorkers=6 keptSummaryPersistence useMobileBotRoster.hydration
src/connection/penMachines src/connection/penPairing src/persistence/secureStoreImporters`
pass 80 tests across six files.
