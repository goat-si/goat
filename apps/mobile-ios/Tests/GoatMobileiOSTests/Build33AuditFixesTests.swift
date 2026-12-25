import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane 8: a bot's notification, resetting a computer's theme, text for a remote page, and a pasted secret.
@MainActor
final class Build33AuditFixesTests: XCTestCase {
    private typealias Base = Build31BotThreadRoutingTests

    override func setUp() async throws { forgetAskedChat() }
    override func tearDown() async throws { forgetAskedChat() }

    private func forgetAskedChat() {
        let store = BotChatTabSelectionStore.shared
        if let pending = store.pending { store.finish(pending.id) }
    }

    // MARK: - P1-8: a request that finishes late closes only the sheet it started in

    func testAFinishedRequestClosesOnlyItsOwnSheet() {
        let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "t")
        let target = GoatPullRequestTarget(environmentId: "mac-studio", projectId: "goat", repository: "goat-si/goat", number: 1, host: "github.com")
        for page in [GoatRoute.gitCommit(thread), .pullRequestEdit(GoatPullRequestEditParams(target: target, field: .title))] {
            let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
            navigator.path = [.thread(.existing(thread))]
            navigator.presentations = [GoatPresentedLayer(root: page)]
            let first = navigator.topSheet
            navigator.goBack()
            navigator.close(page, in: first)
            XCTAssertEqual(navigator.path, [.thread(.existing(thread))], "the page below stays")

            navigator.presentations = [GoatPresentedLayer(root: page)]
            navigator.close(page, in: first)
            XCTAssertEqual(navigator.presentations.count, 1, "the sheet was opened again, with new text")

            navigator.close(page, in: navigator.topSheet)
            XCTAssertTrue(navigator.presentations.isEmpty, "its own sheet closes")
        }
    }

    // MARK: - P1-1: a bot's notification opens the chat it came from

    private func open(_ link: GoatDeepLink) -> WorkspaceViewModel {
        let workspace = Base.workspace()
        XCTAssertTrue(workspace.navigator.openFromOutside(link))
        return workspace
    }

    func testAPushAboutABotsReplyOpensThatChat() throws {
        for kind in ["bot_reply", "goat-bot-attention"] {
            forgetAskedChat()
            let link = try XCTUnwrap(GoatDeepLink.fromNotificationUserInfo([
                "kind": kind, "environmentId": Base.studio, "botId": "bot-main", "threadId": Base.tab,
            ]))
            XCTAssertEqual(open(link).navigator.path, [Base.goatChat], kind)
            XCTAssertEqual(
                BotChatTabSelectionStore.shared.pending?.conversation,
                BotConversation(botID: "bot-main", machineID: Base.studio, threadID: Base.tab), "\(kind) names the second chat"
            )
        }
    }

    func testAnAlertAboutABotsReplyOpensThatChat() {
        let alert = HostPhoneAlertEvent(
            environmentID: Base.studio, eventID: "evt", kind: .botReply, threadID: Base.tab, botID: "bot-main"
        )
        XCTAssertEqual(open(alert.deepLink).navigator.path, [Base.goatChat])
        XCTAssertEqual(BotChatTabSelectionStore.shared.pending?.conversation.threadID, Base.tab)
    }

    /// Right after a cold start the phone does not know its bots yet, so the link waits for them like any other thread link.
    func testAPushAboutABotsReplyWaitsForTheBotsAfterAColdStart() throws {
        let link = try XCTUnwrap(GoatDeepLink.fromNotificationUserInfo([
            "kind": "bot_reply", "environmentId": Base.studio, "botId": "bot-main", "threadId": Base.tab,
        ]))
        XCTAssertTrue(Base.workspace(nil).awaitsBots(of: link))
    }

    func testAPushAboutABotWithoutAThreadOpensTheBot() throws {
        let link = try XCTUnwrap(GoatDeepLink.fromNotificationUserInfo(["kind": "bot_reply", "environmentId": Base.studio, "botId": "bot-main"]))
        XCTAssertEqual(open(link).navigator.path, [Base.goatChat])
        XCTAssertNil(BotChatTabSelectionStore.shared.pending)
    }

    // MARK: - P1-7: the theme is reset on the active computer

    private static let first = "env-b33-first"
    private static let second = "env-b33-second"

    private func twoComputers() async throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, service: LiveHostAppearanceService) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.b33l8.\(UUID().uuidString)")
        let ids = [Self.first, Self.second]
        store.savePairedMachines(ids.map { id in
            PersistedPairedMachineRecord(
                environmentID: id, nodeID: "node-\(id)", displayName: id, remoteNoisePubB64: "bm9pc2VwdWI=",
                relays: ["https://relay.example"], direct: [], hostAddress: "\(id).local", routeKindRaw: "penRelay"
            )
        })
        let client = LiveGoatCoreClient(
            bridge: bridge, machineStore: store, botSettingsHostStatusWaitTimeoutNanoseconds: 200_000_000, enableNetworkMonitor: false
        )
        client.workspaceBurstCoalesceNanoseconds = 0
        for id in ids {
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: id, socketID: "sock-\(id)", state: "connected", detail: nil)], hasMore: false
            ))
            await client.waitForDrainIdle()
            bridge.emitInboundFrame(environmentID: id, socketID: "sock-\(id)", rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello", "environmentId": id, "label": id, "trustLevel": "owner",
                "scopes": ["orchestration:read", "orchestration:operate", "settings:write"],
            ] as [String: Any]))
            await client.waitForDrainIdle()
        }
        bridge.rpcResponder = { method, _ in
            (true, method == "read_appearance" ? #"{"appearance":{"themeId":"ocean","environmentTheme":{"id":"ocean"},"layout":null}}"# : "{}", nil)
        }
        let service = LiveHostAppearanceService(
            client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            machines: { ids.map { SettingsMachineRecord(id: $0, label: $0, status: .online) } }
        )
        return (client, bridge, service)
    }

    private func asked(_ method: String, _ bridge: FakeNativeClientBridge) -> [String] {
        bridge.recordedRPCs.filter { $0.method == method }.map(\.environmentID)
    }

    func testResetGoesToTheActiveComputerAndNotTheFirstOne() async throws {
        let (client, bridge, service) = try await twoComputers()
        _ = try await client.selectMachine(id: Self.second)
        let model = SettingsAppearancePageModel(
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()), hostAppearanceServing: service
        )
        await model.loadHostAppearance()
        XCTAssertTrue(model.showsAgentThemeReset)
        await model.resetAgentTheme()
        XCTAssertNil(model.resetErrorMessage)
        XCTAssertEqual(asked("update_appearance", bridge), [Self.second])
        XCTAssertEqual(Set(asked("read_appearance", bridge)), [Self.second], "the page shows the look of the same computer")
    }

    /// The phone can move to another computer by itself while the page is open. Reset still means the look on the page.
    func testResetGoesToTheComputerThePageShows() async throws {
        let (client, bridge, service) = try await twoComputers()
        _ = try await client.selectMachine(id: Self.second)
        _ = await service.current()
        _ = try await client.selectMachine(id: Self.first)
        try await service.resetToDefaultThrowing()
        XCTAssertEqual(asked("update_appearance", bridge), [Self.second])
        _ = await service.current()
        XCTAssertEqual(asked("read_appearance", bridge).last, Self.first, "the page then follows the active computer again")
    }

    // MARK: - P2-6: text the remote page did not get comes back

    private func controlledBrowser() async throws -> (RemoteBrowserViewModel, PreviewRemoteBrowserService) {
        let service = PreviewRemoteBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thr-b33", sleep: { _ in await Task.yield() })
        await model.load()
        await waitUntilPolled("first frame") { model.frame != nil }
        let granted = await model.takeControl()
        XCTAssertTrue(granted)
        return (model, service)
    }

    func testTextThatCouldNotBeSentReturnsToTheField() async throws {
        let (model, service) = try await controlledBrowser()
        await service.setOffline(true)
        model.textDraft = "hello"
        model.sendText()
        XCTAssertEqual(model.textDraft, "", "the field empties at once")
        await model.drainInputQueue()
        XCTAssertEqual(model.textDraft, "hello")
    }

    func testUnsentTextsKeepTheirOrderBeforeWhatWasTypedSince() async throws {
        let (model, service) = try await controlledBrowser()
        await service.setOffline(true)
        model.textDraft = "one "
        model.sendText()
        model.textDraft = "two "
        model.sendText()
        model.textDraft = "three"
        await model.drainInputQueue()
        XCTAssertEqual(model.textDraft, "one two three")
    }

    func testTextForATabThatWasLeftReturnsToTheField() async throws {
        let (model, service) = try await controlledBrowser()
        await service.setPausesInput(true)
        model.reload()
        await waitUntilPolled("held reload") { await service.pausedInputCount() == 1 }
        model.textDraft = "hello"
        model.sendText()
        model.selectTab(model.tabs[1].id)
        await service.setPausesInput(false)
        await service.resumeInputs()
        await model.drainInputQueue()
        let sent = await service.recordedInputs().map(\.event)
        XCTAssertEqual(sent, [.reload(ignoreCache: nil)])
        XCTAssertEqual(model.textDraft, "hello")
    }

    /// Enter alone would submit the form without the text.
    func testEnterIsNotPressedWhenItsTextWasNotSent() async throws {
        let service = RefusingTextService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thr-b33", sleep: { _ in await Task.yield() })
        await model.load()
        await waitUntilPolled("first frame") { model.frame != nil }
        _ = await model.takeControl()
        model.textDraft = "hello"
        model.pressKey(.enter)
        await model.drainInputQueue()
        let refused = await service.base.recordedInputs().map(\.event)
        XCTAssertEqual(refused, [], "control stays, but the key belongs to the text")
        XCTAssertEqual(model.textDraft, "hello")
        model.teardown()
    }

    func testSentTextDoesNotReturn() async throws {
        let (model, service) = try await controlledBrowser()
        model.textDraft = "hello"
        model.sendText()
        await model.drainInputQueue()
        let sent = await service.recordedInputs().map(\.event)
        XCTAssertEqual(sent, [.text("hello")])
        XCTAssertEqual(model.textDraft, "")
    }

    // MARK: - P2-7: spaces belong to a secret

    func testASecretIsSentWithItsSpaces() {
        var form = SecretRequestForm()
        form.value = " pass word "
        XCTAssertEqual(form.submission(.value).value, " pass word ")
        form.username = "jun"
        XCTAssertEqual(form.submission(.login).password, " pass word ")
        form.value = " 123456 "
        XCTAssertEqual(form.submission(.code).value, "123456", "a one-time code has no spaces around it")
    }
}

/// Refuses text while the connection and the control stay.
private actor RefusingTextService: RemoteBrowserServiceProtocol {
    nonisolated let base = PreviewRemoteBrowserService()

    nonisolated func sessionStates() -> AsyncStream<RemoteBrowserSessionState> { base.sessionStates() }
    func capabilities() async throws -> RemoteBrowserCapabilities { try await base.capabilities() }
    func liveAccess(surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess { try await base.liveAccess(surface: surface) }
    func listTabs(threadId: String) async throws -> [RemoteBrowserTab] { try await base.listTabs(threadId: threadId) }
    nonisolated func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]> { base.tabUpdates(threadId: threadId) }
    nonisolated func frames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent> {
        base.frames(surface: surface, threadId: threadId, tabId: tabId)
    }
    nonisolated func controlUpdates(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserControlState?> {
        base.controlUpdates(surface: surface, threadId: threadId, tabId: tabId)
    }
    func takeControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? {
        try await base.takeControl(surface: surface, threadId: threadId, tabId: tabId)
    }
    func releaseControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? {
        try await base.releaseControl(surface: surface, threadId: threadId, tabId: tabId)
    }
    func sendInput(
        surface: RemoteBrowserSurface, threadId: String, tabId: String?, event: RemoteBrowserInputEvent, session: UInt64?
    ) async throws -> UInt64 {
        if case .text = event { throw GoatCoreError.rpcFailure(message: "Refused.") }
        return try await base.sendInput(surface: surface, threadId: threadId, tabId: tabId, event: event, session: session)
    }
    func navigate(threadId: String, tabId: String?, url: String) async throws -> RemoteBrowserControlState? {
        try await base.navigate(threadId: threadId, tabId: tabId, url: url)
    }
    func stopBrowserControl(surface: RemoteBrowserSurface, reason: String) async throws {
        try await base.stopBrowserControl(surface: surface, reason: reason)
    }
}
