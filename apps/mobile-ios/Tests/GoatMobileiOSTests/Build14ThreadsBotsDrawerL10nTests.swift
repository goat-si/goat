import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression suite for iOS Build 14 Real-iPhone 1:1 Parity fixes:
/// 1. Threads tab bot-thread exclusion (`botSession`, `botWorkKind`, `launchOrigin`, bot children, known bot session IDs)
///    + collapsible `> Bots · N running` section above Priority + Priority recency ordering.
/// 2. Bots tab `Try again` in-place refresh (never pushes an empty `< Back` `GoatBotChatView`).
/// 3. Library default machine prefers connected online machine over offline/connecting `cc-01`,
///    AccountMenuPopover dismiss backdrop sits below/before drawer buttons in ZStack & AX tree,
///    and `Library -> G -> Devices -> Back` returns directly to `Library` (not `Settings`).
/// 4. Real-iPhone Korean i18n gaps across Threads, Bots, Inbox, Library, and Settings/Machines checklist.
final class Build14ThreadsBotsDrawerL10nTests: XCTestCase {

    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    private func makeThread(
        id: String,
        title: String,
        machineID: String = "mbp-1",
        machineName: String = "jun's MacBook Pro",
        status: ThreadListStatus = .ready,
        unreadCount: Int = 0,
        isPinned: Bool = false,
        updatedAt: Date? = nil,
        lastPromptAt: Date? = nil,
        botSession: Bool? = nil,
        botWorkKind: String? = nil,
        launchedBy: String? = nil,
        parentThreadID: String? = nil,
        launchOrigin: ThreadLaunchOrigin? = nil,
        childCounts: ThreadChildCounts = .zero
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: title,
            projectName: "goat",
            machineName: machineName,
            previewText: "",
            runState: status.runState,
            unreadCount: unreadCount,
            isPinned: isPinned,
            isArchived: false,
            isOwnedAgent: false,
            machineID: machineID,
            status: status,
            projectID: "proj-goat",
            projectTitle: "goat",
            projectWorkspaceRoot: "/Users/jun/src/goat",
            updatedAt: updatedAt,
            lastPromptAt: lastPromptAt,
            providerID: "codex",
            botSession: botSession,
            botWorkKind: botWorkKind,
            launchedBy: launchedBy,
            lineageParentThreadID: parentThreadID,
            lineageRelationship: parentThreadID == nil ? nil : "subagent",
            sideChatOfThreadID: nil,
            parentThreadID: parentThreadID,
            launchOrigin: launchOrigin,
            organizedParent: .unspecified,
            childCounts: childCounts
        )
    }

    // MARK: - Fix 1: Threads Tab Bot Exclusion & Priority Ordering

    func testFix1_BotSessionAndBotWorkThreadsWithUUIDsAreExcludedFromPriorityThreadsAndSettled() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        // Real host UUID bot session threads (no `goat-bot-session:` prefix!)
        let mainBotSession = makeThread(
            id: "mbp-1::thr_bot_goat_uuid",
            title: "GOAT",
            status: .working,
            unreadCount: 1,
            updatedAt: now,
            lastPromptAt: now,
            botSession: true,
            childCounts: ThreadChildCounts(running: 2, total: 72, needsYou: 0, failed: 0, done: 70)
        )
        let shuffleBotSession = makeThread(
            id: "mbp-1::thr_bot_shuffle_uuid",
            title: "셔플",
            status: .approval,
            updatedAt: now.addingTimeInterval(-30),
            lastPromptAt: now.addingTimeInterval(-30),
            botSession: true
        )
        let botGeneralWork = makeThread(
            id: "mbp-1::thr_bot_general_uuid",
            title: "Morning briefing chore",
            status: .working,
            updatedAt: now.addingTimeInterval(-60),
            botWorkKind: "general"
        )
        let botCodingRunning = makeThread(
            id: "mbp-1::thr_bot_coding_running_uuid",
            title: "Fix flaky mobile test",
            status: .working,
            updatedAt: now.addingTimeInterval(-10),
            botWorkKind: "coding"
        )
        let botChildSubagent = makeThread(
            id: "mbp-1::thr_bot_child_uuid",
            title: "Bot subagent worker",
            status: .approval,
            updatedAt: now.addingTimeInterval(-5),
            parentThreadID: "thr_bot_goat_uuid"
        )
        let botLaunchedChild = makeThread(
            id: "mbp-1::thr_bot_launched_uuid",
            title: "Bot launched task",
            status: .working,
            updatedAt: now.addingTimeInterval(-15),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_bot_shuffle_uuid")
        )
        let promotedThread = makeThread(
            id: "mbp-1::thr_promoted_uuid",
            title: "Promoted coding thread",
            status: .working,
            updatedAt: now.addingTimeInterval(-20),
            lastPromptAt: now.addingTimeInterval(-20),
            botWorkKind: "coding",
            launchOrigin: ThreadLaunchOrigin(kind: "promotion", threadID: "thr_bot_goat_uuid")
        )
        let promotedWorker = makeThread(
            id: "mbp-1::channel-worker:w1",
            title: "Promoted worker thread",
            status: .working,
            updatedAt: now.addingTimeInterval(-25),
            lastPromptAt: now.addingTimeInterval(-25),
            launchOrigin: ThreadLaunchOrigin(kind: "promotion", threadID: "thr_bot_goat_uuid")
        )
        let launchedByOnlyRaw = makeThread(
            id: "mbp-1::thr_launched_by_raw",
            title: "Launched via raw bot session id",
            status: .working,
            updatedAt: now.addingTimeInterval(-12),
            launchedBy: "thr_live_scoped_bot"
        )
        let sameMachineRawOrigin = makeThread(
            id: "mbp-1::thr_same_machine_origin",
            title: "Launched via same-machine raw origin",
            status: .working,
            updatedAt: now.addingTimeInterval(-14),
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_live_scoped_bot", environmentID: nil)
        )
        let regularApproval = makeThread(
            id: "mbp-1::thr_regular_approval",
            title: "Regular approval",
            status: .approval,
            updatedAt: now.addingTimeInterval(-100),
            lastPromptAt: now.addingTimeInterval(-100)
        )
        let regularWorkingNewer = makeThread(
            id: "mbp-1::thr_regular_working_new",
            title: "Today's active thread",
            status: .working,
            updatedAt: now.addingTimeInterval(-5),
            lastPromptAt: now.addingTimeInterval(-5)
        )
        let regularWorkingOlder = makeThread(
            id: "mbp-1::thr_regular_working_old",
            title: "Older working thread",
            status: .working,
            updatedAt: now.addingTimeInterval(-500),
            lastPromptAt: now.addingTimeInterval(-500)
        )

        var input = ThreadListPartitionInput(threads: [
            mainBotSession,
            shuffleBotSession,
            botGeneralWork,
            botCodingRunning,
            botChildSubagent,
            botLaunchedChild,
            promotedThread,
            promotedWorker,
            launchedByOnlyRaw,
            sameMachineRawOrigin,
            regularWorkingOlder,
            regularWorkingNewer,
            regularApproval,
        ])
        input.hidesGoatBotThreads = true
        input.knownBotSessionThreadIDs = ["mbp-1::thr_live_scoped_bot"]
        input.now = now

        let layout = ThreadListPartition.build(input)
        let visibleRowIDs = Set(layout.rows.map(\.id))

        // NONE of the bot threads or bot children may leak into Priority, Threads, or Settled!
        XCTAssertFalse(visibleRowIDs.contains(mainBotSession.id), "GOAT botSession UUID thread must not leak into Priority/Threads")
        XCTAssertFalse(visibleRowIDs.contains(shuffleBotSession.id), "셔플 botSession UUID thread must not leak into Priority/Threads")
        XCTAssertFalse(visibleRowIDs.contains(botGeneralWork.id), "botWorkKind == general thread must not leak")
        XCTAssertFalse(visibleRowIDs.contains(botCodingRunning.id), "running botWorkKind == coding thread belongs in Bots fold, not Priority")
        XCTAssertFalse(visibleRowIDs.contains(botChildSubagent.id), "subagent under a bot thread must not leak")
        XCTAssertFalse(visibleRowIDs.contains(botLaunchedChild.id), "thread launched by a bot session must not leak")
        XCTAssertFalse(visibleRowIDs.contains(launchedByOnlyRaw.id), "P1-2: raw launchedBy matching host-scoped bot session must hide")
        XCTAssertFalse(visibleRowIDs.contains(sameMachineRawOrigin.id), "P1-2: same-machine raw launchOrigin matching host-scoped bot session must hide")
        XCTAssertTrue(
            ThreadGoatBotVisibility.isBotDispatchedWork(
                launchedByOnlyRaw,
                knownBotSessionThreadIDs: ["mbp-1::thr_live_scoped_bot"]
            ),
            "P1-2: direct isBotDispatchedWork call must match host-scoped knownBotSessionThreadIDs"
        )

        // Promoted thread (including promoted channel-worker: per P1-1) and regular threads stay visible,
        // ordered by rank then newest prompt first!
        XCTAssertTrue(visibleRowIDs.contains(promotedThread.id), "Promoted thread belongs to the user")
        XCTAssertTrue(visibleRowIDs.contains(promotedWorker.id), "P1-1: Promoted channel-worker: thread must remain visible")
        XCTAssertEqual(
            layout.priorityThreadIDs,
            [regularApproval.id, regularWorkingNewer.id, promotedThread.id, promotedWorker.id, regularWorkingOlder.id]
        )

        // Running bot coding thread populates RN's collapsible `> Bots · N running` section!
        XCTAssertEqual(layout.runningBotThreads.map(\.id), [botCodingRunning.id])
        XCTAssertEqual(ThreadListBotsFold.headerTitle(count: 2, locale: Locale(identifier: "en")), "Bots · 2 running")
        XCTAssertEqual(ThreadListBotsFold.headerTitle(count: 2, locale: Locale(identifier: "ko")), "봇 · 실행 중 2개")

        // Even when `hidesGoatBotThreads == false` (Show GOAT Bot threads ON), threads inside `> Bots · N running`
        // stay out of Priority/Threads so a thread is never shown in both sections (RN goatBotThreadVisibility.ts:13).
        input.hidesGoatBotThreads = false
        let shownLayout = ThreadListPartition.build(input)
        XCTAssertEqual(shownLayout.runningBotThreads.map(\.id), [botCodingRunning.id])
        XCTAssertFalse(Set(shownLayout.rows.map(\.id)).contains(botCodingRunning.id))
    }

    @MainActor
    func testFix1_KnownBotSessionIDsAndHasAnyThreadsExcludeBotSessions() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        // Bot session thread without `botSession` flag yet, matched via live bot roster `activeThreadID`.
        let untaggedBotSession = makeThread(
            id: "mbp-1::thr_roster_bot_main",
            title: "GOAT",
            status: .working,
            updatedAt: now
        )
        let runningBotCoding = makeThread(
            id: "mbp-1::thr_bot_coding_1",
            title: "Bot coding task",
            status: .working,
            updatedAt: now,
            botWorkKind: "coding",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "thr_roster_bot_main")
        )
        let botItem = BotRosterItem(
            id: "goat",
            name: "GOAT",
            roleSummary: "Main",
            machineID: "mbp-1",
            activityState: .working,
            needsYou: false,
            unreadCount: 0,
            activeThreadID: "thr_roster_bot_main"
        )
        let vm = ThreadsViewModel()
        let layout = vm.layout(
            threads: [untaggedBotSession, runningBotCoding],
            selectedThreadID: nil,
            knownBotSessionThreadIDs: Set([botItem.activeThreadID!])
        )
        XCTAssertTrue(layout.rows.isEmpty, "Bot session and folded bot coding thread must stay out of Priority/Threads")
        XCTAssertEqual(layout.runningBotThreads.map(\.id), [runningBotCoding.id])
        XCTAssertTrue(
            vm.hasAnyThreads(layout: layout, threads: [untaggedBotSession, runningBotCoding], knownBotSessionThreadIDs: ["thr_roster_bot_main"]),
            "List stays visible when running bot coding threads populate the Bots fold"
        )
        XCTAssertEqual(
            ThreadListBotsFold.dispatchingBot(for: runningBotCoding, allThreads: [untaggedBotSession, runningBotCoding], bots: [botItem])?.name,
            "GOAT"
        )
    }

    // MARK: - Fix 2: Bots Tab Try again In-Place Refresh

    @MainActor
    func testFix2_BotsTabTryAgainRefreshesInPlaceWithoutPushingAnyScreen() async {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)

        navigator.selectTab(.bots)
        XCTAssertTrue(navigator.path.isEmpty)

        var refreshCount = 0
        var routes = BotsTabRoutes.attached(to: workspace)
        routes.refresh = {
            refreshCount += 1
            await workspace.refresh()
        }

        let botsVM = BotsViewModel()
        let pendingState = BotsBodyState.resolve(BotsBodyInput(
            phase: .loaded,
            hasSnapshot: true,
            machineCount: 1,
            onlineCount: 1,
            activeMachineName: "jun's MacBook Pro",
            activeMachineOnline: true,
            retryPossible: true,
            botsCount: 0,
            isBotsSyncing: true
        ))
        guard case .pending(let pending) = pendingState else {
            return XCTFail("Expected .pending while botsCount == 0 && isBotsSyncing == true")
        }
        XCTAssertEqual(pending.recovery?.kind, .retry)
        XCTAssertEqual(
            BotsBodyState.localizedSyncingLine(locale: Locale(identifier: "ko")),
            "봇과 최근 활동을 동기화하는 중입니다."
        )
        XCTAssertEqual(
            BotsBodyState.localizedRecoveryLabel(pending.recovery!, locale: Locale(identifier: "ko")),
            "다시 시도"
        )

        await BotsTabView.performRecovery(
            pending.recovery,
            viewModel: botsVM,
            routes: routes,
            machines: { workspace.machines }
        )

        XCTAssertEqual(refreshCount, 1, "Try again must invoke in-place workspace refresh")
        XCTAssertFalse(botsVM.isRetryingSync, "isRetryingSync resets after refresh completes")
        XCTAssertTrue(navigator.path.isEmpty, "Try again must NEVER push a < Back screen (e.g. GoatBotChatView)")
        XCTAssertTrue(navigator.presentations.isEmpty, "Try again must NEVER present a modal")
        XCTAssertEqual(navigator.selectedTab, .bots)
        XCTAssertFalse(workspace.bots.isEmpty, "In-place refresh populates workspace bots")

        // P1-3: GoatBotFullViewModel.retry() keeps loadPhase == .loading during onRetryWorkspaceRefresh (never blank `.idle`).
        let chatVM = GoatBotFullViewModel(service: PreviewGoatBotFullService(workspaceClient: client))
        chatVM.loadPhase = .failed(GoatBotChatCopy.rosterSyncing)
        var phaseDuringRefresh: GoatBotFullViewModel.LoadPhase?
        chatVM.onRetryWorkspaceRefresh = { [weak chatVM] in
            phaseDuringRefresh = chatVM?.loadPhase
        }
        chatVM.retry()
        XCTAssertEqual(chatVM.loadPhase, .loading, "retry() must immediately show .loading spinner")
        await chatVM.startTask?.value
        XCTAssertEqual(phaseDuringRefresh, .loading, "onRetryWorkspaceRefresh must run while loadPhase is .loading (not blank .idle)")
    }

    // MARK: - Fix 3a: Library Default Machine Prefers Connected Online Machine

    @MainActor
    func testFix3a_LibraryDefaultsToConnectedOnlineMachineOverOfflineOrConnectingCC01() {
        let cc01Offline = MachineSummary(
            id: "cc-01",
            name: "cc-01",
            transportLabel: "Pen Relay",
            status: .offline,
            activeThreadCount: 3
        )
        let cc01Connecting = MachineSummary(
            id: "cc-01",
            name: "cc-01",
            transportLabel: "Pen Relay",
            status: .connecting,
            activeThreadCount: 0
        )
        let mbpOnline = MachineSummary(
            id: "mbp-hub",
            name: "jun's MacBook Pro",
            transportLabel: "Direct LAN",
            status: .online,
            activeThreadCount: 2
        )

        // Case 1: Stale persisted `lastMachineID == "cc-01"` which is now OFFLINE must yield to online MBP.
        let staleStore = InMemoryLibraryMachineStore("cc-01")
        let staleModel = LibraryTabModel(store: staleStore)
        let resolvedFromStale = staleModel.activeMachine(
            in: [cc01Offline, mbpOnline],
            sharedID: nil
        )
        XCTAssertEqual(
            resolvedFromStale?.id,
            "mbp-hub",
            "Library must prefer connected online machine over a stale offline lastMachineID (cc-01)"
        )

        // Case 2: Fresh install where alphabetically-first `cc-01` is `.connecting` and MBP is `.online`.
        let freshModel = LibraryTabModel(store: InMemoryLibraryMachineStore())
        let resolvedOverConnecting = freshModel.activeMachine(
            in: [cc01Connecting, mbpOnline],
            sharedID: nil
        )
        XCTAssertEqual(
            resolvedOverConnecting?.id,
            "mbp-hub",
            "Library must prefer connected .online machine over alphabetically-earlier .connecting peer"
        )

        // Case 3: Offline `cc-01` has an approval thread (stale waitingCount > 0) while MBP is `.online`.
        let staleWaitingThread = makeThread(
            id: "cc-01::thr_stale_wait",
            title: "Stale approval on offline peer",
            machineID: "cc-01",
            machineName: "cc-01",
            status: .approval
        )
        let resolvedOverOfflineWaiting = freshModel.activeMachine(
            in: [cc01Offline, mbpOnline],
            sharedID: nil,
            threads: [staleWaitingThread]
        )
        XCTAssertEqual(
            resolvedOverOfflineWaiting?.id,
            "mbp-hub",
            "Library must never default to an offline machine just because it has stale waiting threads"
        )
    }

    // MARK: - Fix 3b: Drawer Close Backdrop AX Z-Order

    func testFix3b_AccountMenuPopoverBackdropSitsBelowAndBeforeCardInZOrderAndAXTree() throws {
        let source = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("Sources/Navigation/AccountMenuPopover.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(
            source.contains(".zIndex(0)") && source.contains(".zIndex(1)"),
            "AccountMenuPopover must explicitly place backdrop at zIndex(0) behind card at zIndex(1)"
        )
        XCTAssertTrue(
            source.contains(".accessibilitySortPriority("),
            "AccountMenuPopover must set accessibilitySortPriority so dismiss backdrop stays before card in AX tree (preventing target_covered)"
        )
    }

    // MARK: - Fix 3c: Library -> G -> Devices -> Back Returns to Library

    @MainActor
    func testFix3c_LibraryToAccountMenuDevicesThenBackReturnsToLibraryNotSettings() {
        let navigator = GoatNavigator(
            registry: GoatDestinationRegistry(),
            effects: .none,
            onUnregisteredRoute: { route in XCTFail("Unregistered route \(route.name.rawValue)") }
        )
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)

        // 1. User is on Library tab.
        navigator.selectTab(.library)
        XCTAssertEqual(navigator.selectedTab, .library)
        XCTAssertFalse(navigator.isSettingsOpen)
        XCTAssertEqual(navigator.activeSlot, .tab(.library))

        // 2. User taps G avatar drawer -> Devices (pairedHosts).
        workspace.presentAccountMenu()
        XCTAssertTrue(workspace.isAccountMenuPresented)
        workspace.selectAccountMenuItem(.pairedHosts)
        XCTAssertFalse(workspace.isAccountMenuPresented)
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironments])

        // 3. User taps `< Back` (tested via both `goBack()` and direct SwiftUI `path = []` pop).
        navigator.goBack()
        XCTAssertTrue(navigator.path.isEmpty)
        XCTAssertEqual(navigator.selectedTab, .library, "Back from Devices opened from Library must stay on Library")
        XCTAssertFalse(navigator.isSettingsOpen, "Back from Library -> G -> Devices must NOT jump into Settings")
        XCTAssertEqual(navigator.activeSlot, .tab(.library))

        // 4. P0-2: From Library -> G -> Devices, tapping + Pair a machine pushes on top of Devices (does not wipe Devices).
        workspace.presentAccountMenu()
        workspace.selectAccountMenuItem(.pairedHosts)
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironments])
        workspace.presentPairing()
        XCTAssertEqual(
            navigator.path.map(\.name),
            [.settingsEnvironments, .settingsEnvironmentNew],
            "Pair a machine from Devices opened over Library must push onto Devices without wiping it"
        )
        navigator.goBack()
        XCTAssertEqual(navigator.path.map(\.name), [.settingsEnvironments])
        navigator.path = []
        XCTAssertFalse(navigator.isSettingsOpen, "System < Back pop from Library -> G -> Devices must return to Library")
        XCTAssertEqual(navigator.activeSlot, .tab(.library))

        // 5. Opening Settings tab directly -> Devices -> Back STILL returns to Settings list.
        navigator.selectSettingsTab()
        XCTAssertTrue(navigator.isSettingsOpen)
        let envs = GoatRoute.settingsPageRoute(.settingsEnvironments)!
        XCTAssertTrue(navigator.openSettings(envs))
        navigator.goBack()
        XCTAssertTrue(navigator.isSettingsOpen, "When started from Settings tab, Back returns to Settings list")
        XCTAssertEqual(navigator.activeSlot, .settings)
    }

    // MARK: - Fix 4: Korean Localization Coverage

    @MainActor
    func testFix4_FlaggedKoreanStringsResolveDistinctKoreanCopy() {
        let ko = Locale(identifier: "ko")

        // Verify existing GoatL10nKey catalog entries + MobileFeatureL10n entries resolve exact Korean copy.
        XCTAssertEqual(GoatL10n.string(.machinesAll, locale: ko), "전체 기기")
        XCTAssertEqual(GoatL10n.string(.botsTitle, locale: ko), "봇")
        XCTAssertEqual(GoatL10n.string(.notificationsEnable, locale: ko), "알림 켜기")
        XCTAssertEqual(GoatL10n.string(.actionDone, locale: ko), "완료")

        let requiredFeatureKoPairs: [(key: MobileFeatureL10n.Key, expectedKo: String)] = [
            (.threadsAllProjects, "전체 프로젝트"),
            (.threadsTerminals, "터미널"),
            (.botsSyncingActivity, "봇과 최근 활동을 동기화하는 중입니다."),
            (.actionTryAgain, "다시 시도"),
            (.inboxModeGrouped, "묶어 보기"),
            (.inboxModeFocus, "집중"),
            (.inboxFilterQuestions, "질문"),
            (.libraryArtifacts, "아티팩트"),
            (.settingsSetupChecklist, "설정 체크리스트"),
            (.machinesChangeMachine, "기기 변경"),
            (.threadsPriority, "우선순위"),
            (.threadsShelfSettled, "정리됨"),
            (.inboxDecisionHistory, "결정 기록"),
            (.settingsChecklistHide, "체크리스트 숨기기"),
            (.settingsChecklistPairComputer, "컴퓨터 페어링"),
            (.settingsChecklistVerifyConnection, "실시간 연결 확인"),
            (.settingsChecklistNotSetUp, "미설정"),
        ]

        for (key, expectedKo) in requiredFeatureKoPairs {
            let resolved = MobileFeatureL10n.string(key, locale: ko)
            XCTAssertEqual(
                resolved,
                expectedKo,
                "Expected Korean localization for '\(key.rawValue)' to be '\(expectedKo)', got '\(resolved)'"
            )
        }

        // Verify wired model/view formatting APIs produce Korean strings under `ko` locale.
        XCTAssertEqual(inboxCountLine(isPartial: false, queueCount: 3, waitingCount: 3, locale: ko), "3건 대기 중")
        XCTAssertEqual(InboxViewMode.grouped.localizedTitle(locale: ko), "묶어 보기")
        XCTAssertEqual(InboxViewMode.focus.localizedTitle(locale: ko), "집중")
        XCTAssertEqual(InboxKindFilter.userInput.localizedLabel(locale: ko), "질문")
        XCTAssertEqual(ThreadListPriorityHeader.localizedHeaderTitle(count: 4, locale: ko), "우선순위 (4)")
        XCTAssertEqual(ThreadListShelf.settled.localizedTitle(locale: ko), "정리됨")
        XCTAssertEqual(GoatBotChatCopy.localizedRosterSyncing(locale: ko), "봇과 최근 활동을 동기화하는 중입니다.")
        XCTAssertEqual(GoatBotChatCopy.localizedTryAgain(locale: ko), "다시 시도")

        let checklist = SettingsChecklistModel.derive(SettingsChecklistInput(
            pairedCount: 1,
            onlineCount: 1,
            hasErroredMachine: false,
            notificationPermission: .undetermined,
            goatBotLocalAlerts: nil,
            dismissed: false,
            computerUse: nil,
            liveMachineID: "mbp-hub"
        ))
        XCTAssertEqual(checklist.localizedProgressText(locale: ko), "3개 중 2개 완료")
        XCTAssertEqual(checklist.items.map { $0.localizedTitle(locale: ko) }, ["컴퓨터 페어링", "실시간 연결 확인", "알림 켜기"])
        XCTAssertEqual(checklist.items.map { $0.localizedStatusLabel(locale: ko) }, ["완료", "완료", "미설정"])

        let libModel = LibraryTabModel(store: InMemoryLibraryMachineStore())
        let onlineMBP = MachineSummary(id: "mbp-hub", name: "jun's MacBook Pro", transportLabel: "Direct LAN", status: .online, activeThreadCount: 1)
        XCTAssertEqual(libModel.pathLabel(segment: .artifacts, machine: onlineMBP, locale: ko), "아티팩트 · jun's MacBook Pro")
    }
}
