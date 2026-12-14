# Keeping an open conversation usable across a reconnect

## Plan and audit

Base `goat2` at `75f3f896917`, branch `goat2_roam1214_chats`. Scope is the mobile client.
#6017 (`973a4c68509`) retains profiles and #6018 (`f9f9aaaad90`) retains cached rows and work.
Neither changes the editor's destination check or the dispatch completion race.
GOAT 1 at `916b5ccc1b2` tied editability to send permission in
`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:907` and returned early on access
loss in `apps/mobile/src/state/threadOutboxDelivery.ts:377,418,593`.

1. At `apps/mobile/src/features/goat-bot/GoatBotComposerPane.tsx:216`, allow local edits
   during reconnect only for an unchanged confirmed draft destination or the existing cold-start case.
   Keep send gated. Scope chat selection and late tab actions by computer and bot.
2. At `apps/mobile/src/features/threads/ThreadDetailScreen.tsx:288,1874`, avoid adding and
   removing a measured composer row during short warm retries. Keep cold and settled offline states.
3. Session grants reset when the transport disappears (`packages/client-runtime/src/state/session.ts:309`).
   In `apps/mobile/src/state/threadOutboxDelivery.ts:385,437,614` park unknown start-turn
   results before deferring on lost scope. Exercise normal sends, creation and compaction.
4. No wire, storage format, retry service or default changes. Verify with mounted React
   tests, outbox delivery tests, mobile typecheck, changed-file lint and ratchets.
   Integration owns device checks, network changes and measurements.

## Red evidence on the base

Observed with `pnpm --dir apps/mobile exec vp test run --maxWorkers=2` and targeted filters.
Ten new cases failed before production edits.

- A mounted bot editor became read-only. A late tab open selected the other host's
  same-named tab. The session read the older saved thread instead of the confirmed one.
  An old submit callback still accepted input after the connection dropped.
- The mounted thread inserted a status inset immediately during a warm retry.
  `ThreadDetailScreen.tsx:1037` measures the overlay, changing feed coverage.
- Returning grants reopened dispatch for an unacknowledged existing turn, creation
  and automatic compaction. Check and Discard cleared the uncertain state before
  removal succeeded. Keep the guard until removal completes.

## Audit amendments

At `a2e6533e3c1` a combined filtered run reported **19 failed**, one existing control
passed and 186 were filtered out. The extra failures cover late tab completion after a
newer pick, a recycled question action, missing refusal states, an interrupted dispatch
and entering the offline queue after refusal. Creation also omitted
`resendAfterSocketLoss: false`, enabling a second retry layer
(`packages/client-runtime/src/operations/commands.ts:649,697` at base).

- The reviewer's suggested retention of revoked chat data conflicts with revocation.
  Keep the purge and replace indefinite loading with the refusal reason. In a thread,
  forward typed authentication and permission failures to the existing error control
  immediately, without enabling offline queuing.
- The in-flight thread slot is held through settlement
  (`apps/mobile/src/state/threadOutboxDelivery.ts:183,747`). After it releases,
  the result must already be parked. Treat an interrupted turn as unconfirmed,
  including the case where no tagged wire error has arrived yet.
- Bot persistence already marks the attempt before ingest
  (`packages/client-runtime/src/goatBot/sendQueue.ts:294-302`). The new guard belongs
  before queue submission. Normal shell-backed thread selection wins before hydration
  (`apps/mobile/src/features/threads/ThreadRouteScreen.tsx:296-317`). Do not infer
  access to a missing shell and absent detail from an old view.

## Implementation and evidence

- `fc79b8be1f8` passes 575 tests across 62 files. Two additional mounted
  `thread-route-fallback.test.tsx` cases had failed with two enqueues for two
  presses in one render. The hydrating composer now moves submitted text out of
  the draft before handoff and merges it back if storage fails. Later typing survives.
- At `fc79b8be1f8` two more cases failed. A double action submitted the same bot draft
  twice and a still-connected but refused device could send. `b4353470cdf` consumes
  an accepted editor revision once and immediately removes send eligibility and
  history on refusal. Re-entering the same text deliberately is a new revision.
- At `b4353470cdf`, under `apps/mobile/src/`, the history fallback
  (`features/goat-bot/useMobileGoatBotSession.ts:788-796`) requires the same saved
  reference and Home. Dispatch separately requires a current owner at lines 1073-1092.
  The editor at `features/goat-bot/GoatBotComposerPane.tsx:223-226` permits continued
  local edits for matching history. Explicit refusal resets the editor.
- `features/threads/ThreadDetailScreen.tsx:280-306` uses the existing five-second
  threshold for the warm retry inset. The header can still show a retry. A connected
  screen that recovers within one second inserts zero measured notice rows. A retry
  that lasts five seconds shows the notice even when its retry phase changes.
  Cold and settled offline cases show it immediately. This avoids starting the
  snapshot age refresh and minute interval during a short drop.
- `state/threadOutboxDelivery.ts:384-389,436-440,589-620` disables nested retries
  and parks ambiguous attempts before dispatch can resume. The three dispatch
  paths and an interrupt test each observe one invocation and no dispatch slot after
  regrant. `state/threadOutboxUncertain.ts:201-216` keeps the block until successful
  removal. This uses the existing in-process uncertainty state. A process death and
  cold outbox recovery are outside this reconnect proof.

## Checks

Observed at `b4353470cdf`, from `apps/mobile`, 67 files and 621 tests passed, zero failures
or skips in 82.42 s. React tests use the repository's native component doubles. The scroll
assertions cover component identity, a DOM offset, selection and absence of forced scrolling.

```sh
pnpm exec vp test run --maxWorkers=2 GoatBotScreen. GoatBotRouteScreen. useMobileBotRoster. useMobileGoatBotSession. MobileBotChatSwitcher.test mobileGoatBotEnsure.test ThreadRouteScreen.resolved-creation ThreadDetailScreen. thread-route-hydration threadOutbox thread-outbox. remote-environment-projections.test use-thread-composer-state. useOfflineSnapshotAge.idle PendingMessageWaitReason thread-route-fallback.test useKeptPerComputer mobileGoatBotEnvironment useMobileGoatBotHomeMode GoatBotComposer.test ThreadScreenHost.test
pnpm typecheck
```

Mobile typecheck, root changed-file Oxlint and `git diff --check 75f3f896917 HEAD` exited 0.
`node scripts/check-discipline.ts 75f3f896917 HEAD` found zero issues.
Root `pnpm check:ratchets` passed. Independent Grok C review of the change from
`75f3f896917` through `b4353470cdf` reported no P0 or P1 findings. It was source-only.
Root `pnpm check:i18n` on `fc79b8be1f8` checked web catalogs only.

NOT RUN: Real Wi-Fi and cellular handoff, network latency, power measurement, native scrolling,
Release Hermes, simulator, screenshots, full mobile suite and CI. Device and transport
verification belong to integration. No PR, merge or release in this lane.

## 2026-12-15 · Temporary refusal and re-admission

Base `3cf94598073cc07016ba954348d0472d552aa6f1`. The previous editor key at
`apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:1159` discarded the draft.
The member route drops the screen at `GoatBotRouteScreen.tsx:151`. Mounted
tests on both paths failed before the fix, with seven negative controls passing.
The old blank-on-denial assertion did not cover returning to the conversation.

The distinction is documented at `apps/mobile/src/connection/offlineRevocation.ts:4-11`.
A plain 4401 does not prove removal. `penSocket.ts:668-671` forwards an explicit
not-listed answer to `platform.ts:125`. The display cache still clears on every
refusal (`apps/mobile/src/installDisplayCache.ts:145`). The independent audit
identified a second retirement while already refused as a necessary separate event.
Keep only local edits and local file leases on one mounted route, verify both live
pairing fingerprints and conversation ownership, and invalidate before asynchronous
revocation work. Do not retain a member profile or server authorization.

### Fix and verification

The focused branch `goat2_roam1214_draftfix` starts at `3cf94598073`. The failing
tests are at `25f57be3c0d`. At `e6938ff380b`, the mounted route owns one local
draft. `apps/mobile/src/features/goat-bot/GoatBotComposerPane.tsx:244-269` waits for
fresh send eligibility and the same confirmed destination, bot, task and tab.
`useBotDraftRecovery.ts:10-20,95-115` requires one matching live account and
pairing fingerprint from the installed resolver. An unavailable proof drops the copy.
The snapshot holds typed text and local files only, never an upload handle.
The route's cleanup releases file leases. No draft is written to storage.

A later key or account change can leave the refusal flag true. The separate
retirement events in `keptPerComputerStore.ts:102,239` and
`useKeptPerComputer.ts:124,133` cover that case. The production socket hook notifies
the route before the asynchronous wipe in `apps/mobile/src/connection/offlineRevocation.ts:68-72`.
The platform test uses the actual socket and refusal path with a fake native dial
and a delayed storage endpoint. Re-admission cannot race that wipe to recover old files.

Observed at `e6938ff380b` from `apps/mobile`:

```sh
pnpm exec vp test run --maxWorkers=2 GoatBotRouteScreen. GoatBotScreen. useGoatBotDraftAttachments GoatBotComposer.test useMobileGoatBotSession.offline useMobileBotRoster. keptSummaryPersistence.test useKeptPerComputer. keptPerComputerStore. installDisplayCache.test pairedDisplayCache.test offlineRevocation.test revocation-wipe.test environment-owned-data-cleanup.test connection/platform.test
pnpm exec vp test run --maxWorkers=2 reactCompilerCoverage.test -t 'compiles src/(connection/offlineRevocation|installDisplayCache|persistence/pairedDisplayCache|features/goat-bot/(GoatBotComposerPane|GoatBotRouteScreen|GoatBotScreen|keptPerComputerStore|useBotDraftRecovery|useGoatBotDraftAttachments|useKeptPerComputer))\.tsx?$'
pnpm typecheck
```

The focused suite passed 455 tests in 42 files with no skips. A second run of
`pnpm exec vp test run --maxWorkers=2 composerAttachmentFiles.test penPairing.test penMachines.test cloudAccountService.test penTransportBridge.test GoatBotComposerAttachments.test`
passed another 67 tests in six files. The release compiler
passed all 10 changed production files, excluding 2,026 unrelated cases by name.
Mobile typecheck, changed-file Oxlint, the OXC compiler audit (zero bailouts),
`python3 scripts/check-frontend-layers.py` (zero new violations), diff check and
`node scripts/check-discipline.ts 3cf94598073 HEAD` passed.

NOT RUN: simulator, device, actual Keychain, full workspace suites, CI or release.
