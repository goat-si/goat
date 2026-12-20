# Android A02 Bots parity

Base `f429040a453909b996d8d9fc4e63e12c0d963fbd`; RN reference `262794c8b540`.

- `BotsNewBotSheet.kt` renders face choices in the selected accent and places the model picker under More, after Purpose, matching `MobileBotProfileSheet.tsx:420-435,575-604`.
- `BotsNewBotOptions.kt` keeps accent controls disabled during avatar work and exposes the model picker only when the target reports model support. Existing preview creation carries color, image, crop and model through `BotCreationProfile`; the published `GoatBotRosterClient` interface is unchanged.
- `BotsTabState.kt` routes main and member taps to GoatBot and retains the origin/readability guards for creation (`BotsTabScreen.tsx:495-510,650-668`). `WorkspaceDestinations.kt` registers GoatBot. No `launchBotQuickPrompt` call remains in Android main sources.
- The first focused Gradle run at the base ran 10 tests with one initialization failure: `BotsTabStateTest` selected target SDK 36, beyond Robolectric 4.14.1's maximum 35. The suite now explicitly selects SDK 35. On code commit `5f1e991c78a9dc72f40451e8e689b2792bb826ec`, `with-gradle-lock.sh b1-a02 :app:testPreviewDebugUnitTest --tests '*BotsNewBotCapabilitiesTest' --tests '*PreviewBotCreationTest' --tests '*BotsTabStateTest'` succeeded: 25 tests, 0 failures, 0 skipped (6, 3 and 16 respectively). Other lanes had uncommitted workspace/fleet edits in the shared checkout during this run; it was not an isolated clean-head check.
- Live/cutover remain integration dependencies: neither `LiveGoatCoreClient` nor `CutoverGatedGoatCoreClient` implements `GoatBotRosterClient` on this base. A live adapter must supply roster, permission and creation calls (`useMobileBotManage.ts:35-40,66-78,90-105`), model/config and provider options (`MobileNewBotModel.tsx:151-158,174-203,266-419`), color capability (`useMobileGoatBotMemberModel.ts:39-46`), and media upload, generation, preview/adoption and asset reads (`useMobileBotAvatarActions.ts:88-111,119-170,207-209`). The current interface's model ID alone does not represent RN provider selections and options, and its single generate call does not represent preview/adoption separately; coordinate compatibility with the live roster lane rather than changing the published interface here.
- QA scenarios for the integration owner: tap main, session member and retained member with and without roster failure; create on the same and another computer, then leave the tab or take the target offline before the reply; verify disabled creation and capability-gated controls on older/offline hosts; select accent and face, generate/apply/discard, upload and change crop, choose inherited and explicit model, and confirm the created roster avatar and session model after refresh.
- NOT RUN: emulator, screenshots, full Gradle, CI, and live paired-host checks (outside the delegated QA scope).

## B1 shared selection

A02 starts at `f429040a45`, with the Android base `e04c94bd3f`. RN `262794c8b540` uses the
same fleet state in `apps/mobile/src/features/workspace/BotsTabScreen.tsx:405`,
`InboxTabScreen.tsx:423`, `LibraryTabScreen.tsx:123,193` and
`apps/mobile/src/features/home/ThreadListFilters.tsx:315`. Create it before the shell
constructs any tab models. An enclosing workspace can supply a store, including a selection
of All machines. The shared pill supports the compact scrollable filter row as well as the header.

The regression `WorkspaceFleetScopeTest` failed on the previous provider with a null
selection instead of the injected office machine. The new provider passed the same test.
Robolectric 4.14 needs a supported SDK for the persistence suite, now explicitly 35.
Focused `:app:testPreviewDebugUnitTest` for WorkspaceFleetScope, FleetSelectionStore,
FleetPillModel, FleetListModel, BotsTabState, BotsNewBotCapabilities and PreviewBotCreation
on the updated sources after `38be4fc1cf` ran 38 tests with no failures, errors or skips.
The roster API in `core/BotRosterModels.kt` is unchanged from the early A02 handoff.
NOT RUN: full suites, contact sheets, emulator, CI, live client and landing. Central integration owns QA.
