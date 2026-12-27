import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// iOS UX audit: the rules behind the safeguards in IOSAuditSafeguardRegressionTests.
@MainActor
final class IOSAuditSafeguardLogicTests: XCTestCase {
    private static let en = Locale(identifier: "en_US")
    private static let ko = Locale(identifier: "ko_KR")

    /// One tap in SwiftUI's order: the action starts its task, the alert clears the prompt, the task runs.
    private func tap(_ confirm: @escaping @MainActor () async -> Void, thenDismiss dismiss: @MainActor () -> Void) async {
        let task = Task { await confirm() }
        dismiss()
        await task.value
    }

    // MARK: Queued rows

    func testAQueuedRowKeepsOneActionAndPutsDeleteLastInItsMenu() {
        XCTAssertEqual(ThreadQueueRowActionLayout.split([.steerNow, .edit, .moveUp, .moveDown]),
                       ThreadQueueRowActionLayout(inline: [.steerNow], menu: [.edit, .moveUp, .moveDown, .delete]))
        XCTAssertEqual(ThreadQueueRowActionLayout.split([.retry, .edit]),
                       ThreadQueueRowActionLayout(inline: [.retry], menu: [.edit, .delete]))
        XCTAssertEqual(ThreadQueueRowActionLayout.split([.edit, .delete]),
                       ThreadQueueRowActionLayout(inline: [.edit], menu: [.delete]))
        XCTAssertEqual(ThreadQueueRowActionLayout.split([]), ThreadQueueRowActionLayout(inline: [], menu: [.delete]))
    }

    func testTheDeleteQuestionSaysWhatGoesWithTheMessage() {
        let plain = ThreadQueueDeletePrompt(target: .localOutbox("o1"), attachmentCount: 0, locale: Self.en)
        XCTAssertEqual(plain.title, "Delete queued message?")
        XCTAssertEqual(plain.message, "It will not be sent.")
        XCTAssertEqual(plain.confirmTitle, "Delete")
        XCTAssertEqual(plain.cancelTitle, "Keep")
        let files = ThreadQueueDeletePrompt(target: .hostQueued("i1"), attachmentCount: 2, locale: Self.ko)
        XCTAssertEqual(files.title, "대기 중인 메시지를 삭제할까요?")
        XCTAssertEqual(files.message, "보내지 않으며 첨부한 파일도 함께 삭제돼요.")
        XCTAssertEqual(files.id, .hostQueued("i1"))
    }

    // MARK: Thread row Stop

    func testStopWaitsForTheQuestionThenStops() async throws {
        let preview = PreviewGoatCoreClient()
        let vm = ThreadListFixtures.viewModel()
        await ThreadListFixtures.loadHostPage(vm, preview)
        let threads = vm.listedThreads(snapshot: nil)
        await vm.loadLifecycle(threads: threads, client: preview)
        for shelf in ThreadListShelf.allCases { vm.toggleShelf(shelf) }
        let row = try XCTUnwrap(vm.layout(threads: threads, selectedThreadID: nil).rows.first)
        let unattached = UnconfiguredGoatCoreClient()
        await vm.perform(.stop, on: row, client: unattached,
                         destinations: ThreadsTabDestinations(openMachines: {}, addConnection: {}), refresh: {})
        XCTAssertEqual(vm.stopTarget?.id, row.thread.id)
        let thread = try XCTUnwrap(vm.stopTarget)
        await tap({ await vm.confirmStop(thread, client: unattached, refresh: {}) }, thenDismiss: { vm.stopTarget = nil })
        XCTAssertNil(vm.stopTarget)
        XCTAssertEqual(vm.alert?.title, "Stop thread", "The confirmed Stop reached the client, which refused it")
    }

    // MARK: Settings

    func testRemovingAHubDeviceAsksFirst() async throws {
        let service = AuditHubNodes()
        let model = SettingsHubNodesViewModel(service: service)
        await model.load()
        model.requestRemoveNode("fixed")
        XCTAssertNil(model.removeConfirm, "A device the hub keeps offers no Remove")
        model.requestRemoveNode("worker")
        let prompt = try XCTUnwrap(model.removeConfirm)
        XCTAssertEqual(prompt.title, "Remove Worker 1?")
        XCTAssertTrue(prompt.isDestructive)
        XCTAssertEqual(service.removed, [])
        await tap({ await model.confirmRemoveNode(prompt) }, thenDismiss: { model.cancelRemoveNode() })
        XCTAssertEqual(service.removed, ["worker"])
        XCTAssertEqual(model.snapshot?.nodes.map(\.id), ["fixed"])
    }

    func testRemovingALiveVoiceKeyAsksFirst() async throws {
        let service = AuditVoiceKeys()
        let model = SettingsLiveVoiceByokModel(environments: [SettingsVoiceEnvironmentOption(id: "studio", label: "Mac Studio")], service: service)
        await model.refresh()
        model.requestRemoveKey(for: .elevenlabs)
        XCTAssertNil(model.removeKeyConfirm, "No stored key, nothing to remove")
        model.requestRemoveKey(for: .openai, locale: Self.en)
        let prompt = try XCTUnwrap(model.removeKeyConfirm)
        XCTAssertEqual(prompt.title, "Remove the OpenAI key?")
        XCTAssertEqual(service.removed, [])
        await tap({ await model.confirmRemoveKey(prompt) }, thenDismiss: { model.cancelRemoveKey() })
        XCTAssertEqual(service.removed, [.openai])
        XCTAssertEqual(GoatL10n.sourceText("Remove the \("OpenAI") key?", locale: Self.ko), "OpenAI 키를 제거할까요?")
    }

    // MARK: Bot Chat docks

    func testTheDockBudgetLeavesTheFeedItsShare() {
        XCTAssertEqual(GoatBotDockBudget.maxHeight(columnHeight: 520, contentHeight: 1200), 234)
        XCTAssertEqual(GoatBotDockBudget.maxHeight(columnHeight: 520, contentHeight: 100), 100)
        XCTAssertEqual(GoatBotDockBudget.maxHeight(columnHeight: 200, contentHeight: 1200), 120)
        XCTAssertEqual(GoatBotDockBudget.maxHeight(columnHeight: 0, contentHeight: 0), GoatBotFullMetrics.approvalsMaxHeight)
    }

    // Build25Screen (the hosting harness) exists only on macOS; the budget math above runs on both.
    #if os(macOS)
    func testFiveTallCardsLeaveTheFeedRoom() {
        let feed = Build24Box<CGFloat>(0)
        let column = VStack(spacing: 0) {
            Color.clear.frame(maxHeight: .infinity)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { feed.value = $0 }
            GoatBotSharedDock(columnHeight: 520) {
                ForEach(0..<5, id: \.self) { _ in Color.gray.frame(height: 240) }
            }
            Color.black.frame(height: 60)
        }
        let screen = Build25Screen(column, size: CGSize(width: 390, height: 520))
        defer { screen.close() }
        screen.settled()
        XCTAssertGreaterThanOrEqual(feed.value, 520 - 60 - 234 - 1, "Five 240 pt cards used to squeeze the feed to nothing")
    }
    #endif

    func testAQuestionCardKeepsSubmitOrItsFieldInView() {
        let one = GoatBotQuestionRequest.auditFixture(questions: ["q1"])
        XCTAssertEqual(GoatBotQuestionCardView.revealID(request: one, focusedQuestionID: "q1"), GoatBotQuestionCardView.footerID(one.requestID))
        let two = GoatBotQuestionRequest.auditFixture(questions: ["q1", "q2"])
        XCTAssertEqual(GoatBotQuestionCardView.revealID(request: two, focusedQuestionID: "q2"), GoatBotQuestionCardView.fieldID(two.requestID, "q2"))
    }

    // MARK: Live Voice

    func testOnlyTheOwnScrollStopsAndRestartsFollowingTheCaptions() {
        var follow = LiveVoiceTranscriptFollow()
        follow.observe(atBottom: false)
        XCTAssertTrue(follow.follows, "A new line growing the text keeps following")
        follow.userScrollChanged(isScrolling: true)
        follow.observe(atBottom: false)
        follow.userScrollChanged(isScrolling: false)
        XCTAssertFalse(follow.follows, "Scrolled up to reread")
        follow.observe(atBottom: false)
        XCTAssertFalse(follow.follows)
        follow.userScrollChanged(isScrolling: true)
        follow.observe(atBottom: true)
        follow.userScrollChanged(isScrolling: false)
        XCTAssertTrue(follow.follows, "Back at the end")
        XCTAssertTrue(LiveVoiceTranscriptFollow.isAtBottom(contentHeight: 1000, visibleMaxY: 980))
        XCTAssertFalse(LiveVoiceTranscriptFollow.isAtBottom(contentHeight: 1000, visibleMaxY: 900))
    }

    func testTheHeaderCloseMinimizesOnlyARunningCall() {
        XCTAssertEqual(LiveVoiceV2OverlayView.headerClose(isActiveSession: true, canMinimize: true), .minimize)
        XCTAssertEqual(LiveVoiceV2OverlayView.headerClose(isActiveSession: true, canMinimize: false), .close)
        XCTAssertEqual(LiveVoiceV2OverlayView.headerClose(isActiveSession: false, canMinimize: true), .close)
    }

    // MARK: Thread header

    func testANarrowHeaderFoldsGitThenFilesIntoTheMoreMenu() {
        let visual: [ThreadHeaderItem] = [.threadActions, .terminalButton(liveCount: 0, disabled: false), .files(disabled: false), .git]
        XCTAssertEqual(ThreadHeaderCompactBudget.fold(visualItems: visual, usableWidth: 390).visible, visual)
        let narrow = ThreadHeaderCompactBudget.fold(visualItems: visual, usableWidth: 300)
        XCTAssertEqual(narrow.visible, [.threadActions, .terminalButton(liveCount: 0, disabled: false)])
        XCTAssertEqual(narrow.overflow, [.files(disabled: false), .git])
        XCTAssertGreaterThanOrEqual(ThreadHeaderLayout.titleWidth(usableWidth: 300, actions: 4), ThreadHeaderCompactBudget.minTitleWidth)
        let git = [ThreadMenuEntry(id: "review", title: "Review", action: .openReview)]
        let rows = ThreadHeaderCompactBudget.overflowEntries(narrow.overflow, gitEntries: git, terminalEntries: [])
        XCTAssertEqual(rows.map(\.title), ["Open files", "Git"])
        XCTAssertEqual(rows.last?.children, git)
        XCTAssertEqual(rows.first?.action, .openFiles)
        XCTAssertEqual(ThreadHeaderCompactBudget.overflowEntries([.git], gitEntries: [], terminalEntries: []), [])
        // Without a Thread actions menu, folding adds one.
        let noMenu = ThreadHeaderCompactBudget.fold(visualItems: Array(visual.dropFirst()), usableWidth: 300)
        XCTAssertEqual(noMenu.visible, [.threadActions, .terminalButton(liveCount: 0, disabled: false)])
        XCTAssertEqual(noMenu.overflow, [.files(disabled: false), .git])
    }

    // MARK: Copy

    func testFeedLinkMenuActionsReadInTheAppLanguage() throws {
        let url = try XCTUnwrap(URL(string: "goat-thread://v1/thr_abc"))
        XCTAssertEqual(ThreadFeedLinkMenu.Action.openThread(url).title(locale: Self.ko), "스레드 열기")
        XCTAssertEqual(ThreadFeedLinkMenu.Action.copyLink("x").title(locale: Self.ko), "링크 복사")
        XCTAssertEqual(ThreadFeedLinkMenu.Action.open(href: "a.md").title(locale: Self.en), "Open in file viewer")
    }
}

extension GoatBotQuestionRequest {
    static func auditFixture(questions ids: [String]) -> GoatBotQuestionRequest {
        GoatBotQuestionRequest(
            requestID: "req-1",
            questions: ids.map { ThreadUserInputQuestion(id: $0, header: "", question: "Which?", options: [], multiSelect: false) }
        )
    }
}

private final class AuditHubNodes: SettingsHubNodesServing {
    var removed: [String] = []
    func loadTargets() async -> [SettingsHubTarget] { [SettingsHubTarget(id: "hub", label: "Hub", connected: true)] }
    func loadSnapshot(hubID: String, hubLabel: String, hubConnected: Bool) async throws -> SettingsHubNodesSnapshot {
        SettingsHubNodesSnapshot(hubID: hubID, hubLabel: hubLabel, hubConnected: hubConnected, nodes: [
            SettingsHubNodeRow(id: "worker", label: "Worker 1", status: "online", isOnline: true),
            SettingsHubNodeRow(id: "fixed", label: "This Mac", status: "online", isOnline: true, removable: false),
        ])
    }
    func setAutoJoinCloudMachines(hubID: String, enabled: Bool) async throws {}
    func setAttachDisposableMachines(hubID: String, enabled: Bool) async throws {}
    func refreshDisposableMachines(hubID: String) async throws {}
    func setConnectProxy(hubID: String, enabled: Bool) async throws {}
    func checkAll(hubID: String) async throws {}
    func checkNode(hubID: String, nodeID: String) async throws {}
    func removeNode(hubID: String, nodeID: String) async throws { removed.append(nodeID) }
    func dismissNotice(hubID: String, noticeID: String) async throws {}
    func setChildOptIn(hubID: String, nodeID: String, enabled: Bool) async throws {}
    func triggerChildSetup(hubID: String, nodeID: String) async throws {}
}

private final class AuditVoiceKeys: SettingsLiveVoiceByokServing {
    var removed: [LiveVoiceByokProvider] = []
    private func snapshot(openAIKey: Bool) -> LiveVoiceByokConfigSnapshot {
        LiveVoiceByokConfigSnapshot(
            consumerOauthProxyingAllowed: false,
            providers: [
                Self.status(.elevenlabs, "ElevenLabs", stored: false),
                Self.status(.openai, "OpenAI", stored: openAIKey),
            ],
            settings: LiveVoiceSettings()
        )
    }
    private static func status(_ provider: LiveVoiceByokProvider, _ label: String, stored: Bool) -> LiveVoiceProviderStatus {
        LiveVoiceProviderStatus(
            provider: provider, label: label, hasStoredKey: stored, keySource: stored ? .vault : .none, ready: stored,
            supportsRealtime: false, supportsStt: true, supportsTts: true, defaultVoice: ""
        )
    }
    func fetchProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot { snapshot(openAIKey: true) }
    func saveProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot {
        snapshot(openAIKey: true)
    }
    func removeProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot {
        removed.append(provider)
        return snapshot(openAIKey: false)
    }
    func updateSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot { snapshot(openAIKey: true) }
    func fetchProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] { [] }
}
