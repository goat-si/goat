# Part 9 integration (P9-Wire): offline revocation, Live Activity, Watch, fatigue and widget gate

## Goal

Connect the three Part 9 foundation slices (P9-1 transport #5284, P9-2 offline trust #5289, P9-3 native UX
#5281) to the running mobile app, so each built piece is reached from the app's send, reconnect, run and
foreground/background lifecycle, with no second subscription and nothing left running after teardown, and with
SchemaBinary still off unless both sides negotiate it.

## Baseline & Audit Evidence

- Baseline `origin/goat2` at `bb25a0a15b` (2026-12-12), which contains all three PRs.
- Observed (production importers, `rg` excluding tests): `notificationFatiguePolicy.ts` had none;
  `publishPenLiveActivitySnapshot`, `createWatchCompanionBridge` and `sharedWidgetPresenceGate.shouldPublish`
  had none; `wipeOnRevocationClose`/`wipeRevokedEnvironment` had none; `EncryptedOfflineStore.reinstate`
  had none. Only environment removal reached the offline wipe (`environment-owned-data-cleanup.ts`).
- Observed: `isGoatConnectPushEnabled()` returns `false` (`packages/goat2-client/src/shared/goatConnect.ts`),
  so the cloud Live Activity path never starts a card; the local bridge is the only writer.
- Observed: a plain 4401 is not proof of removal. `penPairing.ts` treats only `ERR_PEN_UNLISTED` as definite;
  a plain 4401 and `ERR_PEN_UNREGISTERED` also come while GOAT restarts or runs another channel.
- Observed: SchemaBinary stays off on shipped phones. `penSocket.ts` offers it only when the native module
  exports `offerSchemaBinary`/`sendSchemaBinary` (`transportNegotiation.ts` `schemaBinaryNative`), and the
  Swift and Kotlin goat-pen modules export neither; the host grant stays behind `GOAT2_SCHEMA_BINARY`.
- Observed: the goat-pen Swift/Kotlin modules do not expose the Go `OfflineOutbox`, and no host method accepts
  sealed uplink approvals or issues the uplink key grant (P9-2 devlog, Open Gaps 1 and 2).

## Decisions

- Revocation (P9-2 x Pen transport): `connection/offlineRevocation.ts` serializes per machine. A machine
  socket's definite "no longer listed" answer (`PenSocket` `onNotListed`, wired in `createMobilePenSocket`
  from the target's `environmentId`) and `penMachines.markRefused` fail the machine's offline data closed
  (`ws-4401` tombstone, active), once per refusal episode. A successful identity read
  (`completeMachineIdentity`, `putCompletedMachine`) calls `reinstate`, so a re-paired machine is not refused
  forever; the floor stays. Route edits (`setManualDirect`) are not an admission.
- Refusals are scoped to the phone key (review R1 P1): each machine remembers the key it last admitted, and a
  refusal for another key (a socket dialled with the key a re-pairing replaced, or an identity read that raced
  one) changes nothing.
- Offline outbox delivery is not wired: it needs the native outbox exports and a host method plus key grant
  (C4 host and contract work). No placeholder send was added.
- Live Activity and Watch (P9-3): `localAgentActivity.ts` (pure) builds the card from connected machines'
  thread rows; `localAgentActivityRuntime.ts` owns one source subscription per app session (starting again
  stops the previous), starts a card only for active work, ends it when nothing is left, obeys the
  `liveActivitiesEnabled` preference (off until preferences load), flushes on background and re-reads on
  foreground. The Watch gets a token per advertised approval; a reply is answered only when token, request,
  machine and thread all match an approval still open and routed to the person. A card an earlier run left is taken over at start; while the preference is still loading the card is left
  as it is (review R1 P2). Visible-state dedup keeps the
  Watch from getting a new context on every shell change. Started lazily from `useAgentNotificationNavigation`
  (the loader is module level so React Compiler still compiles the hook).
- Notification fatigue (P9-3): `foregroundNotificationBehavior` takes the policy as an optional argument (the
  app passes the shared one); only alerts that would show are counted. Repeats are hidden, coalesced or held
  alerts stay in the list without banner or sound, asks are never held back. Local GOAT Bot alerts are posted
  only when the policy delivers them; asks (question, approval, sign in) are needs_you by their kind (review R1 P1). Host quiet hours stay with each host (per machine), so the single
  `hostSettings` input is left unset and the quiet-hours escalation timer never runs.
- Widget gate (P9-3): not wired in JS. A first version published the usage widget only while placed and held the
  skipped snapshot in memory; review R1 showed a widget placed while the app is away stays empty until the app
  opens. A usage write is rare and cheap, so the JS gate was reverted; Android expiry alarms stay gated natively
  (`GoatWidgetExpiryModule`, P9-3).
- The empty Low Power Mode listener in `background-activity.ts` is left as is: consumers read the mode at
  publish time, no new Low Power Mode subscription was added, and its teardown is pinned by an existing test.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_p9-wire` | P9-Wire lane | this slice | see the PR head (2026-12-12) |

## Verification Proofs

- Red first, observed: each new test failed before its wiring (`offlineRevocation`, `localAgentActivity`,
  `localAgentActivityRuntime`: module missing; `penSocket.path`, `platform`,
  `penMachines`, `foregroundNotificationBehavior`, `notificationFatiguePolicy`:
  assertion failures), then passed.
- Observed: `pnpm test` in `apps/mobile`: 992 of 995 files pass. The three failing files were
  `reactCompilerCoverage` (a bailout this change caused, fixed, now 1866/1866) and `GoatBotComposer` plus
  `thread-settings-sheet-state`, which fail the same 16 tests on the baseline `bb25a0a15b`
  (`react-native` mock lacks `useWindowDimensions`).

NOT RUN: iOS Simulator Hermes build and Watch simulator; Android emulator; native Xcode/Gradle compile (no
native files changed).

## Review round 1 (2026-12-12)

Codex gpt-6.1-terra (high) on `57b84bff99`: CHANGES REQUIRED. P1 stale refusal after re-pairing: fixed by
key-scoped refusals (red first: the late-refusal test failed, passes now). P1 bot asks without a request id read
as replies and could be dropped: fixed by kind-based classification (red first). P2 widget placed while away
stays empty: JS gate reverted. P2 Live Activity not reconciled after restart: card adopted at start (red first).

## Review round 2 (2026-12-12)

Same reviewer, head `e1a05b8fad`: CHANGES REQUIRED. Accepted: kind-based bot asks, the widget gate revert and the
Live Activity reconcile. New P1: an identity read through key A that answered after a re-pairing to B was
credited to B's record and lifted B's revocation. P2: A's late refusal marked B refused. Fix: identity completion
and refusal carry the key the answer came through and are checked against the record inside the machine store's
serialized write; a stale success is discarded (`StalePenMachineAnswerError`, the read stays pending) and a stale
refusal writes nothing. Red first, observed: the pairing-level late-answer test failed on the round-2 code (old
`penMachines.ts`/`penPairing.ts` stashed) and passes now; the store-level stale-answer tests failed before too.
Per the two-round review rule, no third round ran; the fix is proven by these tests.

## Open Gaps

1. Offline outbox delivery: expose `OfflineOutbox` from the goat-pen Swift/Kotlin modules, add a host method
   that leases sealed approvals into `decide_approval` and the uplink key grant at pairing, then open the
   outbox on reconnect and deliver through it (C4: contracts, secrets).
2. SchemaBinary on phones: native `offerSchemaBinary`/`sendSchemaBinary` exports, then the host switch.
3. A JS widget presence gate needs a native placement signal or a persisted snapshot first.
4. Per-machine quiet hours on the phone, if wanted, need one fatigue policy per machine.
