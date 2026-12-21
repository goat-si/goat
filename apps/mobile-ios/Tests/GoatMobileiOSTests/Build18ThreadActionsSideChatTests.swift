import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build18ThreadActionsSideChatTests: XCTestCase {
    private func navigator(registering names: [GoatRouteName]) -> GoatNavigator {
        let registry = GoatDestinationRegistry()
        for name in names {
            registry.register(name) { _ in Text(name.rawValue) }
        }
        return GoatNavigator(registry: registry, onUnregisteredRoute: { _ in })
    }

    // MARK: - Red-First: ThreadChromeDestinations.routed wires side chat + thread actions

    func testRoutedWithClientAndThreadRouteWiresSideChatAndMenuShowsOpenSideChat() throws {
        let nav = navigator(registering: [.thread])
        let client = PreviewGoatCoreClient()
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")

        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref, client: client)

        XCTAssertNotNil(destinations.openSideChat, "routed(...) must wire openSideChat when client + .thread route exist")
        XCTAssertNotNil(destinations.backToMainThread, "routed(...) must wire backToMainThread when client + .thread route exist")
        XCTAssertNotNil(destinations.archiveSideChat, "routed(...) must wire archiveSideChat when client + .thread route exist")
        XCTAssertTrue(destinations.available.contains(.openSideChat))
        XCTAssertTrue(destinations.available.contains(.backToMainThread))
        XCTAssertTrue(destinations.available.contains(.archiveSideChat))

        // Main thread snapshot with canOpen: true must include "Open side chat" in ... Thread actions
        let mainSnapshot = ThreadChromeSnapshot(
            threadID: ref.threadId,
            sideChat: .mainThread(canOpen: true)
        )
        let mainEntries = ThreadHeaderLogic.threadActionEntries(
            snapshot: mainSnapshot,
            layout: .phone,
            available: destinations.available
        )
        XCTAssertTrue(
            mainEntries.contains { $0.id == "side-chat-open" && $0.action == .openSideChat },
            "Main thread actions menu must include Open side chat when routed"
        )

        // Side chat snapshot must include "Back to main thread" and "Archive side chat"
        let sideSnapshot = ThreadChromeSnapshot(
            threadID: "\(ref.threadId)-side",
            sideChat: .sideChat(hasParent: true, canArchive: true, subtitle: "Main · Working")
        )
        let sideEntries = ThreadHeaderLogic.threadActionEntries(
            snapshot: sideSnapshot,
            layout: .phone,
            available: destinations.available
        )
        XCTAssertTrue(
            sideEntries.contains { $0.id == "side-chat-back" && $0.action == .backToMainThread },
            "Side chat actions menu must include Back to main thread when routed"
        )
        XCTAssertTrue(
            sideEntries.contains { $0.id == "side-chat-archive" && $0.action == .archiveSideChat },
            "Side chat actions menu must include Archive side chat when routed"
        )
    }

    func testTappingOpenSideChatStartsSideChatAndNavigatesToChildThread() async throws {
        let nav = navigator(registering: [.thread])
        let client = PreviewGoatCoreClient()
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        nav.navigate(.thread(.existing(ref)))

        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref, client: client)
        let openSideChat = try XCTUnwrap(destinations.openSideChat)
        openSideChat()

        try await waitUntil {
            nav.path.last == .thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain-side")))
        }
        XCTAssertEqual(client.recordedSideChatPrompts, [""])
        XCTAssertEqual(nav.path, [
            .thread(.existing(ref)),
            .thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain-side"))),
        ])
    }

    func testBackToMainThreadPopsWhenMainThreadIsBelowAndOpensWhenNot() async throws {
        let nav = navigator(registering: [.thread])
        let client = PreviewGoatCoreClient()
        let mainRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-main")
        let sideRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-side")

        // Case 1: main thread is right below side chat -> pops cleanly without pushing a duplicate
        nav.navigate(.thread(.existing(mainRef)))
        nav.navigate(.thread(.existing(sideRef)))
        let popDestinations = ThreadChromeDestinations.routed(
            through: nav,
            thread: sideRef,
            client: client,
            sideChatParentThreadID: "thr-main"
        )
        try XCTUnwrap(popDestinations.backToMainThread)()
        XCTAssertEqual(nav.path, [.thread(.existing(mainRef))])

        // Case 2: side chat opened directly (deep link) -> replaces side chat in place (never leaves side chat on back stack)
        let navDirect = navigator(registering: [.thread])
        navDirect.navigate(.thread(.existing(sideRef)))
        let directDestinations = ThreadChromeDestinations.routed(
            through: navDirect,
            thread: sideRef,
            client: client,
            sideChatParentThreadID: "thr-main"
        )
        try XCTUnwrap(directDestinations.backToMainThread)()
        XCTAssertEqual(navDirect.path, [.thread(.existing(mainRef))])
    }

    func testArchiveSideChatArchivesThreadAndReturnsToMainThread() async throws {
        let nav = navigator(registering: [.thread])
        let spy = Build18ThreadActionsSpyClient()
        let mainRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-main")
        let sideRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-side")
        nav.navigate(.thread(.existing(mainRef)))
        nav.navigate(.thread(.existing(sideRef)))

        let destinations = ThreadChromeDestinations.routed(
            through: nav,
            thread: sideRef,
            client: spy,
            sideChatParentThreadID: "thr-main"
        )
        try XCTUnwrap(destinations.archiveSideChat)()

        try await waitUntil {
            spy.archivedCalls.count == 1 && nav.path == [.thread(.existing(mainRef))]
        }
        XCTAssertEqual(spy.archivedCalls.first?.threadID, "mac-1::thr-side")
        XCTAssertEqual(spy.archivedCalls.first?.isArchived, true)
        XCTAssertEqual(nav.path, [.thread(.existing(mainRef))])
    }

    func testThreadChromeViewModelReconcilesLiveSideChatAndBoardState() async throws {
        let spy = Build18ThreadActionsSpyClient()
        // Mimics LiveGoatCoreClient.loadThreadChrome returning .mainThread(canOpen: false) and board: nil
        spy.chromeSnapshot = ThreadChromeSnapshot(
            threadID: "mac-1::thr-main",
            board: nil,
            sideChat: .mainThread(canOpen: false)
        )
        let boardSnapshot = PreviewThreadBoardService.sampleSnapshot(threadID: "mac-1::thr-main")
        let boardService = PreviewThreadBoardService(snapshots: [boardSnapshot])

        let chrome = ThreadChromeViewModel(
            threadID: "mac-1::thr-main",
            client: spy,
            boardService: boardService
        )
        let mainDetail = ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: "mac-1::thr-main",
                title: "Main thread",
                projectName: "goat",
                machineName: "Mac",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                machineID: "mac-1"
            ),
            messages: [],
            activeModelLabel: "Claude",
            composerConfig: ComposerConfiguration(),
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: [],
            isStreamingActive: false,
            isMachineOffline: false,
            sideChatAllowed: true
        )

        chrome.sync(loadState: .loaded(mainDetail))
        await chrome.load()

        XCTAssertEqual(chrome.snapshot.sideChat, .mainThread(canOpen: true))
        XCTAssertNil(chrome.sideChatParentThreadID)
        XCTAssertEqual(chrome.snapshot.board?.boardID, boardSnapshot.boardID)

        // Side chat detail sets parent ID and sideChat role
        let sideDetail = ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: "mac-1::thr-side",
                title: "Side chat",
                projectName: "goat",
                machineName: "Mac",
                previewText: "",
                runState: .idle,
                unreadCount: 0,
                isPinned: false,
                machineID: "mac-1",
                sideChatOfThreadID: "thr-main"
            ),
            messages: [],
            activeModelLabel: "Claude",
            composerConfig: ComposerConfiguration(),
            availableModels: [],
            autocompleteItems: [],
            outboxEntries: [],
            isStreamingActive: false,
            isMachineOffline: false,
            sideChatAllowed: false
        )
        let sideChrome = ThreadChromeViewModel(threadID: "mac-1::thr-side", client: spy)
        sideChrome.sync(loadState: .loaded(sideDetail))
        XCTAssertEqual(sideChrome.sideChatParentThreadID, "thr-main")
        XCTAssertEqual(sideChrome.snapshot.sideChat, .sideChat(hasParent: true, canArchive: true, subtitle: nil))
    }

    func testRoutedMergeBackWiresWhenTargetAndOpsClientExistAndLeavesUnsupportedActionsNil() async throws {
        let nav = navigator(registering: [.thread])
        let spy = Build18ThreadActionsSpyClient()
        let ref = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-fork")
        let target = ThreadMergeBackTarget(targetThreadID: "thr-origin", runID: "run-9")

        let destinations = ThreadChromeDestinations.routed(
            through: nav,
            thread: ref,
            client: spy,
            mergeBackTarget: target
        )
        XCTAssertNotNil(destinations.mergeBack)
        // Never wire dead stubs for actions with no live iOS client/sheet yet
        XCTAssertNil(destinations.openComputerUseHistory)
        XCTAssertNil(destinations.followThread)
        XCTAssertNil(destinations.stopFollowing)

        try XCTUnwrap(destinations.mergeBack)()
        try await waitUntil { spy.mergeBackCalls.count == 1 }
        XCTAssertEqual(spy.mergeBackCalls.first?.threadID, "mac-1::thr-fork")
        XCTAssertEqual(spy.mergeBackCalls.first?.targetThreadID, "thr-origin")
        XCTAssertEqual(spy.mergeBackCalls.first?.runID, "run-9")
    }

    func testKoreanLocalizationOfThreadActionEntriesAndSideChatTitle() {
        let ko = Locale(identifier: "ko_KR")
        let main = ThreadChromeSnapshot(
            threadID: "t1",
            board: ThreadBoardEntrySummary(boardID: "b1", needsYou: 2, active: 1),
            sideChat: .mainThread(canOpen: true)
        )
        let mainEntries = ThreadHeaderLogic.threadActionEntries(
            snapshot: main,
            layout: .phone,
            available: [.openBoard, .copyThread, .findInThread, .openSideChat],
            locale: ko
        )
        XCTAssertEqual(mainEntries.map(\.title), ["보드", "스레드 복사", "스레드에서 찾기", "사이드 채팅 열기"])
        XCTAssertEqual(mainEntries.first?.subtitle, "2건 확인 필요 · 1개 활성")

        let side = ThreadChromeSnapshot(
            threadID: "t2",
            sideChat: .sideChat(hasParent: true, canArchive: true, subtitle: nil)
        )
        let sideEntries = ThreadHeaderLogic.threadActionEntries(
            snapshot: side,
            layout: .phone,
            available: [.backToMainThread, .archiveSideChat],
            locale: ko
        )
        XCTAssertEqual(sideEntries.map(\.title), ["메인 스레드로 돌아가기", "사이드 채팅 보관"])
        XCTAssertEqual(ThreadHeaderLogic.title(snapshot: side, threadTitle: "Main", locale: ko), "사이드 채팅")
    }

    func testSideChatErrorsSurfaceAlertAndResetGateForRetry() async throws {
        let nav = navigator(registering: [.thread])
        let spy = Build18ThreadActionsSpyClient()
        spy.failNextSideChat = true
        let ref = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-err")
        nav.navigate(.thread(.existing(ref)))

        var alerts: [ThreadChromeAlert] = []
        let destinations = ThreadChromeDestinations.routed(
            through: nav,
            thread: ref,
            client: spy,
            onAlert: { alerts.append($0) }
        )

        try XCTUnwrap(destinations.openSideChat)()
        try await waitUntil { alerts.count == 1 }
        XCTAssertEqual(alerts.first?.title, "Side chat not started")

        // Gate must be released after failure so retry succeeds
        spy.failNextSideChat = false
        try XCTUnwrap(destinations.openSideChat)()
        try await waitUntil {
            nav.path.last == .thread(.existing(GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-err-side")))
        }
    }

    func testBackToMainThreadFallsBackToDetailLookupWhenParentNotPreloaded() async throws {
        let nav = navigator(registering: [.thread])
        let spy = Build18ThreadActionsSpyClient()
        let mainRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-parent")
        let sideRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-child")
        spy.detailSnapshot = ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: sideRef.threadId, title: "Side chat", projectName: "", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false,
                machineID: "mac-1", sideChatOfThreadID: "thr-parent"
            ),
            messages: [], activeModelLabel: "Claude", composerConfig: ComposerConfiguration(),
            availableModels: [], autocompleteItems: [], outboxEntries: [],
            isStreamingActive: false, isMachineOffline: false, sideChatAllowed: false
        )
        nav.navigate(.thread(.existing(sideRef)))

        let destinations = ThreadChromeDestinations.routed(through: nav, thread: sideRef, client: spy)
        try XCTUnwrap(destinations.backToMainThread)()

        try await waitUntil { nav.path == [.thread(.existing(mainRef))] }
        XCTAssertEqual(nav.path, [.thread(.existing(mainRef))])
    }

    func testHostScopedRemoteThreadDisablesArchiveAndHidesHistorySearchAndBoardProbe() async {
        let remoteID = "hub-1::goat2-remote:mac-2:thr-side"
        let spy = Build18ThreadActionsSpyClient()
        spy.chromeSnapshot = ThreadChromeSnapshot(
            threadID: remoteID,
            isRemoteMachineThread: false,
            board: nil,
            sideChat: .sideChat(hasParent: true, canArchive: true, subtitle: nil)
        )
        let boardService = PreviewThreadBoardService(
            snapshots: [PreviewThreadBoardService.sampleSnapshot(threadID: remoteID)]
        )
        let chrome = ThreadChromeViewModel(
            threadID: remoteID,
            client: spy,
            boardService: boardService
        )
        let remoteDetail = ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: remoteID, title: "Remote side chat", projectName: "goat", machineName: "Mac 2",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false,
                machineID: "mac-2", sideChatOfThreadID: "goat2-remote:mac-2:thr-main"
            ),
            messages: [], activeModelLabel: "Claude", composerConfig: ComposerConfiguration(),
            availableModels: [], autocompleteItems: [], outboxEntries: [],
            isStreamingActive: false, isMachineOffline: false, sideChatAllowed: false
        )

        chrome.sync(loadState: .loaded(remoteDetail))
        await chrome.load()

        XCTAssertTrue(chrome.snapshot.isRemoteMachineThread, "Host-scoped goat2-remote thread must be recognized as remote")
        XCTAssertEqual(chrome.snapshot.sideChat, .sideChat(hasParent: true, canArchive: false, subtitle: nil))
        XCTAssertNil(chrome.snapshot.board, "Remote machine threads must not probe local boardService")
        XCTAssertFalse(ThreadHeaderLogic.showsSearchHistory(
            snapshot: chrome.snapshot,
            available: Set(ThreadChromeActionKind.allCases)
        ))
    }

    func testDoubleTapDeduplicationArchiveErrorAlertAndNavigationStayGuard() async throws {
        let nav = navigator(registering: [.thread])
        let spy = Build18ThreadActionsSpyClient()
        spy.sideChatDelayNs = 80_000_000
        let ref = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-dedup")
        let otherRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-other")
        nav.navigate(.thread(.existing(ref)))

        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref, client: spy)
        let open = try XCTUnwrap(destinations.openSideChat)
        // Rapid double tap fires only one startSideChat RPC
        open()
        open()
        // User navigates away before RPC returns -> must NOT hijack navigation
        nav.navigate(.thread(.existing(otherRef)))
        try await waitUntil { spy.sideChatCallCount == 1 }
        try await Task.sleep(nanoseconds: 120_000_000) // discipline-allow: test-fixed-sleep settle window to verify stale in-flight mock RPC does not navigate
        XCTAssertEqual(spy.sideChatCallCount, 1)
        XCTAssertEqual(nav.path.last, .thread(.existing(otherRef)), "In-flight side chat completion must not hijack navigation after leaving thread")

        // Archive error surfaces alert and releases in-flight gate for retry
        let archiveNav = navigator(registering: [.thread])
        let sideRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-arch-err")
        let mainRef = GoatThreadRef(environmentId: "mac-1", threadId: "mac-1::thr-arch-main")
        archiveNav.navigate(.thread(.existing(sideRef)))
        spy.sideChatDelayNs = 0
        spy.failNextArchive = true
        var alerts: [ThreadChromeAlert] = []
        let archiveDestinations = ThreadChromeDestinations.routed(
            through: archiveNav,
            thread: sideRef,
            client: spy,
            sideChatParentThreadID: "thr-arch-main",
            onAlert: { alerts.append($0) }
        )
        try XCTUnwrap(archiveDestinations.archiveSideChat)()
        try await waitUntil { alerts.count == 1 }
        XCTAssertEqual(alerts.first?.title, "Could not archive side chat")
        XCTAssertEqual(archiveNav.path, [.thread(.existing(sideRef))])

        spy.failNextArchive = false
        try XCTUnwrap(archiveDestinations.archiveSideChat)()
        try await waitUntil { archiveNav.path == [.thread(.existing(mainRef))] }
        XCTAssertEqual(archiveNav.path, [.thread(.existing(mainRef))])
    }

    func testRenderingThreadDetailViewWithRoutedDestinationsAndNavigatorDoesNotRecurse() throws {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        workspace.navigator.navigate(.thread(.existing(ref)))

        let detailView = ThreadDetailView(
            viewModel: workspace.detailViewModel(for: ref.threadId, machineID: ref.environmentId),
            destinations: workspace.threadChromeDestinations(for: ref),
            boardService: workspace.threadBoardService,
            liveSurfaces: workspace.liveSurfaceClients
        )
        .environment(workspace.navigator)

        // Render through ImageRenderer to exercise SwiftUI body, headerToolbar, and resolvedDestinations
        // with both destinations.gitActionsThread != nil and @Environment(GoatNavigator.self) injected.
        let renderer = ImageRenderer(content: detailView.frame(width: 390, height: 844))
        XCTAssertNotNil(renderer.cgImage, "ThreadDetailView must render cleanly without resolvedDestinations recursion")
    }

    func testParseListedBoardSummaryHandlesEmptyTombstonedAndActiveBoards() {
        let emptyJSON = #"{"boardAction":{"action":"list_for_thread","result":{"threadId":"t1","boards":[]}}}"#
        XCTAssertNil(ThreadChromeViewModel.parseListedBoardSummary(from: emptyJSON))

        let tombstonedJSON = #"{"boardAction":{"action":"list_for_thread","result":{"threadId":"t1","boards":[{"summary":{"boardId":"brd_old","ownerThreadId":"t1","activeMemberCount":0,"tombstoned":true}}]}}}"#
        XCTAssertNil(ThreadChromeViewModel.parseListedBoardSummary(from: tombstonedJSON))

        let liveJSON = #"{"boardAction":{"action":"list_for_thread","result":{"threadId":"t1","boards":[{"summary":{"boardId":"brd_live","ownerThreadId":"t1","activeMemberCount":3,"tombstoned":false}}]}}}"#
        let cached = PreviewThreadBoardService.sampleSnapshot(threadID: "t1")
        let parsed = ThreadChromeViewModel.parseListedBoardSummary(from: liveJSON) { id in
            id == "brd_live" ? cached : nil
        }
        XCTAssertEqual(parsed?.boardID, "brd_live")
        XCTAssertEqual(parsed?.active, 3)
        XCTAssertEqual(parsed?.needsYou, cached.posts.filter { $0.needsAttention && !$0.isStaleAttention }.count)
    }

    func testForwardingPreviewClientUnwrapsUnscopedRefForSideChat() async throws {
        let nav = navigator(registering: [.thread])
        let preview = PreviewGoatCoreClient()
        let gated = CutoverGatedGoatCoreClient(
            underlying: preview,
            cutoverGate: BootstrapCutoverGate(
                migrator: LegacyExpoSecureStoreMigrator(
                    reader: LegacyExpoSecureStoreReader(
                        accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
                        backend: InMemoryKeychainBackend(),
                        protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
                    ),
                    protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
                )
            )
        )
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        nav.navigate(.thread(.existing(ref)))

        let destinations = ThreadChromeDestinations.routed(through: nav, thread: ref, client: gated)
        try XCTUnwrap(destinations.openSideChat)()
        try await waitUntil {
            nav.path.last == .thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain-side")))
        }
        XCTAssertEqual(preview.recordedSideChatPrompts, [""])
    }

    func testChromeViewModelKeepsBoardNilWhenUnavailableAndDisablesSideChatWhenOffline() async {
        let spy = Build18ThreadActionsSpyClient()
        spy.chromeSnapshot = ThreadChromeSnapshot(
            threadID: "mac-1::thr-no-board",
            board: nil,
            sideChat: .mainThread(canOpen: false)
        )
        let boardService = PreviewThreadBoardService(snapshots: [])
        let chrome = ThreadChromeViewModel(
            threadID: "mac-1::thr-no-board",
            client: spy,
            boardService: boardService
        )
        let offlineDetail = ThreadDetailSnapshot(
            summary: ThreadSummary(
                id: "mac-1::thr-no-board", title: "Offline", projectName: "", machineName: "Mac",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-1"
            ),
            messages: [], activeModelLabel: "Claude", composerConfig: ComposerConfiguration(),
            availableModels: [], autocompleteItems: [], outboxEntries: [],
            isStreamingActive: false, isMachineOffline: true, sideChatAllowed: true
        )
        chrome.sync(loadState: .loaded(offlineDetail))
        await chrome.load()

        XCTAssertNil(chrome.snapshot.board)
        XCTAssertNil(chrome.lastLoadError)
        XCTAssertEqual(chrome.snapshot.sideChat, .mainThread(canOpen: false))
    }

    func testWorkspaceThreadChromeDestinationsWireSideChatAndHistorySearch() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-keychain")
        let destinations = workspace.threadChromeDestinations(for: ref)

        XCTAssertNotNil(destinations.openSideChat)
        XCTAssertNotNil(destinations.backToMainThread)
        XCTAssertNotNil(destinations.archiveSideChat)
        XCTAssertNotNil(workspace.threadBoardService)

        var searchedQuery: String?
        let withHistory = ThreadChromeDestinations.routed(
            through: workspace.navigator,
            thread: ref,
            client: workspace.client,
            openHistorySearch: { searchedQuery = $0 }
        )
        XCTAssertTrue(ThreadHeaderLogic.showsSearchHistory(
            snapshot: ThreadChromeSnapshot(threadID: ref.threadId, isRemoteMachineThread: false),
            available: withHistory.available
        ))
        XCTAssertFalse(ThreadHeaderLogic.showsSearchHistory(
            snapshot: ThreadChromeSnapshot(threadID: ref.threadId, isRemoteMachineThread: true),
            available: withHistory.available
        ))
        withHistory.openHistorySearch?("side chat")
        XCTAssertEqual(searchedQuery, "side chat")
    }

    private func waitUntil(
        timeoutNs: UInt64 = 2_000_000_000,
        _ condition: @escaping @MainActor () -> Bool
    ) async throws {
        let start = DispatchTime.now().uptimeNanoseconds
        while !condition() {
            if DispatchTime.now().uptimeNanoseconds - start > timeoutNs {
                XCTFail("Timed out waiting for condition")
                return
            }
            try await Task.sleep(nanoseconds: 10_000_000) // discipline-allow: test-fixed-sleep bounded waitUntil poll interval
        }
    }
}

private final class Build18ThreadActionsSpyClient: GoatCoreClientForwarding, GoatThreadOpsControlClientProtocol, @unchecked Sendable {
    struct ArchiveCall: Equatable, Sendable {
        let threadID: String
        let isArchived: Bool
    }
    struct MergeBackCall: Equatable, Sendable {
        let threadID: String
        let targetThreadID: String
        let runID: String?
    }

    private let lock = NSLock()
    private let base = PreviewGoatCoreClient()
    private var _chromeSnapshot = ThreadChromeSnapshot(threadID: "mac-1::thr-main")
    private var _detailSnapshot: ThreadDetailSnapshot?
    private var _failNextSideChat = false
    private var _failNextArchive = false
    private var _sideChatDelayNs: UInt64 = 0
    private var _sideChatCallCount = 0
    private var _archivedCalls: [ArchiveCall] = []
    private var _mergeBackCalls: [MergeBackCall] = []

    var chromeSnapshot: ThreadChromeSnapshot {
        get { lock.withLock { _chromeSnapshot } }
        set { lock.withLock { _chromeSnapshot = newValue } }
    }
    var detailSnapshot: ThreadDetailSnapshot? {
        get { lock.withLock { _detailSnapshot } }
        set { lock.withLock { _detailSnapshot = newValue } }
    }
    var failNextSideChat: Bool {
        get { lock.withLock { _failNextSideChat } }
        set { lock.withLock { _failNextSideChat = newValue } }
    }
    var failNextArchive: Bool {
        get { lock.withLock { _failNextArchive } }
        set { lock.withLock { _failNextArchive = newValue } }
    }
    var sideChatDelayNs: UInt64 {
        get { lock.withLock { _sideChatDelayNs } }
        set { lock.withLock { _sideChatDelayNs = newValue } }
    }
    var sideChatCallCount: Int { lock.withLock { _sideChatCallCount } }
    var archivedCalls: [ArchiveCall] { lock.withLock { _archivedCalls } }
    var mergeBackCalls: [MergeBackCall] { lock.withLock { _mergeBackCalls } }

    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }

    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot {
        if let snap = lock.withLock({ _detailSnapshot }) { return snap }
        return try await base.loadThreadDetail(threadID: threadID, machineID: machineID)
    }

    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary {
        if lock.withLock({ _failNextArchive }) {
            throw GoatCoreError.rpcFailure(message: "Archive refused")
        }
        lock.withLock { _archivedCalls.append(ArchiveCall(threadID: threadID, isArchived: isArchived)) }
        return ThreadSummary(
            id: threadID, title: "Side chat", projectName: "", machineName: "Mac",
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: isArchived
        )
    }

    func loadThreadChrome(threadID: String) async throws -> ThreadChromeSnapshot { chromeSnapshot }

    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary {
        let (shouldFail, delay) = lock.withLock { () -> (Bool, UInt64) in
            _sideChatCallCount += 1
            return (_failNextSideChat, _sideChatDelayNs)
        }
        if delay > 0 { try await Task.sleep(nanoseconds: delay) } // discipline-allow: test-fixed-sleep simulated in-flight mock spy latency
        if shouldFail {
            throw GoatCoreError.rpcFailure(message: "Side chat refused")
        }
        return ThreadSummary(
            id: "\(threadID)-side", title: "Side chat", projectName: "", machineName: "Mac",
            previewText: prompt, runState: .idle, unreadCount: 0, isPinned: false,
            machineID: HostScopedThreadID.environmentID(from: threadID) ?? "mac-1",
            sideChatOfThreadID: HostScopedThreadID.rawThreadID(from: threadID)
        )
    }

    // MARK: GoatThreadOpsControlClientProtocol
    func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult {
        ThreadGoalControlResult(goal: nil, cleared: true)
    }
    func controlThreadPersistence(threadID: String, action: ThreadPersistenceControlAction, expectedRunID: String) async throws -> ThreadPersistenceControlResult {
        ThreadPersistenceControlResult(threadID: threadID, runID: expectedRunID)
    }
    func mergeBackThread(threadID: String, targetThreadID: String, runID: String?) async throws -> ThreadMergeBackResult {
        lock.withLock { _mergeBackCalls.append(MergeBackCall(threadID: threadID, targetThreadID: targetThreadID, runID: runID)) }
        return ThreadMergeBackResult(threadID: threadID, targetThreadID: targetThreadID, runID: runID)
    }
    func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult {
        throw GoatCoreError.coreBindingNotAttached(operation: "restoreThreadWorkspace")
    }
    func changeThreadWorkspace(threadID: String, strategy: ThreadWorkspaceStrategy, expectedWorktreePath: ThreadWorkspaceExpectation, expectedBranch: ThreadWorkspaceExpectation) async throws -> ThreadWorkspaceChangeResult {
        ThreadWorkspaceChangeResult(threadID: threadID)
    }
    func reorderQueuedMessages(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        ThreadQueueStateSnapshot(threadID: threadID, queueRevision: 0, held: false, queuedInputs: [])
    }
    func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        ThreadPromoteToSteerResult(threadID: threadID, inputID: inputID)
    }
    func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome { .none }
    func revertThreadCheckpoint(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?) async throws -> ThreadCheckpointRevertResult {
        ThreadCheckpointRevertResult(threadID: threadID, revertedToTurn: turn, restoredFiles: restoreFiles, restoredCommit: nil, undoAvailable: false)
    }
    func approveWorktreeScript(threadID: String, expectedRunID: String, expectedDigest: String) async throws -> ThreadApproveWorktreeScriptResult {
        ThreadApproveWorktreeScriptResult(threadID: threadID, runID: expectedRunID)
    }
    func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {}
    func retryThread(threadID: String, skipSetup: Bool?, expectedRunID: String?) async throws -> ThreadRetryResult {
        ThreadRetryResult(threadID: threadID, runID: expectedRunID)
    }
}
