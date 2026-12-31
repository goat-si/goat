import Foundation
import Observation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

/// Build 22 lane C: the stalled work dock and `bot_work_changed` (I-2), bot composer image paste (I-24), live HTML
/// `sendPrompt` (I-25), typed chat approvals and the bot API status card (I-28).
@MainActor
final class Build22BotsAndRichWiringTests: XCTestCase {
    nonisolated static let hubEnvID = "env-b22-hub"
    nonisolated static let botThreadID = "thr-goat"
    nonisolated static let stalledSince = "2026-12-22T00:00:00.000Z"

    // MARK: - Fixtures

    nonisolated static func workRow(
        state: String = "no_progress", since: String = stalledSince, threadID: String = "thr-w1", title: String = "Build Release"
    ) -> [String: Any] {
        ["workKey": title.lowercased(), "threadId": threadID, "title": title, "state": state, "since": since]
    }

    nonisolated static func stallLine(
        seq: Int = 1, threadID: String = "thr-w1", runID: String = "run-w1", at: String = stalledSince
    ) -> [String: Any] {
        [
            "v": 1, "seq": seq, "at": "2026-12-22T00:20:00.000Z", "type": "user.notified", "runId": NSNull(),
            "kind": "notice", "source": "watchdog", "text": "Build Release looks stuck.",
            "stall": ["threadId": threadID, "runId": runID, "lastActivityAt": at],
        ]
    }

    nonisolated static func json(_ object: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(object) }

    /// A paired, connected hub with the main bot `goat`, on a deterministic bridge.
    func connectedHub(
        _ bridge: FakeNativeClientBridge, trust: String = "owner", stallAlerts: Bool = true, stallStop: Bool = true
    ) async throws -> (client: LiveGoatCoreClient, socketID: String) {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID, nodeID: String(repeating: "b2", count: 32), displayName: "Studio Hub",
                remoteNoisePubB64: Data(repeating: 0x22, count: 32).base64EncodedString(),
                relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = bridge.openedSockets.first?.socketID ?? "sock-\(Self.hubEnvID)"
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        var status: [String: Any] = ["type": "host_status"]
        if stallAlerts { status["botStallAlerts"] = true }
        if stallStop { status["botStallStop"] = true }
        for frame: [String: Any] in [
            ["type": "phone_hello", "environmentId": Self.hubEnvID, "label": "Studio Hub", "trustLevel": trust,
             "scopes": ["orchestration:read", "orchestration:operate", "settings:write"]],
            status,
            ["type": "bot_changed", "subId": "c", "bot": [
                "botId": "goat", "role": "main", "name": "GOAT", "purpose": "Main", "sessionThreadId": Self.botThreadID,
            ]],
            ["type": "cards_caught_up", "subId": "c"],
        ] {
            bridge.emitInboundFrame(environmentID: Self.hubEnvID, socketID: socketID, rawJSON: Self.json(frame))
        }
        await client.waitForDrainIdle()
        return (client, socketID)
    }

    func source(_ path: String) throws -> String {
        try String(contentsOf: NativeDesignGateTests.sourcesDirectory.appendingPathComponent(path), encoding: .utf8)
    }

    // MARK: - Wiring that was missing (red on 68bc2755d9)

    /// The dock read its client from a `WorkspaceViewModel` environment value no screen sets, so it never asked the host.
    func testHostedBotChatAsksTheHostForStalledWork() async throws {
        #if canImport(AppKit)
        let bridge = FakeNativeClientBridge()
        let asked = expectation(description: "list_bot_work")
        asked.assertForOverFulfill = false
        bridge.rpcResponder = { method, _ in
            switch method {
            case "list_bot_work":
                asked.fulfill()
                return (true, Self.json(["botWork": [Self.workRow()]]), nil)
            case "read_page": return (true, Self.json(["lines": [Self.stallLine()], "hasMore": false]), nil)
            default: return (true, "{}", nil)
            }
        }
        let (client, _) = try await connectedHub(bridge)
        let viewModel = GoatBotFullViewModel(service: ClientGoatBotFullService(client: client))
        viewModel.liveVoiceClient = client
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 390, height: 844), styleMask: [.borderless], backing: .buffered, defer: false
        )
        window.isReleasedWhenClosed = false
        window.contentViewController = NSHostingController(
            rootView: GoatBotChatView(viewModel: viewModel).environment(\.goatPalette, .light)
        )
        window.layoutIfNeeded()
        defer { window.contentViewController = nil; window.close() }
        await fulfillment(of: [asked], timeout: 20)
        #else
        throw XCTSkip("Hosts the chat with NSHostingController")
        #endif
    }

    func testBotWorkChangedFrameIsHandled() throws {
        XCTAssertTrue(
            try source("Features/Bots/LiveGoatCoreClientFrames+BotSettings.swift").contains(#"case "bot_work_changed""#),
            "bot_work_changed must not fall through to the terminal frame handler"
        )
    }

    func testBotComposerWiresImagePaste() throws {
        XCTAssertTrue(try source("Features/Bots/Chat/GoatBotComposerViews.swift").contains("GoatBotComposerEditor("))
        let editor = try source("Features/Bots/Chat/GoatBotComposerEditor.swift")
        XCTAssertTrue(editor.contains("ComposerTextEditor("), "a SwiftUI TextField cannot take pasted images")
        XCTAssertTrue(editor.contains("viewModel.beginImagePaste(count: count)"))
    }

    func testLiveHtmlFencePassesSendPrompt() throws {
        XCTAssertTrue(try source("Features/Threads/Detail/ThreadRichFenceRoute.swift").contains("onSendPrompt:"))
        XCTAssertTrue(try source("Features/Bots/Chat/GoatBotChatView.swift").contains("liveHtmlSendPrompt"))
    }

    func testTypedApprovalAndBotApiCardAreMounted() throws {
        XCTAssertTrue(try source("Features/Bots/Chat/GoatBotComposerViews.swift").contains("GoatBotChatApproval"))
        XCTAssertTrue(try source("Features/Settings/Bot/SettingsBotSettingsBuilders.swift").contains("queryBotApiStatus"))
        XCTAssertTrue(try source("Features/Settings/Bot/SettingsBotSettingsPages.swift").contains("SettingsBotApi"))
    }

    // MARK: - I-2: work rows, stall notices, Stop and Keep waiting

    /// Records every call and answers a bot chat's reads from a page of log lines.
    final class Host: @unchecked Sendable {
        private let lock = NSLock()
        private var recorded: [(method: String, params: [String: Any])] = []
        private var storedLines: [[String: Any]]
        private var refusals: [String: (code: String, message: String)] = [:]

        /// Runs before each answer, outside the lock, so a test can hold one.
        private let onCall: @Sendable (String) -> Void

        init(lines: [[String: Any]] = [], onCall: @escaping @Sendable (String) -> Void = { _ in }) {
            storedLines = lines
            self.onCall = onCall
        }

        var lines: [[String: Any]] {
            get { lock.withLock { storedLines } }
            set { lock.withLock { storedLines = newValue } }
        }
        func refuse(_ method: String, code: String, message: String) { lock.withLock { refusals[method] = (code, message) } }
        func calls(_ method: String) -> [[String: Any]] { lock.withLock { recorded.filter { $0.method == method }.map(\.params) } }

        func attach(to bridge: FakeNativeClientBridge) {
            bridge.rpcStructuredResponder = { [self] method, paramsJSON in
                onCall(method)
                let (refusal, page) = lock.withLock {
                    recorded.append((method, LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]))
                    return (refusals[method], storedLines)
                }
                if let refusal { return (false, nil, refusal.code, refusal.message) }
                switch method {
                case "list_bot_work": return (true, json(["botWork": [workRow()]]), nil, nil)
                case "read_page": return (true, json(["lines": page, "hasMore": false]), nil, nil)
                default: return (true, "{}", nil, nil)
                }
            }
        }
    }

    func emit(_ frame: [String: Any], _ bridge: FakeNativeClientBridge, _ client: LiveGoatCoreClient, _ socketID: String) async {
        bridge.emitInboundFrame(environmentID: Self.hubEnvID, socketID: socketID, rawJSON: Self.json(frame))
        await client.waitForDrainIdle()
    }

    func testBotWorkUpdatesFollowPushedRowsCapabilitiesAndResets() async throws {
        let bridge = FakeNativeClientBridge()
        let (client, socket) = try await connectedHub(bridge, stallStop: false)
        var updates = client.botWorkUpdates(environmentID: Self.hubEnvID, botID: "goat").makeAsyncIterator()
        var other = client.botWorkUpdates(environmentID: Self.hubEnvID, botID: "helper").makeAsyncIterator()
        let first = await updates.next()
        XCTAssertEqual(first, BotWorkLiveState(rows: nil, stallAlerts: true, stallStop: false))
        _ = await other.next()

        await emit(["type": "bot_work_changed", "subId": "c", "botId": "goat", "rows": [
            Self.workRow(), ["workKey": "docs", "title": "Docs", "state": "queued", "since": "2026-12-22T00:00:00Z"],
        ]], bridge, client, socket)
        let pushed = await updates.next()
        XCTAssertEqual(pushed?.rows?.map(\.title), ["Build Release", "Docs"])
        XCTAssertEqual(pushed?.rows?.map(\.state), [.noProgress, .queued])
        XCTAssertNil(pushed?.rows?.last?.threadID)
        let unrelated = await other.next()
        XCTAssertNil(unrelated?.rows, "another bot's rows stay its own")

        await emit(["type": "cards_reset", "subId": "c", "machine": ["nodeId": "peer"]], bridge, client, socket)
        await emit(["type": "host_status", "botStallAlerts": true, "botStallStop": true], bridge, client, socket)
        let upgraded = await updates.next()
        XCTAssertEqual(upgraded?.stallStop, true)
        XCTAssertEqual(upgraded?.rows?.count, 2, "another machine's reset keeps this machine's rows")

        await emit(["type": "cards_reset", "subId": "c"], bridge, client, socket)
        let reset = await updates.next()
        XCTAssertNotNil(reset)
        XCTAssertNil(reset?.rows)
    }

    /// Scripted bot work: the test owns the stream, so each step is awaited and nothing sleeps.
    actor ScriptedWork: GoatBotWorkClientProtocol {
        nonisolated let stream: AsyncStream<BotWorkLiveState>
        nonisolated let updates: AsyncStream<BotWorkLiveState>.Continuation
        var signals = GoatBotChatSignals()
        private(set) var listed = 0
        private(set) var signalReads = 0
        private(set) var actions: [String] = []
        var outcome: Result<BotStallActionOutcome, GoatCoreError> = .success(.applied)

        init(stream scripted: AsyncStream<BotWorkLiveState>? = nil) {
            let made = AsyncStream<BotWorkLiveState>.makeStream()
            (stream, updates) = (scripted ?? made.stream, made.continuation)
        }
        func set(signals: GoatBotChatSignals) { self.signals = signals }
        func set(outcome: Result<BotStallActionOutcome, GoatCoreError>) { self.outcome = outcome }

        nonisolated func botWorkUpdates(environmentID: String?, botID: String) -> AsyncStream<BotWorkLiveState> { stream }
        func listBotWork(environmentID: String?, botID: String) async throws -> [BotWorkRowRecord] {
            listed += 1
            return [workRow()].compactMap(BotWorkRowRecord.init(wire:))
        }
        func loadBotChatSignals(botID: String, chatID: String) async throws -> GoatBotChatSignals {
            signalReads += 1
            return signals
        }
        func waitOnStalledBotWork(environmentID: String?, workerThreadID: String, runID: String, lastActivityAt: String) async throws -> BotStallActionOutcome {
            actions.append("wait \(workerThreadID) \(runID) \(lastActivityAt)")
            return try outcome.get()
        }
        func stopStalledBotWork(environmentID: String?, workerThreadID: String, runID: String, lastActivityAt: String) async throws -> BotStallActionOutcome {
            actions.append("stop \(workerThreadID) \(runID) \(lastActivityAt)")
            return try outcome.get()
        }
        func sendChatApproval(environmentID: String?, threadID: String, text: String, binding: ChatApprovalTargetBindingRecord) async throws {}
    }

    func follow(_ states: [BotWorkLiveState], _ work: ScriptedWork) async -> BotWorkController {
        let controller = BotWorkController(client: work, environmentID: Self.hubEnvID, botID: "goat")
        for state in states { work.updates.yield(state) }
        work.updates.finish()
        await controller.follow()
        return controller
    }

    func testStallsShowOnlyWhileTheHostStillReportsThatQuietStretch() async throws {
        let work = ScriptedWork()
        await work.set(signals: GoatBotChatSignals.parse(pageJSON: Self.json(["lines": [
            Self.stallLine(), Self.stallLine(seq: 2, threadID: "thr-other"),
        ]])))
        let stalled = [Self.workRow()].compactMap(BotWorkRowRecord.init(wire:))
        let controller = await follow([BotWorkLiveState(stallAlerts: true, stallStop: true)], work)
        let listed = await work.listed
        XCTAssertEqual(listed, 1, "the list is read when the host has sent no rows yet")
        XCTAssertEqual(controller.rows, stalled)
        XCTAssertTrue(controller.currentStalls.isEmpty, "no notice, no run to act on")
        XCTAssertEqual(controller.stallsMissingNotice.count, 1)
        await controller.loadNotices(botID: "goat", chatID: Self.botThreadID)
        XCTAssertEqual(controller.currentStalls.map(\.runID), ["run-w1"])
        XCTAssertEqual(controller.currentStalls.map(\.title), ["Build Release"])
        await controller.loadNotices(botID: "goat", chatID: Self.botThreadID)
        let reads = await work.signalReads
        XCTAssertEqual(reads, 1, "explained stalls read nothing again")

        let moved = await follow([
            BotWorkLiveState(rows: stalled, stallAlerts: true),
            BotWorkLiveState(rows: [Self.workRow(state: "working")].compactMap(BotWorkRowRecord.init(wire:)), stallAlerts: true),
        ], ScriptedWork())
        XCTAssertEqual(moved.rows.map(\.state), [.working])
        XCTAssertTrue(moved.stallsMissingNotice.isEmpty)

        let silent = ScriptedWork()
        let unsupported = await follow([BotWorkLiveState(rows: stalled, stallAlerts: false)], silent)
        XCTAssertTrue(unsupported.stallsMissingNotice.isEmpty && unsupported.currentStalls.isEmpty)
        let unsupportedLists = await silent.listed
        XCTAssertEqual(unsupportedLists, 0)
    }

    func testStopAndKeepWaitingActOnTheExactRunAndKeepAFailedCard() async throws {
        let work = ScriptedWork()
        await work.set(signals: GoatBotChatSignals.parse(pageJSON: Self.json(["lines": [Self.stallLine()]])))
        let controller = await follow([BotWorkLiveState(stallAlerts: true, stallStop: true)], work)
        await controller.loadNotices(botID: "goat", chatID: Self.botThreadID)
        let stall = try XCTUnwrap(controller.currentStalls.first)
        await work.set(outcome: .failure(.rpcFailure(message: "The computer is busy.")))
        await controller.stopStalled(stall)
        XCTAssertEqual(controller.failedStallID, stall.id)
        XCTAssertEqual(controller.currentStalls, [stall], "a failed stop keeps the card")
        await work.set(outcome: .success(.applied))
        await controller.keepWaiting(on: stall)
        XCTAssertTrue(controller.currentStalls.isEmpty)
        XCTAssertNil(controller.failedStallID)
        let actions = await work.actions
        XCTAssertEqual(actions, ["stop thr-w1 run-w1 \(Self.stalledSince)", "wait thr-w1 run-w1 \(Self.stalledSince)"])
    }

    /// Each step runs when the controller asks for the next state, so the state before it is already applied.
    func testNoticesAndHandledStallsLeaveWithTheLedgerAndSurviveADisconnect() async throws {
        let stalled = [Self.workRow()].compactMap(BotWorkRowRecord.init(wire:))
        var steps: [@MainActor () async -> BotWorkLiveState] = []
        let work = ScriptedWork(stream: AsyncStream { @MainActor in steps.isEmpty ? nil : await steps.removeFirst()() })
        await work.set(signals: GoatBotChatSignals.parse(pageJSON: Self.json(["lines": [
            Self.stallLine(runID: "run-old", at: "2026-12-21T00:00:00.000Z"), Self.stallLine(seq: 2, threadID: "thr-gone"), Self.stallLine(seq: 3),
        ]])))
        let controller = BotWorkController(client: work, environmentID: Self.hubEnvID, botID: "goat")
        let disconnected = BotWorkLiveState(rows: nil, stallAlerts: true)
        steps = [
            { BotWorkLiveState(rows: stalled, stallAlerts: true) },
            {
                await controller.loadNotices(botID: "goat", chatID: Self.botThreadID)
                XCTAssertEqual(controller.notices.map(\.runID), ["run-w1"], "one notice for each thread the ledger lists")
                for stall in controller.currentStalls { await controller.keepWaiting(on: stall) }
                XCTAssertEqual(controller.handledStallIDs.count, 1)
                return disconnected
            },
            {
                XCTAssertTrue(controller.rows.isEmpty)
                return BotWorkLiveState(rows: stalled, stallAlerts: true)
            },
            {
                XCTAssertTrue(controller.stallsMissingNotice.isEmpty)
                XCTAssertTrue(controller.currentStalls.isEmpty, "a reconnect does not bring back a handled card")
                return disconnected
            },
            { BotWorkLiveState(rows: [], stallAlerts: true) },
        ]
        await controller.follow()
        XCTAssertTrue(controller.notices.isEmpty)
        XCTAssertTrue(controller.handledStallIDs.isEmpty)
    }

    // MARK: - I-24: pasted images

    func testPastedImagesJoinTheBotDraft() async throws {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let png = ComposerPastedImagePayload(data: Data([0x89, 0x50]), mimeType: "image/png", fileExtension: "PNG")
        XCTAssertEqual(viewModel.stagePastedImages([png, png]), 2)
        XCTAssertEqual(viewModel.attachments.map(\.mimeType), ["image/png", "image/png"])
        XCTAssertTrue(viewModel.attachments.allSatisfy { $0.fileName.hasPrefix("pasted-image-") && $0.fileName.hasSuffix(".png") })
        XCTAssertTrue(viewModel.canSubmit)
        let oversized = ComposerPastedImagePayload(data: Data(), mimeType: "image/png", fileExtension: "png", wasOversized: true)
        XCTAssertEqual(viewModel.stagePastedImages([oversized]), 0)
        XCTAssertNotNil(viewModel.attachmentAlert)
        viewModel.discardStagedAttachments()

        let bot = try XCTUnwrap(viewModel.bot)
        viewModel.bot = GoatBotFullBot(
            id: bot.id, name: bot.name, machineName: bot.machineName, isConnected: true, chats: bot.chats, acceptsAttachments: false
        )
        XCTAssertEqual(viewModel.stagePastedImages([png]), 0, "a chat that takes no files drops the paste")
        XCTAssertTrue(viewModel.attachments.isEmpty)
    }

    #if os(iOS)
    /// The editor the bot chat really shows hands its pasted images to the draft.
    func testPastingAnImageInTheBotEditorStagesIt() async throws {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = UIHostingController(
            rootView: GoatBotChatView(viewModel: viewModel).environment(\.goatPalette, .light)
        )
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        defer { window.isHidden = true }
        func editor(in view: UIView) -> ComposerKeyTextView? {
            (view as? ComposerKeyTextView) ?? view.subviews.lazy.compactMap(editor(in:)).first
        }
        let field = try XCTUnwrap(editor(in: window))
        try XCTUnwrap(field.beginImagePaste?(1))([ComposerPastedImagePayload(data: Data([0x89]), mimeType: "image/png", fileExtension: "png")])
        XCTAssertEqual(viewModel.attachments.count, 1)
        XCTAssertEqual(viewModel.attachments.first?.mimeType, "image/png")
        viewModel.discardStagedAttachments()
    }
    #endif

    // MARK: - I-25: live HTML prompts

    func testLiveHtmlPromptNeedsARecentTouchAndEachTouchSendsOnce() {
        let gate = LiveHtmlTouchGate()
        func touch(from start: CGPoint = .zero, to end: CGPoint = CGPoint(x: 4, y: 4), at now: TimeInterval) {
            gate.touchBegan(at: start)
            gate.touchEnded(at: end, now: now)
        }
        XCTAssertFalse(gate.consumeTouch(at: 10), "a script cannot send by itself")
        touch(at: 10)
        XCTAssertFalse(gate.consumeTouch(at: 11.6))
        touch(at: 20)
        XCTAssertTrue(gate.consumeTouch(at: 21.5))
        XCTAssertFalse(gate.consumeTouch(at: 21.5))
        touch(to: CGPoint(x: 0, y: 40), at: 30)
        XCTAssertFalse(gate.consumeTouch(at: 30.1), "a scroll over the visual is not a tap on it")
        gate.touchBegan(at: .zero)
        gate.touchMoved(to: CGPoint(x: 0, y: 80))
        gate.touchMoved(to: .zero)
        gate.touchEnded(at: .zero, now: 35)
        XCTAssertFalse(gate.consumeTouch(at: 35.1), "a drag back to its start is still a drag")
        gate.touchBegan(at: .zero)
        gate.touchCancelled()
        gate.touchEnded(at: .zero, now: 40)
        XCTAssertFalse(gate.consumeTouch(at: 40.1))
    }

    func testTheVisualAsksTheTouchGateBeforeItSends() throws {
        let view = try source("Features/RichContent/Renderers/LiveHtmlWebView.swift")
        XCTAssertTrue(view.contains("if touchGate.takePrompt() { onSendPrompt?(prompt) }"))
        XCTAssertTrue(view.contains(".background(LiveHtmlTouchObserver(gate: touchGate))"))
    }

    func testBotLiveHtmlPromptSendsAMessageAndKeepsTheDraft() async throws {
        let viewModel = await GoatBotFullTestHarness.loaded(ScriptedGoatBotService())
        viewModel.composerText = "my draft"
        let action = try XCTUnwrap(viewModel.liveHtmlSendPrompt)
        let handler = try XCTUnwrap(ThreadFencedBlockView.promptHandler(action))
        handler("   ")
        let before = viewModel.rows.count
        handler("  Show the failing tests  ")
        XCTAssertEqual(viewModel.rows.count, before + 1)
        XCTAssertEqual(viewModel.rows.last?.text, "Show the failing tests")
        XCTAssertEqual(viewModel.rows.last?.kind, .user)
        XCTAssertEqual(viewModel.composerText, "my draft")

        let other = try XCTUnwrap(viewModel.chats.last { $0.id != viewModel.chatID })
        viewModel.selectChat(other.id)
        let switched = viewModel.rows.count
        handler("Late")
        XCTAssertEqual(viewModel.rows.count, switched, "a prompt from the chat left behind goes nowhere")
        XCTAssertNotEqual(viewModel.liveHtmlSendPrompt, action)
        XCTAssertNil(ThreadFencedBlockView.promptHandler(nil))
    }

    func testThreadLiveHtmlPromptQueuesOnThatThread() async throws {
        let client = PreviewGoatCoreClient()
        let snapshot = try await client.loadWorkspaceSnapshot()
        let viewModel = ThreadDetailViewModel(threadID: try XCTUnwrap(snapshot.threads.first).id, client: client)
        await viewModel.load()
        viewModel.draftText = "my draft"
        let queued = expectation(description: "queued")
        withObservationTracking { _ = viewModel.outboxEntries } onChange: { queued.fulfill() }
        try XCTUnwrap(ThreadFencedBlockView.promptHandler(.thread(viewModel)))("Explain step 2")
        await fulfillment(of: [queued], timeout: 10)
        XCTAssertEqual(viewModel.outboxEntries.last?.text, "Explain step 2")
        XCTAssertEqual(viewModel.draftText, "my draft")
    }

    // MARK: - I-28: typed approvals

    nonisolated static func approvalLine(_ requestID: String = "req-1", seq: Int = 1, summary: String = "Run make") -> [String: Any] {
        [
            "v": 1, "seq": seq, "at": "2026-12-22T00:00:01.234Z", "type": "request.opened", "requestId": requestID,
            "runId": "run-1", "itemId": NSNull(), "kind": "approval", "summary": summary,
        ]
    }

    /// The expected digest is Node's `sha256(JSON.stringify([...]))`, the Web client's own computation.
    func testApprovalBindingMatchesTheWebAndHostDigest() throws {
        let request = try XCTUnwrap(GoatBotOpenRequest(wire: [
            "requestId": "req-1", "kind": "approval", "summary": "Run \"rm -rf ./build\" \\ 배포/😀",
            "context": "line1\nline2\t\u{01}\u{1F}\u{7F}\u{2028}", "itemId": "item-1", "expiresAt": "2026-12-22T00:30:00.500Z",
        ], openedAt: "2026-12-22T00:00:01.234Z"))
        let binding = try XCTUnwrap(GoatBotTypedApproval.binding(for: request))
        XCTAssertEqual(binding.approvalContentHash, "sha256:dceca81a14f2f32f2792be8b5f3a5beaed910b89edb772f62c5b47465dd912e7")
        XCTAssertEqual(binding.cardRevision, 1_797_897_601_234)
        XCTAssertEqual(binding.expiresAtMs, 1_797_899_400_500)

        func binds(_ change: [String: Any], openedAt: String? = "2026-12-22T00:00:01.234Z") -> ChatApprovalTargetBindingRecord? {
            GoatBotOpenRequest(wire: Self.approvalLine().merging(change) { $1 }, openedAt: openedAt).flatMap(GoatBotTypedApproval.binding(for:))
        }
        XCTAssertEqual(binds([:])?.expiresAtMs, 1_797_897_601_234 + 600_000)
        XCTAssertNil(binds(["kind": "secret"]))
        XCTAssertNil(binds(["computerUseApp": ["name": "Mail"]]))
        XCTAssertNil(binds([:], openedAt: nil))
    }

    func testTypedWordsAndTheOpenRequestFold() {
        for word in ["yes", " Yes! ", "승인.", "ㅇㅇ", "no", "거절", "취소!"] { XCTAssertTrue(GoatBotTypedApproval.isAnswer(word), word) }
        for word in ["yes please", "yes?", "", "승인해줘"] { XCTAssertFalse(GoatBotTypedApproval.isAnswer(word), word) }
        let signals = GoatBotChatSignals.parse(pageJSON: Self.json(["lines": [
            Self.approvalLine("old", seq: 1),
            ["seq": 2, "type": "checkpoint", "fold": ["openRequests": [
                Self.approvalLine("kept").merging(["openedAt": "2026-12-22T00:00:00Z"]) { $1 },
            ]]],
            Self.approvalLine("gone", seq: 3),
            ["seq": 4, "type": "request.resolved", "requestId": "gone", "outcome": "accept"],
        ]]))
        XCTAssertEqual(signals.openRequests.map(\.requestID), ["kept"])
        XCTAssertEqual(signals.openRequests.first?.openedAt, "2026-12-22T00:00:00Z")
    }

    /// The live client's bot chat with one approval open, its host, and the answer controller.
    func approvalChat(
        trust: String = "owner", onCall: @escaping @Sendable (String) -> Void = { _ in }
    ) async throws -> (GoatBotFullViewModel, Host, GoatBotChatApprovalController) {
        let bridge = FakeNativeClientBridge()
        let host = Host(lines: [Self.approvalLine()], onCall: onCall)
        host.attach(to: bridge)
        let (client, _) = try await connectedHub(bridge, trust: trust)
        let viewModel = GoatBotFullViewModel(service: ClientGoatBotFullService(client: client))
        viewModel.liveVoiceClient = client
        await viewModel.start()
        await GoatBotFullTestHarness.settle(viewModel)
        XCTAssertEqual(viewModel.approvals.map(\.requestID), ["req-1"])
        return (viewModel, host, GoatBotChatApprovalController())
    }

    func testTypedYesAnswersTheShownCard() async throws {
        let (viewModel, host, approval) = try await approvalChat()
        await approval.prepare(viewModel)
        XCTAssertEqual(approval.target?.binding.requestID, "req-1")
        let rows = viewModel.rows.count
        viewModel.composerText = "승인"
        await approval.submit(viewModel)?.value
        let sent = try XCTUnwrap(host.calls("send_chat_approval").first)
        XCTAssertEqual(sent["threadId"] as? String, Self.botThreadID)
        XCTAssertEqual(sent["text"] as? String, "승인")
        XCTAssertEqual((sent["chatApprovalBinding"] as? [String: Any])?["requestId"] as? String, "req-1")
        XCTAssertEqual(viewModel.composerText, "")
        XCTAssertEqual(viewModel.rows.count, rows, "the answer is not also a message")
        XCTAssertTrue(viewModel.approvalsInFlight.contains("req-1"), "the card stays locked until the log closes it")
        XCTAssertNil(approval.error)
    }

    /// The word answers the quoted message, so it goes out as a message and the card stays open.
    func testAQuotedYesIsAMessage() async throws {
        let (viewModel, host, approval) = try await approvalChat()
        let rows = viewModel.rows.count
        viewModel.composerText = "yes"
        viewModel.composerQuote = GoatQuotedMessage(excerpt: "Shall I also fix the tests?", messageId: "m-1")
        await approval.submit(viewModel)?.value
        XCTAssertTrue(host.calls("send_chat_approval").isEmpty)
        XCTAssertEqual(viewModel.rows.count, rows + 1)
        XCTAssertEqual(viewModel.rows.last?.quote?.messageId, "m-1")
        XCTAssertFalse(viewModel.approvalsInFlight.contains("req-1"))
    }

    /// Send tapped again while the first answer is on its way: one answer, and no "yes" in the chat.
    func testASecondSendWhileAnsweringAddsNothing() async throws {
        let (viewModel, host, approval) = try await approvalChat()
        let rows = viewModel.rows.count
        viewModel.composerText = "yes"
        let first = approval.submit(viewModel)
        let second = approval.submit(viewModel)
        await first?.value
        await second?.value
        XCTAssertEqual(host.calls("send_chat_approval").count, 1)
        XCTAssertEqual(viewModel.rows.count, rows)
        XCTAssertEqual(viewModel.composerText, "")
    }

    /// The same while the card is locked and the host holds its reply.
    func testASendWhileTheHostHoldsTheAnswerAddsNothing() async throws {
        let arrived = expectation(description: "send_chat_approval")
        let reply = DispatchSemaphore(value: 0)
        let (viewModel, host, approval) = try await approvalChat { method in
            guard method == "send_chat_approval" else { return }
            arrived.fulfill()
            reply.wait()
        }
        let rows = viewModel.rows.count
        viewModel.composerText = "yes"
        let first = approval.submit(viewModel)
        await fulfillment(of: [arrived], timeout: 10)
        XCTAssertTrue(viewModel.approvalsInFlight.contains("req-1"))
        XCTAssertNil(approval.submit(viewModel))
        XCTAssertEqual(viewModel.rows.count, rows)
        XCTAssertEqual(viewModel.composerText, "yes")
        reply.signal()
        await first?.value
        XCTAssertEqual(host.calls("send_chat_approval").count, 1)
        XCTAssertEqual(viewModel.rows.count, rows)
        XCTAssertEqual(viewModel.composerText, "")
    }

    /// A stall read earlier stays when its notice has left the newest page.
    func testAnOlderStallStaysWhenANewOneIsRead() async throws {
        let work = ScriptedWork()
        let rows = [Self.workRow(), Self.workRow(threadID: "thr-w2", title: "Docs")].compactMap(BotWorkRowRecord.init(wire:))
        await work.set(signals: GoatBotChatSignals.parse(pageJSON: Self.json(["lines": [Self.stallLine()]])))
        let controller = await follow([BotWorkLiveState(rows: rows, stallAlerts: true)], work)
        await controller.loadNotices(botID: "goat", chatID: Self.botThreadID)
        await work.set(signals: GoatBotChatSignals.parse(pageJSON: Self.json(["lines": [Self.stallLine(threadID: "thr-w2", runID: "run-w2")]])))
        await controller.loadNotices(botID: "goat", chatID: Self.botThreadID)
        XCTAssertEqual(controller.currentStalls.map(\.runID), ["run-w1", "run-w2"])
    }

    func testARefusedAnswerKeepsTheTextAndReleasesTheCard() async throws {
        let (viewModel, host, approval) = try await approvalChat()
        host.refuse("send_chat_approval", code: "chat_approval_changed", message: "Approval card changed; tap the card to review.")
        let rows = viewModel.rows.count
        viewModel.composerText = "yes"
        await approval.submit(viewModel)?.value
        XCTAssertEqual(host.calls("send_chat_approval").count, 1)
        XCTAssertEqual(viewModel.composerText, "yes")
        XCTAssertEqual(viewModel.rows.count, rows)
        XCTAssertFalse(viewModel.approvalsInFlight.contains("req-1"))
        XCTAssertNotNil(approval.error)
    }

    func testACardThatChangedSinceItWasDrawnIsNeverAnswered() async throws {
        let (viewModel, host, approval) = try await approvalChat()
        host.lines = [Self.approvalLine(summary: "Delete everything")]
        viewModel.composerText = "yes"
        await approval.submit(viewModel)?.value
        XCTAssertTrue(host.calls("send_chat_approval").isEmpty)
        XCTAssertEqual(viewModel.composerText, "yes")
        XCTAssertNotNil(approval.error)
    }

    func testAnythingElseIsStillAMessage() async throws {
        // The host takes the word but not as an answer.
        let (refused, refusedHost, first) = try await approvalChat()
        refusedHost.refuse("send_chat_approval", code: "invalid_params", message: "Not an answer.")
        refused.composerText = "yes"
        await first.submit(refused)?.value
        XCTAssertEqual(refused.rows.last?.text, "yes")
        XCTAssertEqual(refused.composerText, "")

        // A phone without owner trust never answers from chat, and no hint offers it.
        let (guest, guestHost, second) = try await approvalChat(trust: "standard")
        await second.prepare(guest)
        XCTAssertNil(second.target)
        guest.composerText = "yes"
        await second.submit(guest)?.value
        XCTAssertTrue(guestHost.calls("send_chat_approval").isEmpty)
        XCTAssertEqual(guest.rows.last?.text, "yes")

        // Other words skip the approval path at once.
        let (words, wordsHost, third) = try await approvalChat()
        words.composerText = "yes please"
        XCTAssertNil(third.submit(words))
        XCTAssertEqual(words.rows.last?.text, "yes please")
        XCTAssertTrue(wordsHost.calls("send_chat_approval").isEmpty)
    }

    // MARK: - I-28: bot API status

    func testBotApiCardReadsStatusAndCallsOnly() async throws {
        let bridge = FakeNativeClientBridge()
        let ops = Host()
        ops.attach(to: bridge)
        let answer = bridge.rpcStructuredResponder
        bridge.rpcStructuredResponder = { method, params in
            let base = answer?(method, params)
            guard method == "bot_api" else { return base ?? (true, "{}", nil, nil) }
            let request = LiveGoatCoreClientProjections.parseJSONObject(params)?["request"] as? [String: Any]
            if request?["op"] as? String == "list_attempts" {
                return (true, Self.json(["botApi": ["kind": "attempts", "botId": "goat", "attempts": [
                    ["at": "2026-12-22T00:00:00Z", "firstAt": "2026-12-22T00:00:00Z", "status": 401, "code": "unauthorized",
                     "asOwner": false, "count": 3],
                ]]]), nil, nil)
            }
            return (true, Self.json(["botApi": ["kind": "status", "status": [
                "botId": "goat", "enabled": true, "keyHint": "gbak_1234", "keyGeneration": 2, "actsAsOwner": false,
                "permissionVersion": 1, "path": "/v1/bots/goat/messages",
            ]]]), nil, nil)
        }
        let (client, _) = try await connectedHub(bridge)
        let model = try XCTUnwrap(SettingsPageDestinations.botApiModel(client))(Self.hubEnvID)
        await model.refresh()
        XCTAssertNil(model.statusError)
        XCTAssertEqual(model.selectedID, "goat")
        XCTAssertEqual(model.status?.keyHint, "gbak_1234")
        XCTAssertNil(model.attempts, "calls load when the person opens them")
        await model.refreshAttempts()
        XCTAssertEqual(model.attempts?.map(\.count), [3])
        XCTAssertEqual(
            ops.calls("bot_api").compactMap { ($0["request"] as? [String: Any])?["op"] as? String }, ["status", "list_attempts"],
            "a phone may only read"
        )
        XCTAssertNil(SettingsPageDestinations.botApiModel(PreviewGoatCoreClient()))
        XCTAssertEqual(SettingsBotApiCopy.code("rate_limited", Locale(identifier: "ko")), "요청 제한")
    }

    func testBotApiCardDropsASlowAnswerForAnotherBot() async throws {
        let gate = AsyncStream<Void>.makeStream(), asked = AsyncStream<Void>.makeStream()
        func status(_ id: String) -> BotApiStatusRecord {
            BotApiStatusRecord(botID: id, path: "", enabled: true, actsAsOwner: false, keyID: nil, keyHint: id, issuedAt: nil,
                               keyGeneration: 1, permissionVersion: 1)
        }
        let model = SettingsBotApiModel(
            bots: { [SettingsBotApiBot(id: "a", name: "A"), SettingsBotApiBot(id: "b", name: "B")] },
            status: { id in
                if id == "a" {
                    asked.continuation.yield()
                    for await _ in gate.stream { break }
                }
                return status(id)
            },
            attempts: { _ in throw GoatCoreError.rpcFailure(message: "Nope") }
        )
        let slow = Task { await model.refresh() }
        for await _ in asked.stream { break }
        await model.select("b")
        gate.continuation.yield()
        await slow.value
        XCTAssertEqual(model.status?.keyHint, "b")
        await model.refreshAttempts()
        XCTAssertNotNil(model.attemptsError)
        XCTAssertFalse(model.attemptsLoading)
    }
}
