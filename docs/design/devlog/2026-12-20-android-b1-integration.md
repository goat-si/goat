# Android B1 integration manifest and visual QA checklist

## Release boundary

Preparation only, 2026-12-20. The local branch `goat2_b1_android_integration` starts at
`origin/goat2_native_android_stage_13` (`c2a7bce15f31d1d13083cea62d2a7b60bff8bb53`).
The first-parent chain from Android trunk `e04c94bd3fba9434e4764b8c8a706d59eecf4170`
contains #6773 (`ee114da95c93`, second parent `12ea7d70b18e`) and #6790
(`c2a7bce15f31`, second parent `1f49e7b4c188`). Keep restoration and per-machine dialing together.

The coordinator replaced the stage landing queue with one integrated review. No individual
builds, device sessions, CI, PRs, pushes or trunk moves during prep. Freeze the input list on
coordinator-supplied immutable commits. A published ref, a passing lane gate or successful QA
alone gives no permission to land. Wait for explicit release after integrated visual QA.

## Input ledger

These are source references for reconciliation. No lane changes have been merged here.
Android line references below use `apps/mobile-android/app/src/main/java/si/goat/mobile/`
at stage 13 unless a different revision is named.

| Input | Source examined | Disposition |
|---|---|---|
| Base | Stage 13 above | Confirmed by `git rev-parse`, `git merge-base --is-ancestor` and first-parent log |
| M3 exception handling and B1 live | Coordinator's file ownership brief, stage 13 code, attachment draft `d9ca5268141e` | Await final pins for M3, roster, model and attachment |
| A02 Bots | `origin/goat2_b1_android_a02_bots` at `c6ceb5f237d906d5be323e26667a9199718c17db` | Coordinator-confirmed immutable input. `core/BotRosterModels.kt` identical to API reference `f429040a453909b996d8d9fc4e63e12c0d963fbd` |
| #6788 privacy | `ec1762efa1a82df0118f92f0316f34b644656d94`, common base `e04c94bd3f` | Map only, reconcile with A08 and fleet preferences |
| #6674 12G | `9daf1813f9d04270fbcaa82a10e67220e7886e73`, common base `b4a620eb70` | Map only, contains older new-task files and a duplicate Decisions owner |
| A01 shell, A05 Library, A09 drafts | Observed `f645bdc043`, `0daec7fde696`, `477247343b13` respectively | WIP only. Await final reports. Discarded stage 12 and old #6562 are excluded |
| A03 Threads, A04 Inbox, A06 feed/header, A07 routines, A08 alerts, A10 GenUI | Owner brief and RN anchors below | Await immutable inputs. Prior tab or renderer branches confer no selection |

Local preparation now includes the following immutable inputs and local merge commits.

| Input | Immutable source | Local result |
|---|---|---|
| M3 recovery | `cf5228c86a289211b282e13725c149a35937aa6a` | Merge parent of local `c7fc55c288` |
| A09 drafts | `477247343b13569ae0a66cd7c4028085973c1b52` | Merge parent of local `a4002bc978` |
| A02 Bots | `c6ceb5f237d906d5be323e26667a9199718c17db` | Local merge `221c2cc22d` |
| A10 GenUI cards | `f16e99b0087fd75fb0325a1fa8b84c5caac65610` | Local merge `e794731f7a` |
| A01 shell | `f9ef84adb931d427a04c39652e929db32f78fd58` | Local merge `6b261106ff`, with A02 fleet and A09 catalog seams retained |
| B1 live | `11c036648899b4c23f997ca7e0be2c083d4ebac4` | Already in local ancestry at stage 13 and retained through shell merges |
| A04 Inbox | `9882037f93533f130baaea03b4c367fed936bd45` | Local merge `fc874f6039`, Inbox implementation and route-union assertions retained |
| A05 Library | `0daec7fde696da7428b5a2895b57af66aa5053af` | Local merge `61fa16b3cd`, Library UI and client models retained |
| CC-07 PR markdown | bundle head `b64922dd9b74cb52b462278c2c6a93686be571ff` | Local merge `6857cbe123`, bundle SHA verified before import |
| CC-09 PR fixtures | bundle head `b48961eae6347121b232e409369997d8a99aac41` | Local merge `20497e27cc`, bundle SHA verified before import |

The current local integration tip is `20497e27cc`. It is local-only. The worktree has no
unresolved merge entries. This manifest remains preparation evidence and has not been
published or used for a trunk move.

## Proposed assembly order and conflict owners

For each approved input record the supplied SHA, actual SHA, parents, changed paths and resolution owner.
Check ancestry first to avoid importing old stacked implementations. Compare both parent diffs against
the common base and recheck retained hooks after each step. Refer conflicting behavior to both named
owners before proceeding. Keep local prep commits out of the runtime input list.

1. **Stage 13 → M3 → B1 live.** M3 owns key exceptions and the existing lifecycle. In
   `core/LiveGoatCoreClient.kt:30-38,82,108-178,219-258,474-492` retain optional message
   injection from M3, saved active machine, pairing, startup loop, reconnect callback, manual reconnect,
   switch, removal and foreground behavior. Keep `LiveGoatCoreClientPairing.kt:72-160,487-521`
   reading and preserving each reference, and `LiveGoatCoreClientMigratedPhoneKeys.kt:28-45`
   resolving it. All restored dials use `dialHost → openManagedSocketForHost → phoneIdentityFor`.
   A missing, invalid or unreadable referenced key must surface recovery for that machine only.
   Never silently switch to the shared identity. Keep the clean cutover gate and app-ID channel lock.
2. **B1 live with A02's API.** Resolve the roster interface dependency in this same batch against
   `c6ceb5f237d9:core/BotRosterModels.kt:65-82`. B1 live owns `GoatBotRosterClient` conformance,
   the runtime delegate, one additive hook on the existing `subscribe_cards` stream
   (`LiveGoatCoreClientRuntime.kt:412`, `LiveGoatCoreClientFrames.kt:112-125`) and
   `CutoverGatedGoatCoreClient` forwarding. Preserve M3's callback and startup order. A02 owns
   Preview and roster UI. Only Preview implements the roster on the A02 pin. Reconcile removal of
   `launchBotQuickPrompt` across core, tests and callers. Verify selection, retry, creation,
   models and avatar capabilities through the client actually passed to `BotsScreen.kt:37`.
3. **Live model and attachment owners with A06/A09.** Keep machine-scoped model selection across
   refresh and reconnect (`LiveGoatCoreClientOutboxSync.kt:110-120`,
   `LiveGoatCoreClientActions.kt:156-170,228`). Compare displayed model, effort and mode with
   the selected thread and dispatched request. Verify actual bytes arrive with the host attachment
   ID before reporting delivery. The observed attachment draft only rejects unsupported inline
   answer attachments (`d9ca5268141e:core/LiveGoatCoreClient.kt:370-382`). Retain the draft on
   refusal. Check send, queue, retry and cancellation separately.
4. **Privacy foundation and A09 before consumers.** #6788 owns persisted preview choice and
   settings binding (`ec1762efa1a8:core/PairingAndSettingsModels.kt:52-78`,
   `features/settingssuite/SettingsNotificationPrivacy.kt:46-52,177-189`). Preserve safe defaults,
   both platforms' localization changes and fleet preferences. A08 owns alert delivery. A09 owns the
   catalog capability, draft store and project/environment/branch/model routes. Keep its send guards
   and placeholder alongside 11F dictation in `ui/features/thread/ThreadComposerComponents.kt:195-196`.
   Check named arguments on draft, existing thread and render-test callers.
5. **12G with A09 and A04.** Retain the current A09 draft implementation and the registration
   taking `threadDrafts` (`477247343b13:features/newtask/NewTaskDestinations.kt:71-87`).
   #6674's older call at `ui/workspace/WorkspaceDestinations.kt:62` supplies only the client.
   Keep 12G's agent, background work, cloud/project and Add Project routes, QR approval provider
   and history. **A04 alone owns Decisions and its split-list entry.** In #6674
   `features/reviewdecisions/ReviewDecisionsDestinations.kt:29,69,80` keep `SettingsDecisionInbox → DecisionHistoryScreen`
   and exclude its second live Decisions registration. Keep the history link from A04.
6. **A01 shell with A02, then A03/A04/A05 tab bodies.** A01 owns `WorkspaceShell.kt`,
   `WorkspaceDestinations.kt`, tab panes, account menu, rail, split Back, deep links and insets.
   Preserve the 11F sources, one voice host and artifact overlay at stage 13
   `ui/workspace/WorkspaceShell.kt:191,211,323`. A02 supplies one shared fleet store
   (`c6ceb5f237d9:ui/workspace/WorkspaceFleetSelection.kt:12-14`). Reconcile competing fleet,
   pill, switcher and preferences copies from A01 and A05. A03 owns search, filters and the
   terminal launcher handoff. A04 owns pending decisions and Inbox actions. A05 owns Library
   selection, memory and artifact entry. Keep tab state and machine identity consistent through
   split changes. Preserve both M3's activity setup and A01 intent intake.
7. **A01/A09 must jointly close N18-201.** The A01 snapshot's
   `ui/workspace/WorkspaceDestinations.kt:130-135` checks drawable routes and calls
   `startNewTask`. Reconcile with `477247343b13:core/GoatCoreClient.kt:201-209` and
   `ui/workspace/WorkspaceShell.kt:241-251`. The dock, tab buttons and adaptive actions must
   keep `createThread()` for clients lacking the catalog. For capable clients use the scoped
   draft or project chooser. Usage hides New thread for a client without that capability
   (`477247343b13:features/usage/UsageDestinations.kt:86-104`). Keep
   the existing-thread detail selection and the no-empty-draft rule.
8. **A10 before the A06 renderer mount.** A10 owns GenUI parsing, card state, intents and
   fallback. A06 owns the active feed, header, composer and scroll behavior, including thread
   links, file actions, draft targets and the 11F controls. Reconcile 12G's agents and review
   entry points with the same thread reference. Keep a single feed in split layout.
9. **A07 and A08 with A02, A04 and #6788.** A07 owns bot Home routines and run detail.
   A08 owns alert response, privacy and dismissal. Route bot and alert taps into the right
   machine and bot. Preserve notification choices, avoid duplicate listeners and reconcile
   counts with A04 after a decision or navigation.

## Route audit for the frozen candidate

The registry can replace an earlier owner (`navigation/GoatDestinationRegistry.kt:27-43`).
Inspect registration calls before deduplication. For every RN route and valid parameter form record
the RN caller, Android caller, owner, presentation, required capability, Back target and evidence.
Require one matching handler and a reachable entry for each supported state. Record missing,
duplicate, disabled and callerless routes separately. Repeat for phone and split layouts.

| Destination group | Owner and entry to prove |
|---|---|
| Decisions, SettingsDecisionInbox | A04 Inbox and split list → one Decisions detail → 12G history. Settings also reaches the same history screen |
| Thread, ThreadAgents, ThreadBackgroundWork | A01 selects one detail, A06 supplies existing thread, A09 supplies draft, 12G supplies both thread sheets |
| NewTaskProject, NewTaskEnvironment, NewTaskBranch, NewTaskThreadSettings, NewTaskModelPicker and AddProject family | A09 picker → 12G project flow → same draft. Check route parameters on return |
| ThreadAttachment, NewTaskAttachment, ThreadMcpApp, ArtifactViewer | A06, A09 and A05 supply callers to rich content. At `477247343b13` the draft attachment registration helper has no production caller. Verify its source is wired before claiming reachability |
| GoatBot, SettingsNotifications, SettingsProjectOverview | A02 roster → A07 Home, A08 alert target, #6788 privacy page and 12G project overview through the shell |
| ThreadBrowserPreview, ThreadDevicePreview, GitOverview, ThreadPullRequests, SettingsUsage and SettingsUsageAccount | Preserve source-dependent registrations, thread and account entries, and return to the originating pane |

Keep both owner and union lists in `WorkspaceDestinationsUniqueRegistrationTest.kt:24-75`
in sync, preserving the nonempty, disjoint and exact-union assertions. Exercise conditional sources
present and absent. A unique registration alone cannot prove navigation.

## One integrated visual QA checklist · deferred

RN Android reference `262794c8b540d41b7e98e7ab45db5ce9149c32c6`. RN paths below are under
`apps/mobile/src/features/` unless otherwise stated. Use Android-specific modules and Android
branches first. Run one integrated build on the assigned relay only after the coordinator freezes
the manifest. Record candidate SHA, input SHAs, APK digest, flavor, runtime client, build result,
test totals including skips and contact-sheet results. Use that same artifact for the comparison.

- [ ] After QA GO, use GOAT Phone Use on the two assigned Android emulator hosts only. Exclude
  physical Fold hardware. On the affected host inspect the Devices panel pause state and try one
  tap after claiming control. Record the sidecar version and receipt on #6793. If refused, stop
  that session, report the blocker and keep the row unverified. No raw input fallback.
- [ ] Compare RN and native on the same emulator profile per pair. Match viewport, density,
  font scale, gesture insets, locale, light/dark theme, keyboard state, enabled tabs, machine,
  selected project, connection phase, permissions, time and initial scroll. Cover compact portrait
  and a wide split, including the 700 × 800 dp composer regression and crossing 840 dp.
- [ ] Use isolated Dev fixtures with equal initial state. Match the Replay seed keys in
  `scripts/lib/mobile-e2e/fixtures.ts:56-93` and the same scripted approval and question. Use
  independent equivalent seeds for mutating actions. Check roster order, counts, read status,
  files, available models, alert permissions and active machine before each comparison.
  Use separate paired fixtures for missing data, offline, failed and restricted states.
  Mark an unavailable fixture as blocked. Never substitute unrelated demo data for a live result.

| ID | RN reference | Matching fixture, action and visible pass condition |
|---|---|---|
| B01 | `workspace/WorkspaceRootScreen.android.tsx:84-123,167-205`, `workspace/AndroidWorkspaceNavigation.android.tsx:141-185` | Cold launch and recreation. Switch all tabs, open account, search, IME and Back. Match selected tab, dock action, clearances and split focus. No obscured header or doubled feed |
| B02 | `workspace/BotsTabScreen.tsx:495-510,650-668,966-977` | Two machines, main and member bots. Check loading, offline, retry, pins, profile/model options, creation and switching machines during create. No stale navigation |
| B03 | `home/HomeScreen.tsx:1060-1108`, `workspace/ThreadsTabHeader.tsx:45-108` | Search `visual`, `links`, `pr` and `fix` by title. Check plain excerpts, correct machine, unread state, paging, terminal filter and search Back |
| B04 | `workspace/InboxTabScreen.tsx:208-284,325-335,507-552`, `decisions/DecisionsRouteScreen.tsx:148` | One approval and one question. Compare Grouped/Focus, filters, undo and refused approval. Answer Compact, verify summary and count. Open Decisions and history from phone and split list |
| B05 | `workspace/LibraryTabScreen.tsx:132-201,383-448,510-566` | Files, Memory, Artifacts on two machines. Check fallback machine, retained choice, folder, reader, refresh, unavailable project, viewer and Back |
| B06 | `threads/ThreadHeader.tsx:86-108`, `threads/ThreadFeed.tsx:613-665`, `threads/ThreadComposer.tsx:193-206,1187-1192` | Open `fix` and `board`. Check project and model, chronological order, folds, Find, Board, agent sheets and PR links. Change model, attach a file, send, reconnect. One bubble and reply, idle after completion, draft retained on refusal |
| B07 | `goat-bot/MobileBotRoutines.tsx:40-65,359-381` | Same bot and schedule permissions. Compare empty, populated and failed states, enable, edit, Run now and cancel deletion. Return to the same bot |
| B08 | `settings/GoatBotLocalNotificationsSettings.tsx:211-231`, `apps/mobile/src/Stack.tsx:162-178,340-343` | Compare denied and allowed notifications, safe and full previews, persisted toggle, alert tap and dismissal. Match target, count and Back |
| B09 | `layout/AdaptiveWorkspaceLayout.tsx:547-566`, `apps/mobile/src/Stack.tsx:825-892` | Try New thread with and without catalog support. Check project switch, environment, branch, model reset, failed start and retry. No empty chooser on a connected legacy client or duplicate start |
| B10 | `genui/GenUiCardHost.tsx:28-75` | Same streaming, final and malformed card. Compare text fallback, form, state/reset, file link and disabled actions. Command proposal prefills only |
| B11 | `apps/mobile/src/Stack.tsx:405-406,708-711,994-1003`, `workspace/AccountMenuPopover.tsx:336-343` | Open project overview, agent and background sheets, pairing and account settings. Verify one presentation per action, dismiss and return to the correct tab or detail |

- [ ] B01a cold Light entry opens the populated M3-B Android 4-screen thread and reaches PR #6537
  through the PRs pill. Capture the title, machine, model, header controls and the linked PR detail.
  Recreate into Dark and repeat the same route. Check status-bar insets before and after recreation.
- [ ] B01b repeat B01a in compact phone and wide rail layouts. Exercise both incoming pairing
  intents, one ordinary pair and one “Pair another machine” add-server intent. Back must return to
  the originating thread or Settings page, with no second shell or duplicate thread feed.
- [ ] B10a render GenUI cards 8 and 9 in the same populated thread across phone and rail widths.
  Check the ninth card after a markdown fold, streaming and final states, disabled and enabled
  intents, and the malformed fallback. Toggle the math setting and compare the same expression in
  heading, paragraph, list, quote and table positions.

- [ ] On the separately authorized cutover fixture check two restored machines, saved selection,
  missing key isolation, manual and automatic reconnect, switch, removal and re-pairing. Check
  pending, incomplete and failed migration guards. Require host-confirmed connection for the
  healthy machine. A listed machine alone is insufficient.
- [ ] Inspect RN left and native right for every populated Light/Dark pair and each applicable
  loading, empty, offline, denied and error case. Match copy, hierarchy, actions, detents, gestures,
  Back, focus and TalkBack names. Inspect Korean wrapping, clipping, opaque content and native
  floating chrome separately. Record approved visual differences and store-only updates.
- [ ] Index evidence by ID, route, state, profile, theme, locale, fixture revision and both SHAs.
  Record result, expected/actual, image pair, owner, file and line, severity, and retest condition.
  Preserve privacy, keep captures out of git and label headless evidence. Report open differences
  and blocked rows to the coordinator for explicit disposition before any trunk action.

NOT RUN: integration merges, Gradle, CI, emulator sessions, route execution and visual QA.
This is a source map and a checklist for the forthcoming frozen candidate.
