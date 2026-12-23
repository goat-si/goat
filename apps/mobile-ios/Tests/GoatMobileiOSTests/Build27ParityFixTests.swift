import XCTest
@testable import GoatMobileiOSCore

/// Build 27: P3-A4 (archived threads behind another computer) and P3-A5 (the voice service of a call).
@MainActor
final class Build27ParityFixTests: XCTestCase {
    private final class Archive: SettingsArchivedThreadsSourcing {
        var threads: [SettingsArchivedThread]
        var unarchived: [String] = []
        var supportsDelete: Bool { true }
        init(_ threads: [SettingsArchivedThread]) { self.threads = threads }
        func load(query: String, machineID: String?) async throws -> [SettingsArchivedThread] { threads }
        func unarchive(threadID: String) async throws { unarchived.append(threadID) }
    }

    private func thread(_ id: String, remote: String?, forwards: Bool) -> SettingsArchivedThread {
        SettingsArchivedThread(
            id: id, title: id, projectTitle: "", machineID: "hub", machineLabel: "Hub", branch: nil, archivedAt: nil,
            remoteMachineName: remote, forwardsActions: forwards
        )
    }

    func testRelayedArchivedThreadsHaveActionsWhenAllowed() async {
        let source = Archive([thread("far", remote: "Mini", forwards: true), thread("old", remote: "Mini", forwards: false)])
        let model = SettingsArchivedThreadsViewModel(source: source, machines: [])
        await model.load()
        XCTAssertEqual(model.swipeTitles(for: "far"), ["Unarchive", "Delete"])
        XCTAssertNil(model.rows.first { $0.id == "far" }?.remoteNote)
        XCTAssertEqual(model.swipeTitles(for: "old"), [])
        XCTAssertNotNil(model.rows.first { $0.id == "old" }?.remoteNote)
        await model.unarchive("old")
        await model.unarchive("far")
        XCTAssertEqual(source.unarchived, ["far"])
    }

    func testTheClientSaysWhichArchivedThreadsAreRelayed() async throws {
        for forwards in [true, false] {
            let client = Build27ArchiveClient(forwards: forwards)
            let rows = try await GoatClientArchivedThreadsSource(client: client).load(query: "", machineID: nil)
            let far = try XCTUnwrap(rows.first { $0.id == "far" })
            XCTAssertEqual(far.remoteMachineName, "Mini")
            XCTAssertEqual(far.hasActions, forwards)
            let near = try XCTUnwrap(rows.first { $0.id == "near" })
            XCTAssertNil(near.remoteMachineName)
            XCTAssertTrue(near.hasActions)
        }
    }

    // MARK: Voice

    private func offers(_ transports: [LiveVoiceV2Transport]) -> LiveVoiceV2Capabilities {
        LiveVoiceV2Capabilities(
            features: .init(canType: true, canSaveSummary: true, workScopes: [], playbackFeedback: true, observations: []),
            transports: transports, providers: []
        )
    }

    func testOnlyAServiceThePersonPickedOverridesTheOrder() {
        let all = offers([.codexWebrtc, .openaiWebrtc, .geminiPcm, .xaiPcm, .localStt])
        func pick(_ service: LiveVoiceCallService, _ offered: LiveVoiceV2Capabilities, rtc: Bool = true) -> LiveVoiceV2Transport? {
            LiveVoiceV2SessionController.preferredOffer(for: offered, hasWebRTC: rtc, chosen: service.transport)?.transport
        }
        XCTAssertEqual(pick(.automatic, all), .codexWebrtc)
        for service in LiveVoiceCallService.allCases where service != .automatic { XCTAssertEqual(pick(service, all), service.transport) }
        XCTAssertEqual(pick(.gemini, offers([.codexWebrtc])), .codexWebrtc, "not offered, so the usual order")
        XCTAssertEqual(pick(.openAI, all, rtc: false), .geminiPcm, "this phone cannot make that call")
    }

    func testTheChoiceIsKept() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "build27-voice-\(UUID().uuidString)"))
        XCTAssertEqual(LiveVoiceCallServiceStore(defaults: defaults).service, .automatic)
        LiveVoiceCallServiceStore(defaults: defaults).service = .gemini
        XCTAssertEqual(LiveVoiceCallServiceStore(defaults: defaults).service, .gemini)
    }
}

/// Two archived threads, one of them on a computer behind the paired one.
private final class Build27ArchiveClient: GoatCoreClientForwarding, ThreadListActionsClient, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    private let forwards: Bool
    init(forwards: Bool) { self.forwards = forwards }
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult {
        ThreadPageResult(items: ["far", "near"].map {
            ThreadSummary(id: $0, title: $0, projectName: "GOAT", machineName: "Hub", previewText: "", runState: .idle,
                          unreadCount: 0, isPinned: false, isArchived: true, machineID: $0 == "far" ? "mini" : "hub")
        }, nextCursor: nil, hasMore: false, totalCount: 2)
    }

    func loadThreadListLifecycle(threadIDs: [String]) async throws -> ThreadListLifecycleSnapshot {
        var far = ThreadListLifecycle()
        far.remoteMachineName = "Mini"
        return ThreadListLifecycleSnapshot(lifecycles: ["far": far], capabilities: ["mini": forwards ? [.remoteDeleteArchive] : []])
    }

    func settleThread(threadID: String) async throws {}
    func unsettleThread(threadID: String) async throws {}
    func snoozeThread(threadID: String, until: Date) async throws {}
    func unsnoozeThread(threadID: String) async throws {}
    func renameThread(threadID: String, title: String) async throws {}
    func deleteThread(threadID: String) async throws {}
    func markThreadUnread(threadID: String) async throws {}
    func markThreadRead(threadID: String, visitedAt: Date?) async throws {}
    func moveThread(threadID: String, direction: ThreadListMoveDirection) async throws {}
    func setThreadAutoSettle(threadID: String, enabled: Bool) async throws {}
    func turnThreadIntoProject(threadID: String) async throws {}
    func regenerateThreadTitle(threadID: String) async throws {}
}
