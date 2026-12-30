import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 23, lane 2: Bot Home scope, bot approvals, channels and voice.
@MainActor
final class Build23BotsChannelsVoiceTests: XCTestCase {

    // MARK: - Approval choices (B1)

    func testApprovalOffersExactlyTheChoicesTheRequestCarries() throws {
        let options: [[String: Any]] = [
            ["decision": "accept", "label": "Run it", "warning": "Writes outside the project"],
            ["decision": "decline", "label": "Decline"],
        ]
        let approval = try XCTUnwrap(project([
            ["type": "request.opened", "seq": 1, "requestId": "r1", "kind": "approval", "summary": "Deploy",
             "item": ["type": "approval_request", "requestKind": "command", "prompt": "make deploy", "options": options]],
        ]).approvals.first)
        let shown = goatBotApprovalPresentation(approval)
        XCTAssertEqual(shown.options.map(\.decision), [.accept, .decline])
        XCTAssertEqual(shown.options.map(\.label), ["Run it", "Decline"])
        XCTAssertEqual(shown.warning, "Writes outside the project")
    }

    /// Inside a run the request names its card through itemId, and the card is its own log line.
    func testApprovalReadsTheChoicesOfTheCardItNames() throws {
        let approval = try XCTUnwrap(project([
            ["type": "item.completed", "seq": 1, "item": [
                "type": "approval_request", "id": "card-1", "requestKind": "command", "prompt": "rm -rf build",
                "options": [["decision": "accept", "label": "Allow once"], ["decision": "decline", "label": "Decline"]],
            ]],
            ["type": "request.opened", "seq": 2, "requestId": "r1", "itemId": "card-1", "kind": "approval", "summary": "Clean"],
        ]).approvals.first)
        XCTAssertEqual(goatBotApprovalPresentation(approval).options.map(\.decision), [.accept, .decline])
    }

    func testACodeCellApprovalNeverOffersALastingGrant() throws {
        let approval = try XCTUnwrap(project([
            ["type": "request.opened", "seq": 1, "requestId": "r1", "kind": "approval", "summary": "Run cell",
             "codeCellApproval": ["cellId": "c1"],
             "item": ["type": "approval_request", "requestKind": "command", "options": [
                 ["decision": "accept", "label": "Allow once"], ["decision": "acceptForSession", "label": "Allow session"],
                 ["decision": "decline", "label": "Decline"],
             ]]],
        ]).approvals.first)
        XCTAssertEqual(goatBotApprovalPresentation(approval).options.map(\.decision), [.accept, .decline])
    }

    /// A request without choices of its own gets the usual ones, and a session grant only where its kind has one.
    func testARequestWithoutChoicesIsNotGivenASessionGrant() {
        func choices(mayOfferSession: Bool) -> [GoatBotApprovalDecision] {
            goatBotApprovalPresentation(GoatBotApproval(
                requestID: "r1", threadTitle: "T", requestKind: .command, appName: nil, detail: "make deploy", reason: nil, mayOfferSession: mayOfferSession
            )).options.map(\.decision)
        }
        XCTAssertEqual(choices(mayOfferSession: false), [.accept, .decline])
        XCTAssertEqual(choices(mayOfferSession: true), [.accept, .acceptForSession, .decline])
        let opened = project([["type": "request.opened", "seq": 1, "requestId": "r1", "kind": "approval", "summary": "Deploy"]]).approvals.first
        XCTAssertEqual(opened.map(goatBotApprovalPresentation)?.options.map(\.decision), [.accept, .decline])
    }

    // MARK: - Channels (I13, I16)

    func testAFailedTestPingIsShownAsAFailure() async throws {
        let model = SettingsBotChannelsModel(
            load: { .available(computer: "Studio", connections: [Self.slack(status: "connected")]) },
            run: { _ in
                try LiveGoatCoreClient.parseBotChannelOpResult([
                    "kind": "ping",
                    "ping": ["ok": false, "ready": false, "status": "error", "message": "Slack rejected xoxb-1234-secret"],
                    "connection": ["connectionId": "c1", "platform": "slack", "displayName": "Acme", "status": "error"],
                ], fallbackMessage: "Connection check completed.")
            }
        )
        await model.refresh()
        let succeeded = await model.run(.testPing(platform: .slack, connectionID: "c1"))
        XCTAssertFalse(succeeded)
        XCTAssertNil(model.feedback(platform: .slack, connectionID: "c1"))
        XCTAssertEqual(model.actionFailure(platform: .slack, connectionID: "c1"), "Slack rejected [redacted]")
        guard case .available(_, let connections) = model.snapshot else { return XCTFail("The list went away") }
        XCTAssertEqual(connections.map(\.status), ["error"], "The row shows what the ping found")
    }

    func testAFailedChannelsLoadShowsTheComputersReasonWithoutSecrets() async {
        let model = SettingsBotChannelsModel(load: {
            throw GoatCoreError.rpcFailure(message: "Channel storage is locked (xoxb-1234-secret)")
        })
        await model.refresh()
        XCTAssertEqual(model.notice, "Channel storage is locked ([redacted])")
        XCTAssertTrue(model.canRetry)
    }

    // MARK: - Bindings, chosen channels and Slack tools (I14, I17, B6)

    func testSavingOneBindingKeepsTheNamesOfTheOthers() throws {
        let connection = try XCTUnwrap(LiveGoatCoreClient.parseBotChannelConnection([
            "connectionId": "c1", "platform": "discord", "displayName": "Acme", "status": "connected",
            "botBindings": [["scopeId": "1", "botId": "main", "label": "#general"], ["scopeId": "2", "botId": "ops"]],
        ], linkedUsersRaw: nil))
        let wire = connection.bindings.map(LiveGoatCoreClient.bindingWire)
        XCTAssertEqual(wire.map { $0["label"] as? String }, ["#general", nil])
        XCTAssertEqual(wire.map { $0["scopeId"] as? String }, ["1", "2"])
    }

    func testTheChannelLimitTakesOnlyUsableChannels() {
        var draft = SettingsChannelScopeDraft(SettingsBotChannelScope(isListed: true, channelIDs: []))
        XCTAssertFalse(draft.isReadyToSave(platform: .slack))
        XCTAssertEqual(draft.problem, "Choose at least one channel.")
        XCTAssertFalse(draft.add("general", platform: .slack))
        XCTAssertNotNil(draft.problem)
        XCTAssertTrue(draft.add(" c0aaaaaaaa ", platform: .slack))
        XCTAssertEqual(draft.scope.channelIDs, ["C0AAAAAAAA"])
        XCTAssertFalse(draft.add("C0AAAAAAAA", platform: .slack), "Once is enough")
        XCTAssertTrue(draft.isReadyToSave(platform: .slack))
        XCTAssertTrue(draft.add("-100123", platform: .telegram))
    }
}

// MARK: - Fixtures

/// A computer that answers every call at once and remembers what was started.
final class Build23VoiceRig: GoatCoreLiveVoiceProviding, @unchecked Sendable {
    let thread = LiveVoiceV2Target(environmentID: "env-1", threadID: "thr-a", title: "Fix audio")
    let bot = LiveVoiceV2Target(environmentID: "env-1", threadID: "chat", botID: "goat", title: "GOAT")
    @MainActor let consent = LiveVoiceConsentStore(defaults: UserDefaults(suiteName: "build23-\(UUID().uuidString)")!)
    private let lock = NSLock()
    private var targets: [String] = []
    private var refuses = false
    private let unattached = ThreadUnattachedLiveVoiceProvider()
    private let features = LiveVoiceV2Features(canType: true, canSaveSummary: false, workScopes: [.thread], playbackFeedback: false, observations: [.thread])

    @MainActor init() {}

    var refusesCalls: Bool {
        get { lock.withLock { refuses } }
        set { lock.withLock { refuses = newValue } }
    }
    var startedTargets: [String] { lock.withLock { targets } }

    @MainActor func makeStore() -> ThreadLiveVoiceSessionStore {
        ThreadLiveVoiceSessionStore(audioManagerFactory: { SilentAudio() }, permissionAuthorizer: Granted(), consent: consent)
    }

    @MainActor func waitUntil(_ condition: () -> Bool) async {
        for _ in 0..<512 where !condition() { await Task.yield() }
    }

    /// Turns the main run loop until SwiftUI delivered its updates.
    @MainActor func settle(until condition: () -> Bool) async {
        for _ in 0..<400 where !condition() {
            await withCheckedContinuation { turn in DispatchQueue.main.async { turn.resume() } }
        }
    }

    func fetchLiveVoiceV2Capabilities(environmentID: String) async throws -> LiveVoiceV2Capabilities {
        LiveVoiceV2Capabilities(features: features, transports: [.localStt], providers: [.local])
    }
    func createLiveVoiceV2Session(environmentID: String, request: LiveVoiceV2StartRequest) async throws -> LiveVoiceV2Started {
        if refusesCalls { throw GoatCoreError.rpcFailure(message: "refused") }
        lock.withLock { targets.append(request.targetRef) }
        return LiveVoiceV2Started(
            sessionID: "s", epoch: "e", scopeRevision: 1, acceptedFeatures: features,
            media: .localStt(format: .pcm16, sampleRateHz: 16_000), expiresAt: 1_900_000_000_000
        )
    }
    func openLiveVoiceV2Socket(environmentID: String, sessionID: String) async throws -> any LiveVoiceSocketChannel { OpenSocket() }
    func fetchLiveVoiceCapabilities(environmentID: String) async throws -> LiveVoiceCapabilitiesSnapshot { try await unattached.fetchLiveVoiceCapabilities(environmentID: environmentID) }
    func bargeInLiveVoiceSession(environmentID: String, sessionID: String, request: LiveVoiceBargeInRequest) async throws -> LiveVoiceBargeInResponse { try await unattached.bargeInLiveVoiceSession(environmentID: environmentID, sessionID: sessionID, request: request) }
    func stopLiveVoiceSession(environmentID: String, sessionID: String) async throws {}
    func fetchLiveVoiceByokProviders(environmentID: String) async throws -> LiveVoiceByokConfigSnapshot { try await unattached.fetchLiveVoiceByokProviders(environmentID: environmentID) }
    func saveLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider, apiKey: String) async throws -> LiveVoiceByokConfigSnapshot { try await unattached.saveLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider, apiKey: apiKey) }
    func removeLiveVoiceByokProviderKey(environmentID: String, provider: LiveVoiceByokProvider) async throws -> LiveVoiceByokConfigSnapshot { try await unattached.removeLiveVoiceByokProviderKey(environmentID: environmentID, provider: provider) }
    func updateLiveVoiceByokSettings(environmentID: String, settings: LiveVoiceSettings) async throws -> LiveVoiceByokConfigSnapshot { try await unattached.updateLiveVoiceByokSettings(environmentID: environmentID, settings: settings) }
    func fetchLiveVoiceByokProviderVoices(environmentID: String, provider: LiveVoiceByokProvider) async throws -> [LiveVoiceVoiceOption] { [] }
    func synthesizeLiveVoiceByokTts(environmentID: String, request: LiveVoiceTtsRequest) async throws -> Data { Data() }

    private struct Granted: VoicePermissionAuthorizing {
        func requestMicrophonePermission() async -> VoicePermissionStatus { .granted }
    }
    private final class OpenSocket: LiveVoiceSocketChannel, Sendable {
        private let pair = AsyncStream<LiveVoiceSocketEvent>.makeStream()
        var events: AsyncStream<LiveVoiceSocketEvent> { pair.stream }
        func sendText(_ text: String) async throws {}
        func sendBinary(_ data: Data) async throws {}
        func close(reason: String) async { pair.continuation.finish() }
    }
    private final class SilentAudio: LiveVoiceAudioSessionManaging {
        func activateFullDuplex(speakerEnabled: Bool, onEvent: @escaping @Sendable (LiveVoiceAudioEvent) -> Void) async throws {}
        func setMuted(_ muted: Bool) async {}
        func setSpeakerEnabled(_ enabled: Bool) async {}
        func enqueueDownlinkPcm16(_ data: Data, sampleRateHz: Int) async {}
        func cutAssistantPlayback() async {}
        func pauseForInterruption() async {}
        func deactivateAndTeardown(reason: LiveVoiceAudioTeardownReason) async {}
    }
}

extension Build23BotsChannelsVoiceTests {
    @discardableResult
    func makeBotModel(
        _ calls: Build23BotCalls = Build23BotCalls(), isConnected: Bool = true, outbox: GoatBotOutbox? = nil
    ) -> GoatBotFullViewModel {
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(calls: calls))
        if let outbox { model.outbox = outbox }
        let chat = GoatBotChat(id: "chat", title: "GOAT")
        model.bot = GoatBotFullBot(
            id: "env-mac::goat", name: "GOAT", machineName: "Mac", machineID: "env-mac", isConnected: isConnected, chats: [chat], isMain: true
        )
        model.chats = [chat]
        model.chatID = "chat"
        return model
    }

    func temporaryFolder() -> URL { URL.temporaryDirectory.appendingPathComponent("build23-\(UUID().uuidString)") }

    func settle(until condition: @escaping @MainActor () -> Bool) async {
        for _ in 0..<512 {
            if condition() { return }
            await Task.yield()
        }
    }

    func snapshot(_ threads: [ThreadSummary]) -> WorkspaceSnapshot {
        WorkspaceSnapshot(
            accountInitials: "G", activeMachine: nil, machines: [], bots: [], threads: threads, inboxItems: [], librarySections: []
        )
    }

    func thread(
        _ id: String, status: ThreadListStatus = .working, parent: String? = nil, sideChatOf: String? = nil, isArchived: Bool = false
    ) -> ThreadSummary {
        ThreadSummary(
            id: id, title: id, projectName: "goat", machineName: "Mac", previewText: "", runState: status.runState,
            unreadCount: 0, isPinned: false, isArchived: isArchived, isOwnedAgent: false,
            machineID: HostScopedThreadID.parse(id)?.environmentID ?? "", status: status, projectID: "p",
            sideChatOfThreadID: sideChatOf, parentThreadID: parent
        )
    }

    func project(_ lines: [[String: Any]]) -> GoatBotChatSnapshot {
        GoatBotPageProjection.project(
            pageJSON: LiveGoatCoreClientProjections.encodeJSON(["lines": lines]), activeMarkdownOverride: nil,
            botID: "env-mac::goat", chatID: "chat", canOperate: true
        )
    }

    static func slack(status: String) -> SettingsBotChannelConnection {
        LiveGoatCoreClient.parseBotChannelConnection(
            ["connectionId": "c1", "platform": "slack", "displayName": "Acme", "status": status], linkedUsersRaw: nil
        )!
    }
}
