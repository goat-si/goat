# M-C prep: phone screens, tab change and slice plan

Lane M-C prep (Part 9, docs only), 2026-11-30, base goat2 `f3a674c4e2a`. Input for lane M-C (frame and tabs). Nothing here is built.

**Sources.** GOAT 1 = `goat-si/goat@916b5ccc1b2`. `mobile/` means `apps/mobile/`, which goat2 holds byte-identical to v1 except the files listed in `docs/PROVENANCE.md` "Mobile lift (M-0)" and the M-A/M-B rows. Spot-checked as the same blob as v1: `Stack.tsx`, `features/workspace/WorkspaceRootScreen.tsx`, `features/home/HomeScreen.tsx`, `features/decisions/DecisionsRouteScreen.tsx`. One screen file is already adapted: `features/threads/thread-list-v2-items.tsx` (icon-only status, goat2 `29254884`), so its line numbers no longer match v1. Frames are the generated union `packages/contracts-rs/src/generated/ClientFrame.ts` / `HostFrame.ts` (names as in `docs/structure/30_wire.md`). Mapping rows reuse `docs/lanes/M-B-map.md` (cited "M-B §x"). Paper boards are `design/paper/part9/` (manifest ids; last export `41f4dcd9`). PRD = `goat2-design` `prd-src/part9/screens.md` and `connection.md` (origin `8f8139d`). **INFERRED** marks anything not read directly. "NO FRAME" means the generated union has no frame for it; "M-B open" means M-B lists it as unverified.

## What already exists under the screens

- **Shell over GOAT 2 (M-B S2b, goat2 `054e9fb7`).** `packages/v1/client-runtime/src/goat2/shellMethod.ts:17-27,158` answers v1 `subscribeShell` from `subscribe_cards` + `subscribe_projects` + `subscribe_inbox`. The inbox docks fill the open request id per thread (`shellMethod.ts:10-14`). It is the only v1 method registered so far, so the Threads list and the needs-you state can draw from GOAT 2 today. Everything else on these screens still calls v1 RPC.
- **Pairing (M-A S3 to S5b, goat2 `a8d83f58` … `f1b5d027`).** `mobile/src/connection/penPairing.ts:153` `createPenPairing` (`pair()` at `:320`, view callback `show(view: PairingView)` at `:147`, type re-export at `:370`) plus the app-level `getMobilePenMachines()` (M-A S4d). PART9 says the UI still needs M-C's PairingView integration.
- **Tab customization switches itself off at four tabs.** `navigation-tab-order.ts:4-8` turns reorder and hide on only past 4 sections, and `SettingsRouteScreen.tsx:300` shows "Navigation tabs" only then. With Bots · Threads · Inbox · Library, GOAT 1's own rule leaves the order fixed. M-C still has to resolve saved preferences that contain the old ids (PART9 (e)).

## Ownership

PART9 assigns lanes as follows: M-C frame and tabs, M-D inbox and push, M-E bots, M-F panes, M-G screen, M-H finish (including the Library Memory viewer that replaces Notes, PART9 "Notes"). M-C wires the four tabs, the account menu and the pushed Pulls, Usage and Settings screens, and mounts each tab's existing GOAT 1 screen. The content work inside each tab belongs to the owning lane; the screen sections below give the inputs for both.

## Rules M-C has to reconcile

- **Paper.** `docs/DECISIONS.md` "UI without a Paper board is built now" and "Paper is optional" (2026-11-30) say no screen waits for Paper. The PRD screens page, section "Paper 보드 (2026-11-30)", calls mobile the one Part drawn in Paper first. Both hold today because every phone screen below already has a board. "Board needed before UI work" therefore means "follow this board"; no screen is blocked on a missing one.
- **No lying controls** (same DECISIONS entry). A tab or menu item whose data has no GOAT 2 path yet either works or says why it cannot. This applies to Pulls, the Usage chart, Library Memory, Help and Sign out (below).
- **Split features ship behind a switch** (PART1 Fast merge 6). M-C's tab change lands over several slices, so the old frame stays the default until the last frame slice (slice plan).

## Screens

Each screen gives (1) the v1 files, (2) its data mapped to GOAT 2 frames, (3) what the tab decision changes, (4) its Paper board, and notes.

### 0. Workspace frame and tab bar (all tabs)

1. **v1.**
   - Route: `Stack.tsx:643` Home (linking `""`) → `features/workspace/WorkspaceRootScreen.tsx:242` (`WorkspaceRootScreen`). It picks the pane at `:212-222`: Settings, `HomeRouteScreen` (threads), `PullRequestsScreen` or `WorkspaceExtraTab` (Usage). On Android with a split view it renders `HomeRouteScreen` directly (`:245-246`).
   - Android: `WorkspaceRootScreen.android.tsx:15-17,26,65-77`. Back from a non-Threads tab returns to Threads at `:47-54` (test `WorkspaceRootScreen.android.test.tsx:96-110`).
   - Tab model: `navigation-tab-order.ts:1-14` (`["threads","pullRequests","usage"]`, labels Threads / Pulls / Usage). `navigation-tabs.ts:17-26` holds the iOS labels "Chats" / "PRs" and the icons. `workspace-tabs-state.ts:8-22,42-44` holds the tab state; threads and PRs use columns, and the `PullRequest` route selects the PR tab.
   - Tab surfaces: the iOS native tab bar `WorkspaceNativeTabs.ios.tsx:42,70-72,153-158,222` (tab slots plus a "settings" slot), the iPad sidebar `WorkspaceSidebarTabs.ios.tsx:32,54` (tabs + "settings"), the Android bar or rail `AndroidWorkspaceNavigation.android.tsx:100,117` (4 tabs, or 5 on the rail, + "settings"), the toolbar tab buttons `WorkspaceSectionToolbar.tsx:31-51` (with a gear that selects "settings") and its "New chat" compose button `:68-75`, and the Android header with Search and a Settings action `WorkspaceRootScreen.tsx:183-204`.
   - Preferences: `persistence/mobile-preferences.ts:127-130,272-290` (`homeMode`, `navigationTabOrder`, `hiddenNavigationTabs`).
2. **Data.** Local preferences only, so no frame is needed. The Inbox tab dot needs "something needs you", from `subscribe_inbox` → `inbox` (M-B's shell already subscribes it, `shellMethod.ts:30`) or from card `needsYou` on `card_changed` (M-B §B, `pendingRuntimeRequest` row).
3. **Tab change.** Every row of PART9 (e) changes. GOAT 1 also shows Bots as a **mode inside the Threads tab**: `homeMode: "thread" | "bot"` (`mobile-preferences.ts:127`, set at `features/goat-bot/useMobileGoatBotHomeMode.ts:63-69`).
   - The segment control `MobileHomeModeSegments` (`features/goat-bot/MobileBotList.tsx:8-11`) is mounted at `HomeScreen.tsx:723,772`, `home/ThreadListToolbar.tsx:137`, `threads/ThreadNavigationSidebar.tsx:944` and `MobileBotList.tsx:37`.
   - Bot mode renders `MobileBotList` from `home/HomeRouteScreen.tsx:298`, and on wide layouts from `layout/AdaptiveWorkspaceLayout.tsx:859`.
   - The Bots tab replaces that mode, so the segment and `homeMode` go away. The PRD lists removing the segment as a proposed default, while the boards (A1 with the bottom tabs) assume it is gone: owner question 1.
4. **Boards.** A1 `1HQE-2` (bottom card with input + 4 tabs), B1 `1HU1-2`, C0 `32JK-2` and C1 `1M9S-0` (card with tabs only on Inbox and Library), F1 `33RS-0` (iPad or unfolded landscape with a left tab rail; the PRD marks the rail as a proposed default).
5. **Notes.** The PRD's bottom "Muse card" (input on top, four icon tabs below, the selected tab as a grey pill, hidden in bot chat, threads and panes) has no GOAT 1 counterpart: GOAT 1 uses the platform tab bar (iOS native tabs with Liquid Glass, `NATIVE_LIQUID_GLASS_SUPPORTED` in `WorkspaceRootScreen.tsx`; Android's Material bar or rail), so the card is new UI. The PRD proposes the input's target per tab: Bots → main GOAT bot, Threads → new thread. INFERRED: the iOS native tab bar cannot hold an input row, so on phones the card replaces `WorkspaceNativeTabs.ios`. There are no Android boards yet ("later" in the README), so Android would keep the Material bar with four tabs until they exist: owner question 2.

### 1. Account button menu (A3)

1. **v1.** No menu exists in GOAT 1.
   - Settings is a tab destination (`WorkspaceSectionToolbar.tsx:45-51`, `AndroidWorkspaceNavigation.android.tsx:100`, `WorkspaceNativeTabs.ios.tsx:153-158`) and also a pushed route, `Stack.tsx:263` (`settings`).
   - The account header in Settings is Clerk: `features/settings/SettingsRouteScreen.tsx:122-129` (`useAuth` / `useUser`, showing "Sign in" or the email address).
   - Usage already has a pushed route: `Stack.tsx:480-482` `SettingsUsage` (`settings/usage`) → `features/usage/UsageRouteScreen.tsx:80`.
   - Pull requests has **no** list route, only the detail route (`Stack.tsx:683`, `pull-requests/:environmentId/:projectId/:repository/:number`).
   - **Sign out** exists in GOAT 1 only inside Clerk's own UI: `SettingsAuthRouteScreen.tsx:37-38` notes that Clerk's native profile view and the GOAT Connect page can sign out, and the profile view is mounted at `:49` (route `Stack.tsx:489`, `settings/auth`). GOAT 1 has no sign-out handler of its own (`rg signOut` finds nothing in `mobile/src`).
   - **Help** has no source in GOAT 1 mobile; Settings has no Help page.
2. **Data.** The account header and Sign out depend on the Part 10 account. NO FRAME (PART9 (c); Clerk stays with M-H). For Pulls, Usage and Settings see screens 2 to 4.
3. **Tab change.** This menu is the change. A round glass button sits top-left in the same spot on all four tabs and becomes Back inside pushed screens (PRD §1, decided 2026-11-28). Items: account header · Pull requests · Usage · Settings · Help · Sign out.
4. **Board.** A3 `3394-0`.
5. **Notes.** Under the no-lying-controls rule, the account header, Help and Sign out show as unavailable with a reason until Part 10 or M-H supplies them (INFERRED reading of the rule): owner question 3.

### 2. Usage (U1, pushed from the menu)

1. **v1.** `features/usage/UsageRouteScreen.tsx:80` takes `workspace?`, so it already runs as a pushed page.
   - Hooks: `:109` `useUsage` (`state/usage.ts:99`, which calls `serverEnvironment.usageSummary`), `:114` `useRefreshLimits` (`UsageLimitsSection.tsx:304`), `:90` `useFleetTabVisible` (`useFleetTabVisible.ts:17`), `:464` `updateSettings` (Cursor account usage).
   - Tab host: `WorkspaceExtraTab.tsx:1-6`. The header title skips the brand on the usage tab (`WorkspaceRootScreen.tsx:176-179`). Empty-state texts at `:338-339`.
2. **Data.**
   - The cost/tokens chart per environment (`serverGetUsageSummary`, `serverRefreshUsageRates`; M-B §J) has **NO FRAME**. `thread_usage` (`ThreadTokenUsageSnapshot`) covers one thread only.
   - Provider limit cards: `subscribe_providers` → `providers` is a candidate, since `ServerProviderEntry` carries `ProviderWireUsage` / `ProviderUsageSnapshot`. That it matches v1's limits is unverified (INFERRED).
   - Fleet tab: `subscribe_fleet` → `fleet` (`FleetSnapshot`) is a candidate, M-B open.
   - The Cursor setting maps to `update_settings`, partially (M-B §J).
3. **Tab change.** Usage leaves the tab type and `WorkspaceExtraTab`; the menu pushes `SettingsUsage`, whose route already exists. The usage special case at `WorkspaceRootScreen.tsx:177` goes away.
4. **Board.** U1 `33DT-0`.
5. **Notes.** Until a usage-summary frame exists, the chart has to say it is not available over GOAT 2 (no lying controls). The provider cards can come from `providers`. This is a lane C question, through M-B.

### 3. Pull requests (U2, pushed from the menu)

1. **v1.** `features/pull-requests/PullRequestsScreen.tsx:84`, `PullRequestListFilters.tsx:81`, `usePullRequestList.ts:71`. It is mounted only as a tab: `WorkspaceRootScreen.tsx:219` (import `:29`) and on Android `WorkspaceRootScreen.android.tsx:15-17,65-77`. Detail and sub-routes: `Stack.tsx:683-773`. Non-PR importers that must keep working are listed in PART9 "Pull requests": `goatBotChangeRequestText.ts:11`, `useReviewDiffData.ts:30-31`, `LinkedPullRequestList.tsx:20,22,27,32`, and v1 `thread-list-v2-items.tsx:99-100`.
2. **Data.** Every PR method (`pullRequestsList`, `ListStats`, `Summary` and the actions; M-B §J rows) has **NO FRAME**. The `PullRequestSummary` and `PullRequestRef` types exist in the generated folder, but no client or host frame carries them: `rg PullRequest` over `ClientFrame.ts` and `HostFrame.ts` finds nothing. Project filters use `subscribe_projects` → `projects`.
3. **Tab change.** The screen is **coupled to the workspace tab state**, so moving it needs more than a new route. It reads:
   - `useWorkspaceTabs()!` at `PullRequestsScreen.tsx:92`, which asserts it runs inside the tab provider;
   - its per-tab query and search state `workspace.state.tabs.pullRequests` (`:98`), updated with `workspace.dispatch` (`:315,348,353`);
   - scroll restore `getScrollOffset("pullRequests")` (`:96,102,279`) and `bottomClearance` (`:275`);
   - `workspaceUsesColumns` and `workspaceTabOf` (`workspace-tabs-state.ts:20-22,42-44`).

   A new stack route (for example `PullRequests`) has to own that state locally. After the move, opening a PR detail no longer selects a tab.
4. **Board.** U2 `33H2-0`.
5. **Notes.** PRD `v1-inventory.md` keeps the full PR UI "later". With no frame, the pushed screen shows the list's unavailable state with a reason; its existing per-source error UI (`PullRequestsScreen.tsx:366-387,411-422`) can carry that.

### 4. Phone Settings (S1, pushed from the menu)

1. **v1.** `features/settings/SettingsRouteScreen.tsx:53`, with its pages built by `page(...)` at `:293-323`; route `Stack.tsx:263` (`settings`). Sub-pages that S1 shows: Appearance `Stack.tsx:350` (`settings/appearance`), Language `:374` (`settings/language`), Notifications `:314` (`settings/notifications`), and Environments `:276` (`settings/environments`), which becomes paired machines. More Settings pages are registered in `goat-settings-screens.ts` and spread in at `Stack.tsx:488`.
2. **Data.**
   - Appearance and language: local.
   - Host settings: `subscribe_settings` → `settings` and `update_settings`, partially (M-B §J).
   - Paired machines come from M-A's local store, `getMobilePenMachines()`, so no host frame is needed to list them. Host-side, the phone appears through `subscribe_phones` / `phones` (the desktop "Add phone" side).
   - Notifications belong to M-D.
3. **Tab change.** Settings leaves the tab bars (the "settings" slot in each surface listed in screen 0) and opens from the menu through its existing route. The "Navigation tabs" page stays hidden at four tabs (`SettingsRouteScreen.tsx:300`).
4. **Board.** S1 `32NR-2`.
5. **Notes.** The Environments pages speak the v1 hub and connection model (PART9 (a), `SettingsEnvironmentsRouteScreen.tsx:58`). Replacing them with paired machines is M-A / M-H work; M-C only moves the entry.

### 5. Bots tab (A1)

1. **v1.**
   - Screens: `features/goat-bot/MobileBotList.tsx:13` → `MobileBotRosterPanel.tsx:58` → `MobileBotRosterView.tsx:87` (offline reason for New bot / Restore at `:112`, main face `:134`, row signals `:140`). Faces: `GoatBotFace.tsx:55,191`.
   - Roster: `useMobileBotRoster.ts:16-60` (`channelEnvironment.listBots` at `:28-35`, kept per computer while offline at `:36`). Current work: `useMobileHomeCurrentWork.ts:15`.
   - The mode switch is described in screen 0.
2. **Data.**
   - Roster: v1 `CHANNEL_GATEWAY_WS_METHODS.listBots` (M-B §J, M-E, unverified). GOAT 2 candidates are `bot_changed` / `bot_removed` on the cards stream (`30_wire.md:29`; M-B's wire already accepts them, `goat2/wire.ts:19`), `create_bot` and `update_bot`. Hide, restore and delete (`setBotHidden`, `restoreBot`, `deleteBot`) have NO FRAME, and nothing lists bots apart from those card-stream events.
   - Pinning a bot (long press into the pinned area, PRD §2) has NO FRAME: `pin_thread` pins threads, not bots.
   - "Now" strip (up to 3 cards, needs-you first): cards with `needsYou` plus the inbox docks (M-B §G), then running cards (`activeRunId`, M-B §B).
   - The bot's waiting dot: `subscribe_attention` → `attention` (`ChannelAttentionEvent`) is a candidate, M-B open.
3. **Tab change.** A new top-level tab that replaces `homeMode: "bot"` (screen 0). Bots is the default tab (PRD flow: "Bots 탭 (기본)").
4. **Board.** A1 `1HQE-2` (with the Now strip).
5. **Notes.** Roster parity is M-E's. M-C mounts `MobileBotList` as the Bots pane without the segment header.

### 6. Bot chat (A2)

1. **v1.** `Stack.tsx:781` `GoatBot` (linking `bot`) → `features/goat-bot/GoatBotRouteScreen.tsx:33` → `GoatBotScreen.tsx:312` (session `:318`, timeline row `:113`, offline task `:128`). Data hooks: `useMobileGoatBotSession.ts` (send queue `:94`), `useMobileTaskScreen.ts:36`, `MobileBotWork.tsx:79`.
2. **Data.** `subscribe_thread` (`thread_reset` / `thread_event` / `thread_caught_up`, `text_append`) and `send_input` (M-B §A, §C, §D). Bot task operations (`getBotTask`, `listBotThreads`, `listOpenAsks`, `retryTask`, `snoozeBotTask`) are M-B §J, M-E, unverified. Bot notes: `list_bot_notes` / `write_bot_notes`.
3. **Tab change.** None to the screen itself. It is pushed from Bots, and the bottom card hides here (PRD §1).
4. **Board.** A2 `1JL8-2`.

### 7. Threads tab (B1, B1b, B2, B3, B4, E1, E3)

1. **v1.**
   - Screens: `features/home/HomeRouteScreen.tsx` → `HomeScreen.tsx:202` (no-thread empty state `:707-740`, `deriveHomeEmptyState` imported at `:111`). The PRD cites `HomeScreen.tsx:65-74` for where home uses the list.
   - List: `threads/useThreadListV2.ts:108` and `threadListV2.ts:70-110`. Rows: `thread-list-v2-items.tsx:118` (adapted, see Sources).
   - Menus: `thread-list-v2-menu-actions.ts:3-37` (Settle, Un-settle, snoozed, Mark unread `:23`, Auto-settle `:29`). Swipe: `home/thread-swipe-actions.tsx:58-59,141,159`. Actions: `home/useThreadListActions.ts:88-114`.
   - View and grouping shelf preferences: `threads/use-thread-list-v2-shelf-preferences.ts:6`.
2. **Data.**
   - The list itself: `subscribe_cards` / `subscribe_projects` through M-B's `subscribeShell`, which has landed.
   - Row actions: `archive_thread`, `delete_thread`, `settle_thread` / `unsettle_thread`, `set_auto_settle`, `snooze_thread` / `unsnooze_thread`, `pin_thread` / `unpin_thread` / `reorder_pinned_thread` (M-B §D).
   - **NO FRAME** for mark-unread, active reorder and thread search (M-B §J, "Lane C" table).
   - E3, the unreachable machine's "cache · 5m ago": `MachineState` / `MachineStatus` arrive per machine on the cards (`ThreadCard` `machine`), and `cards_reset` is machine-scoped (M-B §B). No field carries the cache age, so the age would be the phone cache's own timestamp (INFERRED).
3. **Tab change.**
   - Remove `MobileHomeModeSegments` (`HomeScreen.tsx:723,772`, `ThreadListToolbar.tsx:137`).
   - Remove the Decisions entry row `DecisionInboxRow` (`HomeScreen.tsx:724,784,830`; `HomeRouteScreen.tsx:344` `onOpenDecisions`), because Inbox becomes a tab.
   - The iOS label "Chats" (`navigation-tabs.ts:19`) becomes "Threads".
4. **Boards.** B1 `1HU1-2`, B1b `2XKF-5`, B2 `1HYB-2`, B3 `1J5C-2`, B4 `1JCZ-2`, E1 `3305-0`, E3 `3323-0`. Rows are two lines as in GOAT 1 (README follow-up, `41f4dcd9`).
5. **Notes.** E1's empty state today offers plus / QR (`HomeScreen.tsx:742`); QR pairing moves to P1 (screen 12).

### 8. Thread screen (B5) and a thread opened from Inbox (B6)

1. **v1.** `Stack.tsx:786` `Thread` (`threads/:environmentId?/:threadId?`) → `features/threads/ThreadRouteScreen.tsx:123` → `ThreadDetailScreen.tsx` (stream haptics `:180`). Composer `ThreadComposer.tsx:186`; approval card `PendingApprovalCard.tsx:58` (buttons `:43-45`); question card `PendingUserInputCard.tsx:51`; child approvals `ChildThreadApprovals.tsx:66` (scope gate `:20`).
2. **Data.** `subscribe_thread`, `read_page` / `page`, `resync_item`, `send_input`, the queue frames, `stop_thread`, `change_thread`, `resolve_request`, `answer_secret_request` and `get_turn_item` (M-B §A to §D, §H). For B6 the request id comes from the inbox dock or from `request.opened` and is never invented (M-B §G).
3. **Tab change.** None. B6 is reached from an Inbox card and opens with the dock already open above the composer (PRD §4, decided).
4. **Boards.** B5 `1ICG-2`, B6 `33O9-0`.

### 9. Offline send (O1)

1. **v1.** `state/thread-outbox-model.ts:50` (schema; `dispatchMode` at `:60`), `thread-outbox-storage.ts:11` (file-backed), `threadOutboxDelivery.ts:100-101`, `use-thread-outbox.ts:10-29`, `thread-outbox-manager.ts:48`.
2. **Data.** `send_input` with a `clientRequestId`, answered by `command_result`. An unknown outcome needs an explicit resend or delete by the person; it is never retried automatically (M-B §D; `30_wire.md:22,53`).
3. **Tab change.** None.
4. **Board.** O1 `32MP-2`.

### 10. Inbox tab (C0, E2, E4)

1. **v1.** `Stack.tsx:678` `Decisions` (`decisions`) → `features/decisions/DecisionsRouteScreen.tsx:38` (partial load and errors at `:111,146,156`, empty `:179`, offline `:224`, response error `:293`).
   - Hook: `useDecisionInbox.ts:101` (items `:109`, approval / question / decision commands `:171-179`, guard for unavailable decisions `:214-231`). Card: `DecisionDurableCard.tsx:11`.
   - Entry points today: a row on Threads (`DecisionInboxRow.tsx`, screen 7) and `AdaptiveWorkspaceLayout.tsx:758`. Settings also has a "Decision inbox" page (`SettingsRouteScreen.tsx` `page("SettingsDecisionInbox", …)`).
2. **Data.** `subscribe_inbox` → `inbox` (`DecisionItem`, `DecisionDock`, `InboxUnreadable`), `resolve_request`, `answer_secret_request`, `get_turn_item`. v1's `decisionList` / `Subscribe` / `Get` / `Answer` are M-B open (M-B §A row `decisionRpc.ts:26,51,69,92`; M-D). E4, "Waiting for Mac Studio · queued safely", relies on the P-256 sleep ingress queue, which is a PRD proposed default (`connection.md`) with NO FRAME.
3. **Tab change.** A new tab that hosts the Decisions body. The pushed `Decisions` route and `DecisionInboxRow` go away or redirect to the tab; the `decisions` deep link then selects the tab (INFERRED).
4. **Boards.** C0 `32JK-2` (the asking bot's GOAT face on each card), E2 `32YR-0` ("Nothing needs you"), E4 `337A-0`.
5. **Notes.** C0's content parity is M-D's.

### 11. Push tap (N1)

1. **v1.** `features/agent-awareness/notificationNavigation.ts:127,135` (`linkTo` on the response), `notificationPayload.ts:95,113,136-138`, `notificationResponseConsumer.ts:20`. A tap takes one of two paths. A bot-attention target goes through a resolver first (`notificationPayload.ts:123-134`), which on a cold start waits for the connection catalog (`notificationNavigation.ts:74-80`). Otherwise the fallback extracts a thread deep link (`notificationPayload.ts:136-138`). M-D keeps or deliberately replaces the bot-attention path.
2. **Data.** None for the tap itself; the payload is an id plus a kind (PRD §9). Registration is M-D's.
3. **Tab change.** A needs-you push must open the Inbox tab at that card (PRD §9). That needs a link that addresses one Inbox card, for example `decisions?request=…` (INFERRED).
4. **Board.** N1 `32Q3-2`.

### 12. Pairing (P1)

1. **v1.** `features/connection/ConnectionsNewRouteScreen.tsx:61` (camera permission `:220-225`, scan guard `:237`, QR parsing `:244-247`, invalid QR `:255-256`, manual code `:346,467`, camera `:525-530`). Routes: `Stack.tsx:330` (`settings/environment-new`), `:1055` (`connections/new`), `:1067` (`pair`). Linking: `lib/appLinking.ts:54,91`.
2. **Data.** Pen `service-pair` through M-A's `createPenPairing` (`penPairing.ts:153,320`); no UI frame is involved. The six-digit code to compare comes from M-A's view (`PairingView`).
3. **Tab change.** None. Entry points: paired machines in S1, and the E1 empty state.
4. **Board.** P1 `32LU-2`.

### 13. Library tab: Memory (C1, C2, C3)

1. **v1.** GOAT 1 mobile **has** a memory browser and editor, reached from Settings: `features/settings/SettingsMemoryRouteScreen.tsx:167` (1,772 lines: chooser `:190`, browser `:414`, scoped browser `:577`, details and editing `:990`, revert `:1361`, sync status `:1654`).
   - Registration: `goat-settings-screens.ts:16-17` (spread in at `Stack.tsx:488`); entry row `MemoryEnvironmentEntry` (`SettingsRouteScreen.tsx:22`).
   - Data layer: `useMemoryEditSession.ts`, `state/memory.ts` and the runtime `packages/v1/client-runtime/src/state/memory.ts` (`WS_METHODS.memoryRead` at `:275`; save status, including stale, at `:79-82`).
   - Notes (`Stack.tsx:654-669`) are dropped (PART9).
2. **Data.** Every `memory*` method (`memoryList`, `memoryRead`, `memoryHistory`, `memoryMove`, `memoryForget`, `memoryChanges`, …; M-B §J rows) has **NO FRAME**. GOAT 2 has only `MemoryCapabilities` in provider capabilities, plus the generic `workspace_list_entries` / `workspace_read_file` / `workspace_write_file` that take a `cwd`. M-B (relayed by lane G, 2026-11-30) rules those out: the phone router denies `workspace_write_file` (R-D allow list), and memory lives in `<dataDir>/memory` under lane MEM's `goat2-memory` crate, which is not a workspace and whose file layout is MEM's. The path forward is a lane C read frame (later edit and forget) backed by MEM's memory search/read/edit/forget once the owner approves MEM's structure; M-B then registers v1's `memory*` methods on it. Until then Memory says it is not available over GOAT 2. C3's "changed on another machine" notice has no frame either.
3. **Tab change.** A new tab with a Files | Memory switch on top (PRD §5, decided) and no Notes button (PRD).
4. **Boards.** C1 `1M9S-0`, C2 `1MDI-0`, C3 `1MEG-0`.
5. **Notes.** PART9 gives the Memory viewer to M-H. `SettingsMemoryRouteScreen` is the GOAT 1 code to port line by line, which beats drawing a new viewer.

### 14. Library tab: Files (C4)

1. **v1.** `features/files/ThreadFilesRouteScreen.tsx:313` (tree) and `:471` (file: metadata `:496-498`, read `:600-606`); `FileTreeBrowser.tsx:100`, `useFileTreeEntries.ts:102`, `FileMarkdownPreview.tsx:83`. The routes belong to a thread or a draft: `Stack.tsx:908,916` (`…/files`, `…/files/:path*`) and `new/draft/files`. The root comes from the route, thread or project (`ThreadFilesRouteScreen.tsx:273-277`).
2. **Data.** `workspace_list_entries`, `workspace_read_file`, `workspace_write_file`, `browse_directory`, `workspace_asset_url` (M-B §A row `filesystem.ts:214,218`, M-H; the roots are unverified). Choosing a machine: `open_machine` / `set_machine_interest` and that machine's card stream (INFERRED).
3. **Tab change.** A new entry at machine level (one machine, its folders; a PRD proposed default), where v1 scopes files to a thread.
4. **Board.** C4 `33KF-0`.

### 15. Panes and foldables (M1, M2, X1 to X5, M4 to M7, F1), owned by M-F

1. **v1.** `native/NativeWorkspaceColumns.ios.tsx:17`, `native/AndroidHingeObserver.android.tsx:14`, `native/window-hinge-context.ts:5`, `features/layout/AdaptiveWorkspaceLayout.tsx` (wide layouts; bot list at `:859`), the terminal `features/terminal/NativeTerminalSurface.tsx:212` and `ThreadTerminalRouteScreen.tsx` (`Stack.tsx:859`).
2. **Data.** `terminal_open` / `terminal_list` / `terminal_close` / `terminal_clear` / `terminal_restart`, `subscribe_terminal`, `terminal_input`, `terminal_resize`; `terminal_output`, `terminal_exited` (M-B §J, M-F).
3. **Tab change (M-C's part).** `AdaptiveWorkspaceLayout` and `ThreadNavigationSidebar.tsx:944` carry the bot/thread segment and the Decisions entry (`AdaptiveWorkspaceLayout.tsx:758`), so they change in slice C2. F1's left rail with four tabs replaces the iPad sidebar tabs (`WorkspaceSidebarTabs.ios.tsx:32`).
4. **Boards.** M1 `1GJ5-1`, M2 `1GQG-1`, X1 `1H49-2`, X2 `1HA9-2`, X3 `1HGX-2`, X4 `1HJ4-2`, X5 `1HMH-2`, M4 `1GUX-1`, M5 `1GWJ-1`, M6 `1GYW-1`, M7 `1H0L-1`, F1 `33RS-0`. The browser and computer-use views are Part 3 boards `2QDK-3`, `2QFO-3`, `2QHS-3` (M-G).

## Slice plan for M-C

Sizes count changed lines including tests: S < 150, M 150 to 400, L > 400 (split before review). Every slice is UI only, so it gets a light check (PART1 Fast merge 4) with a simulator screenshot against the named board. While iterating, run `pnpm --filter @goat/mobile test` on the changed tests; run the full suite once before merge (macbookpro2 caps, PART9). C1 to C5 change the frame together, so C1 adds a switch (a mobile preference `goat2Tabs`, off by default) and C5 turns it on (PART1 Fast merge 6).

| Slice | What | v1 seams | Board | Size |
|---|---|---|---|---|
| C1 | Tab model behind the switch: `NavigationTab` = bots / threads / inbox / library, labels and icons (Bots = GOAT face); saved prefs with old ids resolve to the new set; `homeMode` ignored when on; update `navigation-tab-order.test.ts` | `navigation-tab-order.ts:1-80`, `navigation-tabs.ts:17-51`, `workspace-tabs-state.ts:8-44`, `mobile-preferences.ts:127-130,272-290` | A1 | M |
| C2 | Panes: Bots → `MobileBotList` without the segment, Threads → the `HomeRouteScreen` thread list, Inbox → the Decisions body, Library → a Files / Memory switch hosting the existing screens; remove the `MobileHomeModeSegments` and `DecisionInboxRow` mounts; keep Android's Back-to-Threads rule for the new tabs | `WorkspaceRootScreen.tsx:212-222`, `.android.tsx:47-77`, `HomeScreen.tsx:723-830`, `HomeRouteScreen.tsx:298,344`, `ThreadListToolbar.tsx:137`, `ThreadNavigationSidebar.tsx:944`, `AdaptiveWorkspaceLayout.tsx:758,859` | A1, B1, C0, C1, C4 | L: split into C2a (Bots, Threads, segment removal) and C2b (Inbox, Library) |
| C3 | Account menu (A3) and pushed screens: top-left button on the four tabs (Back inside); Settings and Usage pushed through their existing routes; Help, Sign out and the account header unavailable with a reason until Part 10; the "settings" slot removed from every tab surface | `WorkspaceSectionToolbar.tsx:31-51`, `WorkspaceNativeTabs.ios.tsx:42-72,153-158,222`, `WorkspaceSidebarTabs.ios.tsx:32,54`, `AndroidWorkspaceNavigation.android.tsx:100,117`, `WorkspaceRootScreen.tsx:176-204`, `Stack.tsx:263,480` | A3, U1, S1 | M |
| C4 | Pull requests as a pushed route: the per-tab query, scroll and column state move out of the workspace tabs into the screen; a list route is registered; a PR detail no longer selects a tab; the no-frame state says why | `PullRequestsScreen.tsx:92-102,275-353`, `workspace-tabs-state.ts:20-22,42-44`, `WorkspaceRootScreen.tsx:29,219`, `.android.tsx:15-17` | U2 | M |
| C5 | Inbox dot from `inbox` / needs-you; the `decisions` deep link selects the Inbox tab, plus a card link for push taps (with M-D); the `SettingsNavigation` page and route retired; switch on by default | `Stack.tsx:345,678`, `notificationNavigation.ts:127`, `SettingsRouteScreen.tsx:300` | C0, N1 | S to M |
| C6 | Bottom Muse card on phones: input + four icon tabs, grey pill, hidden in bot chat, threads and panes, input target per tab (after owner questions 1 and 2) | replaces `WorkspaceNativeTabs.ios.tsx` on phones; composer from `ThreadComposer.tsx:186` | A1, B1, C0, C1 | L: split by platform |
| C7 | F1 left tab rail for iPad and unfolded foldables (PRD proposed default) | `WorkspaceSidebarTabs.ios.tsx`, the `AndroidWorkspaceNavigation.android.tsx` rail, `AdaptiveWorkspaceLayout.tsx` | F1, M5, M7 | M |
| C8 | P1 pairing screen on M-A's `PairingView` (QR → compare the code), entered from S1 and E1 | `ConnectionsNewRouteScreen.tsx:61-530`, `penPairing.ts:147,153,320` | P1 | M |

Order: C1 → C2a → C2b → C3 → C4 → C5 (frame complete, switch on) → C8 → C6 → C7. C6 and C7 wait on owner answers 1 and 2. The content inside the tabs goes to the owning lanes with the screen sections above: the Now strip and the roster to M-E; Inbox cards, E4 and push to M-D; Memory, Files and the usage summary to M-H, with lane C frames; panes to M-F.

## Open questions

Owner (through lane G):

1. Is removing GOAT 1's Bots | Threads segment decided? The PRD marks it a proposed default; the four tabs and A1 assume it.
2. Is the bottom Muse card confirmed on iOS phones, replacing the native Liquid Glass tab bar, and does Android keep the Material bar until Android boards exist? Is the per-tab input target decided (Bots → main bot, Threads → new thread; a PRD proposal)?
3. A3's account header and Sign out exist in GOAT 1 only as Clerk UI (`SettingsAuthRouteScreen.tsx:37-49`), and Help not at all; all three need Part 10. Should they show as unavailable with a reason until then, or stay out of the menu?

M-B answers (relayed verbatim by lane G, 2026-11-30):

4. Registered or in final review on `goat2_mobile_data`: `subscribeShell` (merged `054e9fb72b0`); `subscribeThread`, `getThreadProjection` and `dispatchCommand` (send, respond including Resend/Drop, stop, archive, rename, pin, settle, snooze, auto-settle, model/runtime, queue edits), review r1 fixed (`e1375dd96`), waiting on one owner decision (the outbox "Not confirmed" row). M-B's next slice is Inbox and Bots data: `decisionList` / `decisionSubscribe` / `decisionGet` over `subscribe_inbox` + `inbox`, `decisionAnswer` over `resolve_request` (truncated items answered from their thread), and channel `listBots` over `bot_changed` / `bot_removed`. Cursor resume and the SQLite cache follow. Until then those v1 calls fail with "not on GOAT 2 yet", so M-C slice C2b (Inbox, Library panes) can land behind the switch before them.
5. Memory and the Usage chart have no frame, and M-B plans none; both go on M-B's no-frame list for lane C. Memory is not built on `workspace_*` (screen 13). Neither gates M-C prep.

Limits: static reading at the pins above; nothing was built or run. Most v1 line numbers were read for this doc. Some, mainly in screens 2, 3, 10 to 14, come from the M-C prep research tasks (gpt-6.1-terra), which read those files; the light check re-verifies a sample.

