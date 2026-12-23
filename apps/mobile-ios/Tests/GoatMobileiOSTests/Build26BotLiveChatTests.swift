import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26, lane 10: a bot chat that shows the reply as it is written and never stays on Thinking (audit B1 to B5).
/// These go through the live client, and through the real screen where the screen is what was missing.
@MainActor
final class Build26BotLiveChatTests: XCTestCase {
    // MARK: - The reply shows while it is written (B1)

    #if os(macOS)
    func testAReplyShowsWhileItIsWritten() async throws {
        for relayed in [false, true] {
            let host = try await Build26LiveHost(relayed: relayed)
            host.lines = [host.userLine, host.runStarted]
            let model = host.model(), screen = host.screen(model)
            await expect("relayed=\(relayed)") { model.rows.map(\.text) == ["Hello"] }
            XCTAssertEqual(host.bridge.activeSurfaces.last, .thread(environmentID: "env-home", threadID: "bot-chat"), "relayed=\(relayed)")

            host.write("Good ", at: 0)
            host.write("morning", at: 5)
            await expect("relayed=\(relayed): \(model.rows.map(\.text))") { model.rows.last?.text == "Good morning" }
            XCTAssertEqual(model.rows.last?.isStreaming, true)
            XCTAssertEqual(model.liveStatus, .working)

            screen.close()
            await expect("relayed=\(relayed): leaving gives the surface back") { host.bridge.activeSurfaces.last == .workspace }
        }
    }

    /// Rust forgets the text of a chat that is left, so what it has after a return starts in the middle.
    func testAReplyIsWholeAgainAfterComingBack() async throws {
        let host = try await Build26LiveHost(relayed: true)
        host.lines = [host.userLine, host.runStarted]
        let model = host.model(), first = host.screen(model)
        await expect { model.rows.map(\.text) == ["Hello"] }
        host.emit(#"{"type":"thread_caught_up","subId":"sub-7","threadId":"bot-chat"\#(host.machine)}"#)
        host.write("One two ", at: 0)
        await expect { model.rows.last?.text == "One two " }
        first.close()
        await expect { host.bridge.activeSurfaces.last == .workspace }
        host.write("three ", at: 8)

        let shown = Build24Box<[String]>([]), readsBefore = host.reads
        let second = host.screen(model)
        defer { second.close() }
        await expect { host.bridge.activeSurfaces.last != .workspace }
        host.bridge.markdownOverride = "four "
        host.write("four ", at: 14)
        // That one can come before the chat listens again. This one does not.
        await expect { host.reads > readsBefore }
        host.write("five ", at: 19)
        await expect("Nobody asked for the missing start") {
            shown.value.append(contentsOf: model.rows.filter { $0.kind == .bot }.map(\.text))
            return host.bridge.rawFramesSent.contains { $0.text.contains("resync_item") }
        }
        let ask = LiveGoatCoreClientProjections.parseJSONObject(host.bridge.rawFramesSent.last { $0.text.contains("resync_item") }?.text)
        XCTAssertEqual(ask?["subId"] as? String, "sub-7")
        XCTAssertEqual(ask?["itemId"] as? String, "item-1")

        host.write("One two three four five ", at: 0)
        host.write("six", at: 24)
        await expect("The whole reply did not come") {
            shown.value.append(contentsOf: model.rows.filter { $0.kind == .bot }.map(\.text))
            return model.rows.last?.text == "One two three four five six"
        }
        XCTAssertFalse(shown.value.contains { !$0.hasPrefix("One two ") }, "A reply never starts in the middle: \(shown.value)")
        XCTAssertEqual(model.rows.filter { $0.kind == .bot }.count, 1)
    }
    #endif

    // MARK: - A busy turn (B2)

    func testDenseEventsDoNotKeepThePageFromArriving() async throws {
        let host = try await Build26LiveHost(relayed: true)
        host.lines = [host.userLine, host.runStarted]
        _ = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
        let snapshots = Build24Box<[GoatBotChatSnapshot]>([])
        let stream = host.client.goatBotChatEvents(botID: host.botID, chatID: "bot-chat")
        let reader = Task { for try await event in stream { if case .snapshot(let snapshot) = event { snapshots.value.append(snapshot) } } }
        defer { reader.cancel() }

        host.pageDelay = 0.3
        var duringTraffic = 0
        for step in 0..<40 {
            host.append(#""type":"item.completed","runId":"run-1","item":{"id":"tool-\#(step)","type":"command_execution","command":"make"}"#)
            // discipline-allow: test-fixed-sleep the traffic itself: an event every 50 ms
            try await Task.sleep(for: .milliseconds(50))
            duringTraffic = snapshots.value.count
        }
        XCTAssertGreaterThanOrEqual(duringTraffic, 2, "Two seconds of events every 50 ms held back every page")
        host.append(#""type":"run.finished","runId":"run-1","outcome":"completed""#)
        await settle { snapshots.value.last?.turnRunning == false }
        XCTAssertEqual(snapshots.value.last?.turnRunning, false, "The last event is never left out")
        XCTAssertEqual(host.mostReadsAtOnce, 1)
    }

    // MARK: - An event while the chat opens (B3)

    func testATurnThatEndsWhileTheChatOpensDoesNotStayOnThinking() async throws {
        for relayed in [false, true] {
            let host = try await Build26LiveHost(relayed: relayed)
            host.lines = [host.userLine, host.runStarted]
            let ended = Build24Box(false)
            host.onCall = { method in
                // The page is in; the chat still waits for the bot's proposals, or for its briefing behind a Hub.
                guard method == (relayed ? "proactive_action" : "list_bot_proposals"), !ended.value else { return }
                ended.value = true
                host.append(#""type":"run.finished","runId":"run-1","outcome":"completed""#)
            }
            let model = host.model()
            await settle { ended.value && model.loadPhase == .loaded && !model.turnRunning }
            XCTAssertTrue(ended.value, "relayed=\(relayed)")
            XCTAssertFalse(model.turnRunning, "relayed=\(relayed)")
            XCTAssertNil(model.liveStatus, "relayed=\(relayed)")
            model.cancelAllTasks()
        }
    }

    // MARK: - A running tool is work (B4)

    func testARunningToolShowsAsWorkingUntilItCompletes() async throws {
        for relayed in [false, true] {
            let host = try await Build26LiveHost(relayed: relayed)
            host.lines = [host.userLine, host.runStarted]
            host.append(#""type":"item.completed","runId":"run-1","item":{"id":"why-1","type":"reasoning","text":"Look"}"#)
            var chat = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
            XCTAssertEqual(chat.liveStatus, .thinking)

            host.emit(#"{"type":"item_started","subId":"s","threadId":"bot-chat"\#(host.machine),"item":{"id":"tool-1","runId":"run-1","type":"command_execution","command":"make"}}"#)
            chat = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
            XCTAssertEqual(chat.liveStatus, .working, "relayed=\(relayed)")
            guard case .steps(let line)? = chat.activityPlacement.trailing else { return XCTFail("relayed=\(relayed): no step for the tool") }
            XCTAssertEqual(line.steps.last?.id, "tool-1")
            XCTAssertEqual(line.steps.last?.state, .running)

            host.append(#""type":"item.completed","runId":"run-1","item":{"id":"tool-1","type":"command_execution","command":"make"}"#)
            host.append(#""type":"item.completed","runId":"run-1","item":{"id":"why-2","type":"reasoning","text":"Next"}"#)
            chat = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
            XCTAssertEqual(chat.liveStatus, .thinking, "relayed=\(relayed): the tool is done")
        }
    }

    // MARK: - A long turn (B5)

    func testALongTurnStaysBusyAfterItsStartLeftThePage() async throws {
        for relayed in [false, true] {
            let host = try await Build26LiveHost(relayed: relayed)
            host.lines = [host.userLine, host.runStarted]
            for step in 0..<150 {
                host.lines.append(host.line(#""type":"item.completed","runId":"run-1","item":{"id":"tool-\#(step)","type":"command_execution","command":"make"}"#))
            }
            host.pageLimit = 100
            host.card(#""status":"running","activeRunId":"run-1""#)
            var chat = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
            XCTAssertTrue(chat.turnRunning, "relayed=\(relayed)")
            XCTAssertEqual(chat.liveStatus, .working, "relayed=\(relayed)")

            // The page can be ahead of the card. The end of the run is on it, so the old card does not count.
            host.lines.append(host.line(#""type":"run.finished","runId":"run-1","outcome":"completed""#))
            chat = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
            XCTAssertFalse(chat.turnRunning, "relayed=\(relayed)")
            host.card(#""status":"idle""#)
            chat = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
            XCTAssertFalse(chat.turnRunning, "relayed=\(relayed)")
        }
    }

    /// Work the bot left running, a queued message or a computer that stopped writing is no turn. Only the host's own word counts.
    func testOnlyARunMakesAFinishedChatBusy() async throws {
        for relayed in [false, true] {
            let host = try await Build26LiveHost(relayed: relayed)
            host.lines = [host.userLine, host.runStarted, host.line(#""type":"run.finished","runId":"run-1","outcome":"completed""#)]
            for card in [
                #""status":"idle","activeBackgroundProcesses":[{"id":"p1","command":"make","mode":"completion"}]"#,
                #""status":"queued""#,
                #""status":"running","activeRunId":"run-2","fenced":{"kind":"write_failed"}"#,
            ] {
                host.card(card)
                let chat = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
                XCTAssertFalse(chat.turnRunning, "relayed=\(relayed) \(card)")
                XCTAssertNil(chat.liveStatus, "relayed=\(relayed) \(card)")
            }
            host.card(#""status":"running","activeRunId":"run-2""#)
            let chat = try await host.client.goatBotLoadChat(botID: host.botID, chatID: "bot-chat")
            XCTAssertTrue(chat.turnRunning, "relayed=\(relayed)")
        }
    }

    /// The reply starts while the chat still waits for the bot's proposals, after its page said Thinking.
    func testAReplyThatStartsDuringAReadIsWorking() async throws {
        let host = try await Build26LiveHost(relayed: false)
        host.lines = [host.userLine, host.runStarted]
        host.client.focusThreadSurface(threadID: "bot-chat", machineID: "env-home")
        let written = Build24Box(false)
        host.onCall = { method in
            guard method == "list_bot_proposals", !written.value else { return }
            written.value = true
            host.write("Good", at: 0)
        }
        let model = host.model()
        await expect { model.rows.last?.text == "Good" }
        XCTAssertEqual(model.liveStatus, .working)
        model.cancelAllTasks()
    }

    /// The agent paused before the person came back, so no further piece would show that text is missing.
    func testAPausedReplyIsAskedForAfterComingBack() async throws {
        let host = try await Build26LiveHost(relayed: true)
        host.lines = [host.userLine, host.runStarted]
        host.client.focusThreadSurface(threadID: "bot-chat", machineID: "env-home")
        let model = host.model()
        await expect { model.streamTask != nil }
        host.emit(#"{"type":"thread_caught_up","subId":"sub-7","threadId":"bot-chat"\#(host.machine)}"#)
        host.write("One ", at: 0)
        await expect { model.rows.last?.text == "One " }
        model.cancelAllTasks()
        let readsBefore = host.reads
        model.resumeStreamingIfNeeded()
        await expect { host.reads > readsBefore }
        await expect("Nobody asked for the text") { host.bridge.rawFramesSent.contains { $0.text.contains("resync_item") && $0.text.contains("item-1") } }
        model.cancelAllTasks()
    }

    /// Pull to refresh while the chat still loads: each load keeps what arrived for it.
    func testTwoLoadsAtOnceLoseNoEvent() async throws {
        let host = try await Build26LiveHost(relayed: false)
        host.lines = [host.userLine, host.runStarted]
        host.pageDelay = 0.3
        let client = host.client, botID = host.botID
        let one = Task { try await client.goatBotLoadChat(botID: botID, chatID: "bot-chat") }
        await expect { host.reads == 1 }
        let two = Task { try await client.goatBotLoadChat(botID: botID, chatID: "bot-chat") }
        _ = try await one.value
        let first = client.goatBotChatEvents(botID: botID, chatID: "bot-chat")
        let firstReader = Task { for try await _ in first {} }
        _ = try await two.value
        host.append(#""type":"run.finished","runId":"run-1","outcome":"completed""#)
        firstReader.cancel()
        let snapshots = Build24Box<[GoatBotChatSnapshot]>([])
        let second = client.goatBotChatEvents(botID: botID, chatID: "bot-chat")
        let reader = Task { for try await event in second { if case .snapshot(let snapshot) = event { snapshots.value.append(snapshot) } } }
        defer { reader.cancel() }
        await expect("The end of the turn went to the other load") { snapshots.value.last?.turnRunning == false }
    }

    /// Two reads of the same page share one request, so a refresh can get a page from before it was asked for.
    func testARefreshDuringAReadDoesNotKeepAnOldPage() async throws {
        for relayed in [false, true] {
            let host = try await Build26LiveHost(relayed: relayed)
            host.lines = [host.userLine, host.runStarted]
            let client = host.client, botID = host.botID
            _ = try await client.goatBotLoadChat(botID: botID, chatID: "bot-chat")
            let first = client.goatBotChatEvents(botID: botID, chatID: "bot-chat")
            let firstReader = Task { for try await _ in first {} }
            host.pageDelay = 0.4
            let readsBefore = host.reads
            host.append(#""type":"item.completed","runId":"run-1","item":{"id":"tool-1","type":"command_execution","command":"make"}"#)
            await expect { host.reads == readsBefore + 1 }
            host.append(#""type":"run.finished","runId":"run-1","outcome":"completed""#)
            let refreshed = try await client.goatBotLoadChat(botID: botID, chatID: "bot-chat")
            XCTAssertTrue(refreshed.turnRunning, "relayed=\(relayed): the page is from before the end")
            let snapshots = Build24Box<[GoatBotChatSnapshot]>([])
            let second = client.goatBotChatEvents(botID: botID, chatID: "bot-chat")
            firstReader.cancel()
            let reader = Task { for try await event in second { if case .snapshot(let snapshot) = event { snapshots.value.append(snapshot) } } }
            await expect("relayed=\(relayed): the chat stays busy") { snapshots.value.last?.turnRunning == false }
            reader.cancel()
        }
    }

    private func expect(_ message: String = "", line: UInt = #line, _ condition: () -> Bool) async {
        await settle(condition)
        XCTAssertTrue(condition(), message, line: line)
    }

    private func settle(_ condition: () -> Bool) async {
        // discipline-allow: test-fixed-sleep polls for the condition, five seconds at most
        for _ in 0..<500 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
    }
}

/// A computer with one bot, paired itself or reached through a Hub. Reply text passes only for the thread on screen, as Rust
/// decides it (crates/goat2-client-core/src/pipeline/runtime/mod.rs, is_thread_visible).
final class Build26LiveHost: @unchecked Sendable {
    let bridge = FakeNativeClientBridge()
    let client: LiveGoatCoreClient
    let botID = "env-home::goat"
    let relayed: Bool
    private let lock = NSLock()
    private var stored: [String] = []
    private var seq = 0
    private var revision: UInt64 = 0
    private var readsNow = 0
    private var readsPeak = 0
    private var readsTotal = 0
    private var socket = ""
    private let delay = Build24Box(0.0)
    private let limit = Build24Box(1_000)
    private let called = Build24Box<@Sendable (String) -> Void>({ _ in })

    var lines: [String] {
        get { lock.withLock { stored } }
        set { lock.withLock { stored = newValue } }
    }
    var pageDelay: Double { get { delay.value } set { delay.value = newValue } }
    var pageLimit: Int { get { limit.value } set { limit.value = newValue } }
    var onCall: @Sendable (String) -> Void { get { called.value } set { called.value = newValue } }
    var mostReadsAtOnce: Int { lock.withLock { readsPeak } }
    var reads: Int { lock.withLock { readsTotal } }
    private var transport: String { relayed ? "env-hub" : "env-home" }
    /// Frames of a relayed thread name its computer.
    var machine: String { relayed ? #","machine":{"nodeId":"env-home","name":"Home"}"# : "" }
    var userLine: String { line(#""type":"input.accepted","inputId":"in-1","startsRun":true,"from":{"kind":"user"},"text":"Hello""#) }
    var runStarted: String { line(#""type":"run.started","runId":"run-1","inputIds":["in-1"]"#) }

    init(relayed: Bool) async throws {
        self.relayed = relayed
        let transport = relayed ? "env-hub" : "env-home"
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: transport, nodeID: "node-1", displayName: "Studio",
                remoteNoisePubB64: Data(repeating: 0x24, count: 32).base64EncodedString(), relays: ["https://relay.example.test"], direct: [],
                hostAddress: "", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        bridge.openSocketHandler = { environmentID, request, _ in
            NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: environmentID, socketID: request.socketID, state: "connected", detail: nil)], hasMore: false
            )
        }
        client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: store, reconnectBaseDelaySeconds: 60, reconnectMaxDelaySeconds: 60, enableNetworkMonitor: false
        )
        bridge.rpcResponder = { [weak self] method, _ in self?.answer(method) ?? (true, "{}", nil) }
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()
        socket = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv[transport] })
        let pool = relayed
            ? #","poolOwner":{"v":1,"phase":"ready","clusterId":"cl-1","nodeId":"env-home","generation":"1","rosterRevision":"1","roster":{"main":"goat"}},"poolMain":{"nodeId":"env-home","botId":"goat"}"# : ""
        emit(#"{"type":"host_status","subId":"hs","botProposals":true\#(pool)}"#)
        let profile: [String: Any] = ["botId": "goat", "name": "GOAT Bot", "role": "main", "sessionThreadId": "bot-chat"]
        if relayed {
            client.frames.botSettings.replaceRemoteHubBotProfiles(transportEnvironmentID: transport, hubNodeID: "env-home", botObjects: [profile])
        } else {
            emit(LiveGoatCoreClientProjections.encodeJSON(["type": "bot_changed", "subId": "c", "bot": profile]))
        }
        await client.waitForDrainIdle()
    }

    private func answer(_ method: String) -> (ok: Bool, resultJSON: String?, error: String?) {
        onCall(method)
        guard method == "read_page" else { return (true, method == "list_bot_proposals" ? #"{"proposals":[]}"# : "{}", nil) }
        let page = lock.withLock { () -> [String] in
            readsNow += 1
            readsTotal += 1
            readsPeak = max(readsPeak, readsNow)
            return Array(stored.suffix(limit.value))
        }
        // discipline-allow: test-fixed-sleep a slow computer, which is what the test is about
        if pageDelay > 0 { Thread.sleep(forTimeInterval: pageDelay) }
        lock.withLock { readsNow -= 1 }
        return (true, #"{"hasMore":false,"lines":[\#(page.joined(separator: ","))]}"#, nil)
    }

    func line(_ body: String) -> String {
        let number = lock.withLock { () -> Int in seq += 1; return seq }
        return #"{"seq":\#(number),"at":"2026-12-23T03:00:00Z",\#(body)}"#
    }

    /// Writes a line to the log and tells the phone, as the host does.
    func append(_ body: String) {
        let line = line(body)
        lock.withLock { stored.append(line) }
        emit(#"{"type":"thread_event","subId":"s","threadId":"bot-chat"\#(machine),"line":\#(line)}"#)
    }

    /// The chat's card as of the newest line.
    func card(_ body: String) {
        let applied = lock.withLock { seq }
        emit(#"{"type":"card_changed","subId":"c","card":{"id":"bot-chat","title":"GOAT","kind":"bot","updatedAt":"2026-12-23T03:00:00Z","appliedSeq":\#(applied)\#(machine),\#(body)}}"#)
    }

    func emit(_ frame: String) { bridge.emitInboundFrame(environmentID: transport, socketID: socket, rawJSON: frame) }

    func write(_ text: String, at offset: UInt64, item: String = "item-1", isFinal: Bool = false) {
        guard bridge.activeSurfaces.last == .thread(environmentID: "env-home", threadID: "bot-chat") else { return }
        let next = lock.withLock { () -> UInt64 in revision += 1; return revision }
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.threadDeltaAvailable(
                environmentID: "env-home", threadID: "bot-chat", revision: next, itemID: item, offsetUTF16: offset, text: text, isFinal: isFinal
            )], hasMore: false
        ))
    }

    @MainActor
    func model() -> GoatBotFullViewModel {
        let model = GoatBotFullViewModel(service: ClientGoatBotFullService(client: client))
        model.deferHomeLoad = true
        let bot = GoatBotFullBot(
            id: botID, name: "GOAT Bot", machineName: "Home", machineID: "env-home", isConnected: true,
            chats: [GoatBotChat(id: "bot-chat", title: "GOAT Bot")], chatTabsSupported: false, isMain: true, acceptsAttachments: true
        )
        model.bots = [bot]
        model.open(bot: bot)
        return model
    }

    #if os(macOS)
    @MainActor
    func screen(_ model: GoatBotFullViewModel) -> Build26LiveScreen { Build26LiveScreen(model) }
    #endif
}

#if os(macOS)
/// The chat on a window of its own, hosted once: a second host that goes away would end the chat's work.
@MainActor
final class Build26LiveScreen {
    private let window: NSWindow

    init(_ model: GoatBotFullViewModel) {
        _ = NSApplication.shared
        window = NSWindow(contentRect: CGRect(x: -2000, y: -2000, width: 390, height: 700), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(
            rootView: GoatBotChatView(viewModel: model).environment(\.goatPalette, .light).environment(\.scenePhase, .active)
        )
        window.orderFront(nil)
        window.contentView?.layoutSubtreeIfNeeded()
    }

    func close() { window.orderOut(nil); window.contentView = nil; window.close() }
}
#endif
