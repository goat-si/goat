import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// One card that an earlier run of the app left on the Lock Screen.
@MainActor
private final class CardDriver: LiveActivityDriving {
    var content: AgentActivityContent
    var ended = 0

    init(_ content: AgentActivityContent) { self.content = content }
    var isSupported: Bool { true }
    func currentActivityIDs() -> [String] { ended == 0 ? ["card"] : [] }
    func currentContent(_ id: String) -> AgentActivityContent? { content }
    func dismissEnded() async {}
    func start(_ content: AgentActivityContent, staleDate: Date) -> String? { nil }
    func update(_ id: String, content: AgentActivityContent, staleDate: Date) async { self.content = content }
    func end(_ id: String, policy: LiveActivityDismissalPolicy) async { ended += 1 }
}

/// The buttons of the Live Activity: when a card has them, and what a tap still has to prove before anything is sent.
@MainActor
final class LiveActivityActionTests: XCTestCase {
    private typealias Host = Build27InboxHost
    private nonisolated static let env = Host.hubEnv
    private nonisolated static let thread = Host.thread
    private let text = "Run a command · make"

    // MARK: The text of a request

    private func item(
        id: String = "pending:t:a1", thread: String = "env-1::t", kind: InboxDecisionKind = .approval, title: String = "Run a command",
        summary: String = "make", biometric: Bool = false, machine: String = "env-1", toParent: Bool = false,
        approval: InboxApprovalRequest? = InboxApprovalRequest(), canOperate: Bool = true, paused: Bool = false, incomplete: Bool = false
    ) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: thread, kind: kind, title: title, summary: summary, requiresBiometricApproval: biometric, machineID: machine,
            routedToParent: toParent, approval: approval, canOperate: canOperate, isPaused: paused, isIncomplete: incomplete
        )
    }

    private func approval(_ items: [InboxDecisionItem]) -> AgentActivityApproval? {
        LiveActivityApprovalPolicy.approval(in: items, environmentID: "env-1", threadID: "t")?.approval
    }

    func testTheCardShowsEveryFieldOfTheRequest() {
        let request = InboxApprovalRequest(detail: "make deploy", reason: "Ships the site", appName: "Terminal", externalSendWarning: "Sends data out")
        XCTAssertEqual(
            approval([item(summary: "make deploy", approval: request)])?.text,
            "Run a command · make deploy · Ships the site · Terminal · Sends data out"
        )
        XCTAssertEqual(approval([item()]), AgentActivityApproval(itemID: "pending:t:a1", text: text))
    }

    func testTextThatCannotBeShownWholeHasNoButtons() {
        for hidden in ["make\rrm -rf /", "make ⏎ x", "make \u{202E}evil", "make\u{200B}", "\u{200B}make", "make\u{3164}x", "make\u{0}x", "make\u{2028}x"] {
            XCTAssertNil(approval([item(summary: hidden)]), hidden.debugDescription)
        }
        XCTAssertEqual(approval([item(summary: "make\ncwd /srv")])?.text, "Run a command · make ⏎ cwd /srv")
        XCTAssertNotNil(approval([item(title: "가", summary: String(repeating: "나", count: 156))]))
        XCTAssertNil(approval([item(title: "가", summary: String(repeating: "나", count: 157))]), "161 characters")
        XCTAssertNil(approval([item(summary: "e" + String(repeating: "\u{301}", count: 400))]), "marks count too")
    }

    func testOnlyThePersonsOwnSingleOpenRequestHasButtons() {
        XCTAssertNotNil(approval([item(), item(id: "other", thread: "env-1::other")]))
        XCTAssertNil(approval([]))
        XCTAssertNil(approval([item(), item(id: "pending:t:q", kind: .decision, approval: nil)]), "two requests in one thread")
        XCTAssertNil(approval([item(kind: .decision)]))
        XCTAssertNil(approval([item(biometric: true)]))
        XCTAssertNil(approval([item(toParent: true)]))
        XCTAssertNil(approval([item(canOperate: false)]))
        XCTAssertNil(approval([item(paused: true)]))
        XCTAssertNil(approval([item(incomplete: true)]))
        XCTAssertNil(approval([item(thread: "hub::goat2-remote:env-1:t")]), "reached only through another computer")
        XCTAssertNil(approval([item(approval: InboxApprovalRequest(isLive: false))]))
        XCTAssertNil(approval([item(approval: InboxApprovalRequest(options: [InboxApprovalOption(decision: .accept, label: "Yes")]))]))
    }

    func testTheCardNeedsFullPreviewsAndACompleteList() {
        var card = LiveActivityCardContext()
        func shown() -> AgentActivityApproval? { card.approval(in: [item()], environmentID: "env-1", threadID: "t") }
        XCTAssertNil(shown(), "previews are generic by default")
        card.showsRequestText = true
        XCTAssertNotNil(shown())
        card.hidesRequests = { _ in true }
        XCTAssertNil(shown())
        card.hidesRequests = { _ in false }
        card.isTaken = { $0 == LiveActivityAction.answerKey(environmentID: "env-1", itemID: "pending:t:a1") }
        XCTAssertNil(shown(), "one answer from the card")
    }

    // MARK: The row

    private func row(_ id: String, approvals: Bool = false, input: Bool = false, approval: AgentActivityApproval? = nil, runID: String? = nil) -> LocalActivityThread {
        var thread = LocalActivityThread(
            environmentID: "env-1", threadID: id, threadTitle: id, projectTitle: "goat", hasPendingApprovals: approvals, hasPendingUserInput: input,
            runStatus: approvals || input ? nil : "running", runEndedAt: nil, updatedAt: Date(timeIntervalSince1970: 1_000)
        )
        thread.approval = approval
        thread.runID = runID
        return thread
    }

    private func build(_ threads: [LocalActivityThread]) throws -> AgentActivityContent {
        try XCTUnwrap(LocalAgentActivity.build(threads: threads, now: Date(timeIntervalSince1970: 1_010)))
    }

    func testOneRowHasButtonsAndAStaleCardHasNone() throws {
        let request = AgentActivityApproval(itemID: "i", text: "make")
        let both = try build([row("run", runID: "r1"), row("ask", approvals: true, approval: request), row("ask2", approvals: true, approval: request)])
        XCTAssertEqual(both.activities.compactMap(\.approval).count, 1)
        XCTAssertEqual(both.activities.compactMap(\.runID), [])
        XCTAssertEqual(try build([row("run", runID: "r1"), row("run2", runID: "r2")]).activities.compactMap(\.runID).count, 1)
        XCTAssertEqual(try build([row("run", runID: "r1"), row("ask", input: true)]).activities.compactMap(\.runID), [], "something waits")
        let stale = both.staleProjection()
        XCTAssertTrue(stale.activities.allSatisfy { $0.approval == nil && $0.runID == nil })
    }

    func testTheLargestCardFitsAndKeepsItsButtons() throws {
        for length in [60, 400] {
            let threads = (0..<8).map { index in
                var thread = row("t\(index)")
                thread.threadTitle = String(repeating: "가", count: length)
                return thread
            }
            let request = AgentActivityApproval(itemID: String(repeating: "i", count: 120), text: String(repeating: "나", count: 160))
            let full = try build(threads + [row("ask", approvals: true, approval: request)])
            XCTAssertLessThan(try JSONEncoder().encode(full).count, 4_000)
            XCTAssertEqual(full.activities.first?.approval, request)
            XCTAssertEqual(full.activeCount, 9)
            XCTAssertEqual(full.activities.count == LocalAgentActivity.maxRows, length == 60)
        }
    }

    func testACardOfAnOlderBuildDecodes() throws {
        let card = try build([row("ask", approvals: true)])
        let old = String(decoding: try JSONEncoder().encode(card), as: UTF8.self)
        XCTAssertFalse(old.contains("\"approval\":"))
        XCTAssertFalse(old.contains("runID"))
        XCTAssertEqual(try JSONDecoder().decode(AgentActivityContent.self, from: Data(old.utf8)), card)
    }

    // MARK: A tap, against a paired computer

    private struct Phone {
        let client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, socket: String, lists: Lists

        func sent(_ method: String) -> [[String: Any]] {
            bridge.recordedRPCs.filter { $0.method == method }.map { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) ?? [:] }
        }
    }

    /// What the computer answers when it is asked for its Inbox again. Nil never answers.
    private final class Lists: @unchecked Sendable {
        private let lock = NSLock()
        private var value: [[String: Any]]?
        private var count = 0
        init(_ value: [[String: Any]]?) { self.value = value }
        var items: [[String: Any]]? { get { lock.withLock { value } } set { lock.withLock { value = newValue } } }
        var answered: Int { lock.withLock { count } }
        func noteAnswer() { lock.withLock { count += 1 } }
    }

    private nonisolated static func request(_ id: String = "a1", prompt: String? = "make") -> [String: Any] {
        [
            "id": "pending:\(thread):\(id)", "source": "pending_request", "kind": "approval", "status": "open", "title": "Run a command",
            "from": ["threadId": thread], "createdAt": "2026-12-23T08:00:00Z",
            "pending": ["threadId": thread, "requestId": id, "kind": "approval", "approval": ["kind": "command"].merging(prompt.map { ["prompt": $0] } ?? [:]) { $1 }],
        ]
    }

    private func phone(asked: [[String: Any]]?, connected: Bool = true) async throws -> Phone {
        let bridge = FakeNativeClientBridge(), store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: Self.env, nodeID: Host.hubNode, displayName: "Hub", remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
            relays: ["wss://relay.goat.si"], direct: [], hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        let lists = Lists(asked)
        guard connected else { return Phone(client: client, bridge: bridge, socket: "", lists: lists) }
        _ = try await client.loadWorkspaceSnapshot()
        let socket = bridge.openedSockets.first?.socketID ?? "sock"
        bridge.triggerWake(with: NativeChangeBatch(changes: [
            .socketStateChanged(environmentID: Self.env, socketID: socket, state: "connected", detail: nil),
        ], hasMore: false))
        await client.waitForDrainIdle()
        let server = Host.Server()
        bridge.rpcStructuredResponder = { server.respond($0, $1) }
        bridge.emitInboundFrame(environmentID: Self.env, socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello", "environmentId": Self.env, "nodeId": Host.hubNode, "label": "Hub", "trustLevel": "owner", "platform": "darwin",
            "scopes": ["orchestration:read", "orchestration:operate"],
        ]))
        await client.waitForDrainIdle()
        return Phone(client: client, bridge: bridge, socket: socket, lists: lists)
    }

    private static func pause() async {
        try? await Task.sleep(for: .milliseconds(20)) // discipline-allow: test-fixed-sleep the step of a loop that waits for a condition
    }

    /// Plays the computer: answers each list that the phone asks for on purpose, until the test is over.
    private func serve(_ phone: Phone) -> Task<Void, Never> {
        Task { @MainActor in
            var answered: Set<String> = []
            while !Task.isCancelled {
                for text in phone.bridge.rawFramesSent.map(\.text) {
                    guard let frame = LiveGoatCoreClientProjections.parseJSONObject(text), frame["type"] as? String == "subscribe_inbox",
                          let subID = frame["subId"] as? String, subID.hasPrefix(InboxClientMemory.freshListPrefix),
                          let items = phone.lists.items, answered.insert(subID).inserted else { continue }
                    phone.bridge.emitInboundFrame(environmentID: Self.env, socketID: phone.socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                        "type": "inbox", "subId": subID, "items": items,
                    ]))
                    phone.lists.noteAnswer()
                }
                await Self.pause()
            }
        }
    }

    private func answer(_ approve: Bool = true, id: String = "a1") -> LiveActivityAction {
        .answer(environmentID: Self.env, threadID: Self.thread, shown: AgentActivityApproval(itemID: "pending:\(Self.thread):\(id)", text: text), approve: approve)
    }

    private func runtime(_ client: LiveGoatCoreClient) -> BootstrapAgentActivityRuntime {
        BootstrapAgentActivityRuntime(
            capabilities: AdaptiveDriverCapabilities(
                isRunningUnderTests: true, isSimulator: false, isPersonalTeamBuild: false, liveActivitiesSupported: false, watchConnectivitySupported: false
            ),
            notificationCenter: NotificationCenter(), clientProvider: { client }
        )
    }

    func testAnApprovalNamesTheHostsOwnRequest() async throws {
        let phone = try await phone(asked: [Self.request()]), server = serve(phone)
        defer { server.cancel() }
        await runtime(phone.client).perform(answer())
        let sent = phone.sent("resolve_request")
        XCTAssertEqual(sent.count, 1)
        XCTAssertEqual(sent.first?["requestId"] as? String, "a1")
        XCTAssertEqual(sent.first?["outcome"] as? String, "accept")
    }

    func testTwoTapsSendOneAnswer() async throws {
        let phone = try await phone(asked: [Self.request()]), server = serve(phone), runtime = runtime(phone.client)
        defer { server.cancel() }
        let approve = answer(true), deny = answer(false)
        async let first: Void = runtime.perform(approve)
        async let second: Void = runtime.perform(deny)
        _ = await (first, second)
        await runtime.perform(deny)
        XCTAssertEqual(phone.sent("resolve_request").count, 1)
    }

    func testARequestThatChangedOrIsGoneGetsNoAnswer() async throws {
        for asked in [[Self.request(prompt: "make clean")], [Self.request("a2")], [], [Self.request(), Self.request("a2")]] {
            let phone = try await phone(asked: asked), server = serve(phone)
            defer { server.cancel() }
            await runtime(phone.client).perform(answer())
            XCTAssertEqual(phone.sent("resolve_request").count, 0, "\(asked.count)")
        }
    }

    func testARequestThatDoesNotSayWhatItIsForGetsNoAnswer() async throws {
        let phone = try await phone(asked: [Self.request(prompt: nil)]), server = serve(phone)
        defer { server.cancel() }
        let shown = AgentActivityApproval(itemID: "pending:\(Self.thread):a1", text: "Run a command")
        await runtime(phone.client).perform(.answer(environmentID: Self.env, threadID: Self.thread, shown: shown, approve: true))
        XCTAssertEqual(phone.sent("resolve_request").count, 0)
    }

    func testAComputerThatDoesNotAnswerGetsNothingLater() async throws {
        let phone = try await phone(asked: nil), server = serve(phone)
        defer { server.cancel() }
        await runtime(phone.client).perform(answer(), timeLimit: .milliseconds(300))
        phone.lists.items = [Self.request()]
        for _ in 0..<500 where phone.lists.answered == 0 { await Self.pause() }
        XCTAssertEqual(phone.lists.answered, 1, "the list came after the time limit")
        await phone.client.waitForDrainIdle()
        XCTAssertEqual(phone.sent("resolve_request").count, 0)
        XCTAssertEqual(phone.bridge.outboxEntries.count, 0, "an answer from the card never waits in the outbox")
    }

    func testAColdAppDialsTheComputerItself() async throws {
        let phone = try await phone(asked: nil, connected: false)
        XCTAssertEqual(phone.bridge.openedSockets.count, 0)
        await runtime(phone.client).perform(answer(), timeLimit: .milliseconds(300))
        XCTAssertEqual(phone.bridge.openedSockets.first?.nodeID, Host.hubNode)
        XCTAssertEqual(phone.sent("resolve_request").count, 0)
    }

    func testACardWhoseComputerCannotBeReachedStaysWithoutButtons() async throws {
        let phone = try await phone(asked: nil, connected: false)
        let driver = CardDriver(try build([row(Self.thread, approvals: true, approval: AgentActivityApproval(itemID: "i", text: "make"))]))
        let runtime = BootstrapAgentActivityRuntime(
            notificationCenter: NotificationCenter(), liveActivityDriverFactory: { driver }, watchDriverFactory: { nil },
            liveActivitiesEnabledProvider: { true }, clientProvider: { phone.client }
        )
        await runtime.perform(answer(), timeLimit: .milliseconds(200))
        await runtime.publish(snapshot: try await phone.client.loadWorkspaceSnapshot())
        XCTAssertEqual(driver.ended, 0)
        XCTAssertEqual(driver.content.activities.map(\.phase), [.stale])
        XCTAssertNil(driver.content.activities.first?.approval)
        runtime.stopOnMainActor()
    }

    func testStopNeedsTheRunThatIsStillRunning() async throws {
        func started(_ run: String) -> [String: Any] { ["type": "run.started", "seq": 3, "runId": run] }
        func items(_ run: String) -> [[String: Any]] { (4..<104).map { ["type": "item.completed", "seq": $0, "runId": run, "item": ["id": "i\($0)"]] } }
        let finished: [String: Any] = ["type": "run.finished", "seq": 200, "runId": "r1"]
        for (name, lines, stops) in [
            ("running", [started("r1")], 1), ("another run", [started("r2")], 0), ("a long run", items("r1"), 1),
            ("another long run", items("r2"), 0),
            ("a late line of an earlier run", [started("r2")] + items("r2") + items("r1").suffix(1), 0), ("finished", items("r1") + [finished], 0), ("nothing", [], 0),
        ] {
            let phone = try await phone(asked: nil)
            let newest = LiveGoatCoreClientProjections.encodeJSON(["page": ["lines": Array(lines.suffix(100))]])
            let older = LiveGoatCoreClientProjections.encodeJSON(["page": ["lines": Array(lines.dropLast(100))]])
            phone.bridge.rpcStructuredResponder = { method, params in
                let before = LiveGoatCoreClientProjections.parseJSONObject(params)?["before"] as? Int ?? 0
                let answer = before < 1_000 ? older : newest
                return (true, method == "read_page" ? answer : "{}", nil, nil)
            }
            let runtime = runtime(phone.client)
            await runtime.perform(.stop(environmentID: Self.env, threadID: Self.thread, runID: "r1"))
            await runtime.perform(.stop(environmentID: Self.env, threadID: Self.thread, runID: "r1"))
            XCTAssertEqual(phone.sent("stop_thread").count, stops, name)
        }
    }

    // MARK: The watch

    func testAWatchAnswerNamesTheHostsOwnRequest() async throws {
        let phone = try await phone(asked: nil)
        phone.bridge.emitInboundFrame(environmentID: Self.env, socketID: phone.socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "inbox", "items": [Self.request()],
        ]))
        await phone.client.waitForDrainIdle()
        let itemID = "pending:\(Self.thread):a1"
        let decision = await InboxAnswerRef.decisionID(environmentID: Self.env, threadID: Self.thread, itemID: itemID, for: phone.client)
        try await phone.client.resolveDecision(decisionID: decision, action: .approve)
        XCTAssertEqual(phone.sent("resolve_request").last?["requestId"] as? String, "a1")
    }
}
