import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 23, lane 2: Bot Home scope, bot approvals, channels and voice.
@MainActor
final class Build23BotsChannelsVoiceTests: XCTestCase {
    // MARK: - Bot Home work (I5)

    func testBotHomeWorkListsOnlyThreadsThisBotStarted() {
        let model = makeBotModel()
        model.syncWorkspaceContext(from: snapshot([
            thread("env-mac::direct", parent: "chat"),
            thread("env-mac::nested", parent: "direct"),
            thread("env-mac::side", parent: "chat", sideChatOf: "chat"),
            thread("env-mac::archived", parent: "chat", isArchived: true),
            thread("env-mac::unrelated"),
            thread("env-pc::elsewhere"),
        ]))
        XCTAssertEqual(model.homeWorkItems.map(\.id), ["env-mac::direct"])
    }

    func testBotHomeStillReportsANestedWorkerThatWaits() {
        let model = makeBotModel()
        model.syncWorkspaceContext(from: snapshot([
            thread("env-mac::direct", parent: "chat"),
            thread("env-mac::nested", status: .approval, parent: "direct"),
            thread("env-mac::unrelated", status: .approval),
        ]))
        let work = model.homeStatusLines(locale: Locale(identifier: "en")).filter { $0.kind == .work }
        XCTAssertEqual(work.map(\.text), ["1 waiting for your approval"])
        XCTAssertEqual(work.first?.action, .openThread("env-mac::nested"))
    }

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

    // MARK: - Session divider (I10)

    func testClearingTheSessionLeavesADivider() {
        let rows = project([
            ["type": "item.completed", "seq": 1, "item": ["type": "assistant_message", "id": "a1", "text": "Before"]],
            ["type": "session.cleared", "seq": 2, "reason": "bot_session_reset"],
            ["type": "item.completed", "seq": 3, "item": ["type": "assistant_message", "id": "a2", "text": "After"]],
        ]).rows
        XCTAssertEqual(rows.map(\.id), ["a1", "session_cleared:bot_session_reset:2", "a2"])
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

    // MARK: - Channels that change by themselves (I15, B7)

    func testAConnectionThatIsConnectingSettlesWithoutARefresh() async {
        var statuses = ["reconnecting", "connected"]
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: [Self.slack(status: statuses.removeFirst())]) })
        await model.refresh()
        XCTAssertEqual(model.recheckInterval, .seconds(2))
        var waits: [Duration] = []
        await model.followStatus { waits.append($0) }
        XCTAssertEqual(waits, [.seconds(2)], "It stops asking once the connection is up")
        guard case .available(_, let connections) = model.snapshot else { return XCTFail("The list went away") }
        XCTAssertEqual(connections.map(\.status), ["connected"])
    }

    func testTheOfflineNoticeClearsWhenTheComputerIsBack() async {
        var states: [SettingsBotChannelsSnapshot] = [
            .offline(computer: "Studio"), .offline(computer: "Studio"), .available(computer: "Studio", connections: []),
        ]
        let model = SettingsBotChannelsModel(load: { states.removeFirst() })
        await model.refresh()
        XCTAssertNotNil(model.notice)
        XCTAssertTrue(model.canRetry)
        await model.followStatus { _ in }
        XCTAssertNil(model.notice)
        XCTAssertTrue(states.isEmpty)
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

    func testChosenChannelsAndSlackToolsAreReadFromTheConnection() throws {
        let connection = try XCTUnwrap(LiveGoatCoreClient.parseBotChannelConnection([
            "connectionId": "c1", "platform": "slack", "displayName": "Acme", "status": "connected", "hasUserToken": true,
            "channelScope": "listed", "allowedScopeIds": ["C0AAAAAAAA"],
            "slackToolOptIns": ["members": true, "history": true, "historyChannelIds": ["C0BBBBBBBB"], "search": false],
        ], linkedUsersRaw: nil))
        XCTAssertEqual(connection.channelScope, SettingsBotChannelScope(isListed: true, channelIDs: ["C0AAAAAAAA"]))
        XCTAssertEqual(connection.toolOptIns, SettingsSlackToolOptIns(members: true, history: true, search: false, historyChannelIDs: ["C0BBBBBBBB"]))
        XCTAssertEqual(connection.hasUserToken, true)
        XCTAssertNil(Self.slack(status: "connected").channelScope, "An older computer says nothing, so nothing is offered")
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

    func testTheChannelsPageSpeaksKorean() {
        let ko = SettingsChannelsL10n(Locale(identifier: "ko")), en = SettingsChannelsL10n(Locale(identifier: "en"))
        XCTAssertEqual(ko("Test ping"), "핑 테스트")
        XCTAssertEqual(ko("Studio: Checking..."), "Studio: 확인 중...")
        XCTAssertEqual(ko("Slack did not answer the ping."), "Slack이(가) 핑에 응답하지 않았어요.")
        XCTAssertEqual(ko("socket_mode_refused"), "socket_mode_refused", "Words from the computer stay as they are")
        XCTAssertEqual(en("Test ping"), "Test ping")
    }

    // MARK: - Briefing days (I18)

    func testCustomBriefingDaysReadAsTheyAreAndATapChangesOneDay() {
        let en = Locale(identifier: "en"), ko = Locale(identifier: "ko")
        XCTAssertEqual(SettingsBotBriefingDays.summary([0, 2, 4], locale: en), "Tue, Thu, Sun")
        XCTAssertEqual(SettingsBotBriefingDays.summary([0, 2, 4], locale: ko), "화, 목, 일")
        XCTAssertEqual(SettingsBotBriefingDays.summary([1, 2, 3, 4, 5], locale: en), "Weekdays (Mon to Fri)")
        XCTAssertEqual(SettingsBotBriefingDays.summary([0, 1, 2, 3, 4, 5, 6], locale: ko), "매일")
        XCTAssertEqual(SettingsBotBriefingDays.toggling(1, in: [0, 2, 4]), [0, 1, 2, 4])
        XCTAssertEqual(SettingsBotBriefingDays.toggling(2, in: [0, 2, 4]), [0, 4])
    }

    // MARK: - Live voice (I1, B02, B04, B13)

    func testTheFirstCallToAComputerWaitsForTheNotice() async throws {
        let rig = Build23VoiceRig()
        let store = rig.makeStore()
        let host = UUID()
        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig, presenterID: host)
        XCTAssertTrue(store.awaitsStart)
        XCTAssertTrue(store.isPresentingCall(from: host))
        XCTAssertNil(store.controller, "Nothing listens before the notice is accepted")
        XCTAssertEqual(rig.startedTargets, [])

        await store.endAndDismiss()
        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig, presenterID: host)
        XCTAssertTrue(store.awaitsStart, "Cancel accepts nothing")
        await rig.waitUntil { store.noticeProvider != .loading }
        store.startAfterNotice()
        await rig.waitUntil { store.isConnected }
        XCTAssertEqual(rig.startedTargets, ["thread:thr-a"])
        await store.endAndDismiss()

        store.openOrResume(target: rig.bot, computerName: "Studio", client: rig, presenterID: host)
        XCTAssertFalse(store.awaitsStart, "The same computer does not ask twice")
        await rig.waitUntil { store.isConnected }
        await store.endAndDismiss()
        XCTAssertNotEqual(LiveVoiceNoticeView.notice(for: rig.bot), LiveVoiceNoticeView.notice(for: rig.thread))
    }

    func testACallFollowsTheOpenedThreadAndStaysMuted() async throws {
        let rig = Build23VoiceRig()
        rig.consent.accept(environmentID: "env-1")
        let store = rig.makeStore()
        store.openOrResume(target: rig.thread, computerName: "Studio", client: rig)
        await rig.waitUntil { store.isConnected }
        await store.controller?.setMuted(true)
        store.minimize()

        store.followOpenedThread(GoatThreadRef(environmentId: "env-1", threadId: "thr-b"))
        XCTAssertTrue(store.showsMinimizedPill, "The pill does not blink while the call moves")
        store.callDidGoIdle()
        XCTAssertNotNil(store.controller, "Moving is not ending")
        await rig.waitUntil { rig.startedTargets.count == 2 && store.isConnected }
        XCTAssertEqual(rig.startedTargets, ["thread:thr-a", "thread:thr-b"])
        XCTAssertEqual(store.threadID, "thr-b")
        XCTAssertTrue(store.isMuted, "Opening a thread must not open the microphone")
        XCTAssertFalse(store.isExpanded)

        store.followOpenedThread(GoatThreadRef(environmentId: "env-2", threadId: "thr-c"))
        XCTAssertTrue(store.awaitsStart, "Another computer needs its own start")
        XCTAssertTrue(store.showsMinimizedPill)
        XCTAssertNil(store.controller)
        XCTAssertEqual(rig.startedTargets.count, 2)
        await store.endAndDismiss()
    }

    func testABotCallStaysWithItsBot() async throws {
        let rig = Build23VoiceRig()
        rig.consent.accept(environmentID: "env-1")
        let store = rig.makeStore()
        store.openOrResume(target: rig.bot, computerName: "Studio", client: rig)
        await rig.waitUntil { store.isConnected }
        store.minimize()
        store.followOpenedThread(GoatThreadRef(environmentId: "env-1", threadId: "thr-b"))
        XCTAssertEqual(store.activeTarget, rig.bot)
        XCTAssertTrue(store.showsMinimizedPill)
        XCTAssertEqual(rig.startedTargets.count, 1)
        await store.endAndDismiss()
    }

    func testEndLeavesASummaryAndCallAgainStartsOver() async throws {
        let rig = Build23VoiceRig()
        rig.consent.accept(environmentID: "env-1")
        let store = rig.makeStore()
        store.openOrResume(target: rig.bot, computerName: "Studio", client: rig)
        await rig.waitUntil { store.isConnected }
        await store.endCall()
        XCTAssertNotNil(store.endedCall)
        XCTAssertNil(store.controller, "The microphone is released")
        XCTAssertFalse(store.isSessionActive)
        XCTAssertTrue(store.isExpanded)

        store.callAgain()
        XCTAssertNil(store.endedCall)
        await rig.waitUntil { store.isConnected }
        XCTAssertEqual(rig.startedTargets.count, 2)
        XCTAssertEqual(store.activeTarget, rig.bot)
        await store.endCall()
        await store.endAndDismiss()
        XCTAssertFalse(store.hasContent)
    }

    #if os(macOS)
    /// The bot chat only asks for the call: with the root overlay it runs in the app-wide store and outlives the chat.
    func testABotCallOutlivesItsChat() async throws {
        let rig = Build23VoiceRig()
        rig.consent.accept(environmentID: "env-1")
        let store = rig.makeStore()
        var handedOver = false
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 200), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: GoatBotLiveVoiceOverlayHost(
            presentation: GoatBotLiveVoicePresentation(target: rig.bot, computerName: "Studio"),
            client: rig, store: store, onDismiss: { handedOver = true }
        ))
        window.contentView?.layoutSubtreeIfNeeded()
        await rig.settle { handedOver }
        XCTAssertTrue(handedOver)
        await rig.waitUntil { store.isConnected }
        store.minimize()
        window.contentView = nil
        window.close()
        await rig.settle { false }
        XCTAssertTrue(store.isSessionActive)
        XCTAssertTrue(store.showsMinimizedPill)
        await store.endAndDismiss()
    }
    #endif

    func testTheLiveCallSpeaksKorean() {
        let ko = LiveVoiceL10n(Locale(identifier: "ko")), en = LiveVoiceL10n(Locale(identifier: "en"))
        let states: [LiveVoiceV2SessionPhase] = [.connecting, .listening, .thinking, .speaking, .reconnecting, .error]
        for english in states.map(\.displayLabel) + ["Muted", "Waiting for your OK", "Approve", "Decline", "Type", "Open thread", "Show all"]
            + [rigNotice(bot: true), rigNotice(bot: false)] {
            XCTAssertNotEqual(ko(english), english)
            XCTAssertEqual(en(english), english)
        }
    }

    private func rigNotice(bot: Bool) -> String {
        LiveVoiceNoticeView.notice(for: LiveVoiceV2Target(environmentID: "e", threadID: "t", botID: bot ? "b" : nil))
    }

    // MARK: - Bot dictation (I2)

    func testWordsDictatedForAClosedBotChatWaitForIt() {
        let model = makeBotModel()
        model.composerText = "Please"
        let screen = Flag()
        let endpoint = model.dictationEndpoint { _ in screen.isOn }
        XCTAssertEqual(endpoint.read()?.text, "Please")
        endpoint.commit("Please deploy", 13)
        XCTAssertEqual(model.composerText, "Please deploy")

        screen.isOn = false
        endpoint.commit("Please deploy now", 17)
        XCTAssertEqual(model.composerText, "Please deploy", "Nobody sees this box")
        let reopened = makeBotModel()
        reopened.takeDictatedDraft()
        XCTAssertEqual(reopened.composerText, "Please deploy now")
        model.takeDictatedDraft()
        XCTAssertEqual(model.composerText, "Please deploy", "The words arrive once")
    }
}

// MARK: - Fixtures

@MainActor
private final class Flag { var isOn = true }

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
