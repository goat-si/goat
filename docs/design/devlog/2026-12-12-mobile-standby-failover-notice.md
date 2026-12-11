# 2026-12-12 Mobile: show the standby Hub while it serves the phone

Branch `mobile/w3a-094-standby-failover-notice`, based on `origin/goat2` `d640118ab9`.

## Problem

When the preferred Hub stops answering, `apps/mobile/src/connection/hubFailover.ts` moves the phone to a
standby Hub and moves it back once the preferred Hub has stayed healthy. The surfaces did not say so clearly:

- `OfflineHubRecoveryBanner` read "Hub (MacBook Pro) is offline · Connected via Mac Studio" and then advised
  "Switch to Mac Studio now", though the phone was already on it. It kept saying the Hub was offline after the
  Hub answered again and the phone was only waiting to move back.
- `EnvironmentConnectionNotice` (terminal, review sheet, file preview) never mentioned the standby: on the
  offline Hub's own screens it asked the person to reconnect the environment.
- The navbar pill (`WorkspaceConnectionTitle`) read "Connected via Mac Studio (MacBook Pro offline)" in every
  recovery state.

## Change

- `apps/mobile/src/features/home/workspace-connection-status.ts`: `standbyHubRecovery` derives the preferred
  Hub's recovery (`offline`, `checking` while it is dialed or probed through `failbackProbeId`, `back` once it
  is connected again). `hubFailoverStatusPresentation` carries it in `failover.recovery`, and
  `standbyHubRecoveryDetail` is the one sentence both notices use.
- Banner: title "Connected through standby Hub {standby}", detail per recovery state, a muted dot and a polite
  live region in place of the attention dot and alert role. The "Set {name} as Hub" action stays. The banner
  disappears when the phone moves back (unchanged rule in `evaluateMobileOfflineHubRecovery`).
- Notice: while a standby serves, adds "Connected through standby Hub {standby}". On the offline Hub's own
  screen the detail becomes "The {resource} will load when {machine} is back."; on any other machine it adds
  the Hub's recovery sentence. The phone-offline and unsupported notices are unchanged.
- Pill: "Standby Hub {via} · {hub} offline", "· checking {hub}", "· {hub} is back".
- Catalogs: 9 new strings in all 9 locales; 3 strings no screen uses any more were removed.

## Proof

RED on `origin/goat2` code with the new tests (8 failed, 30 passed):

```
pnpm --filter @goat/mobile exec vp test run src/features/connection/OfflineHubRecoveryBanner.test.tsx \
  src/features/connection/EnvironmentConnectionNotice.test.tsx src/connection/hubFailover.test.ts \
  src/features/home/workspace-connection-status.test.ts
Received: "Hub (MacBook Pro) is offline · Connected via Mac StudioSwitch to Mac Studio now or promote it as your primary Hub.Set Mac Studio as Hub"
Received: "MacBook Pro is unavailableReconnect the environment to load the review.Retry now"
Expected: "Standby Hub Mac Studio" / Received: "Connected via Mac Studio"
```

GREEN: the same files plus `src/i18n/catalogs.test.ts` and `src/i18n/localeCatalogs.test.ts`: 6 files, 49 tests
passed. `pnpm --filter @goat/mobile typecheck`, `pnpm check:ratchets`, `pnpm check:i18n` and
`node scripts/check-discipline.ts origin/goat2 HEAD` pass.

NOT RUN: iOS Simulator boot and screenshot of the banner, pill and notice (visible UI change; the lead's batch
captures it).
NOT RUN: Android emulator.
NOT RUN: a live failover between two paired hosts.
