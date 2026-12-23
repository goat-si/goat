import XCTest
@testable import GoatMobileiOSCore

/// Build 29: what the browser shows after a disconnect, and the name of a scheduled task in the thread.
@MainActor
final class Build29StabilityTests: XCTestCase {
    private func eventually(_ what: String, _ condition: @MainActor () -> Bool) async {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while !condition(), ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertTrue(condition(), what)
    }

    // MARK: Remote browser

    /// The state of a new subscriber comes after the load has failed. Both say the same.
    func testADisconnectAfterAFailedLoadLeavesItFailed() async {
        let service = PreviewRemoteBrowserService()
        await service.setOffline(true)
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        await model.load()
        for _ in 0..<200 { await Task.yield() }
        XCTAssertEqual(model.loadState, .failed("Machine is not connected."))
        await service.pushSessionState(.disconnected)
        for _ in 0..<200 { await Task.yield() }
        XCTAssertEqual(model.loadState, .failed("Machine is not connected."))
        XCTAssertNil(model.unavailableReason)
        model.teardown()
    }

    /// The machine leaves while the first load waits. No spinner stays behind, and an answer that still comes opens a browser
    /// that says so.
    func testADisconnectDuringTheFirstLoadFailsItUntilAnAnswerComes() async {
        let service = HeldBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        let load = Task { await model.load() }
        await eventually("the load waits") { service.isWaiting }
        await service.base.pushSessionState(.disconnected)
        await eventually("failed") { model.loadState == .failed("Machine is not connected.") }
        service.answer()
        await load.value
        XCTAssertEqual(model.loadState, .live)
        XCTAssertEqual(model.unavailableReason, .disconnected)
        XCTAssertFalse(model.hasControlLease)
        await service.base.pushSessionState(.connected(generation: 5))
        await eventually("a picture") { model.frame != nil }
        XCTAssertNil(model.unavailableReason)
        model.teardown()
    }

    /// A browser that was open says that its machine left, and keeps its controls in place.
    func testADisconnectOfAnOpenBrowserStaysAnOpenBrowser() async {
        let service = PreviewRemoteBrowserService()
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        await model.load()
        XCTAssertEqual(model.loadState, .live)
        await service.setOffline(true)
        await eventually("disconnected") { model.unavailableReason == .disconnected }
        XCTAssertEqual(model.loadState, .live)
        XCTAssertFalse(model.hasControlLease)
        model.teardown()
    }

    // MARK: The rows below the lazy stack

    private func rows(_ ids: ClosedRange<Int>, streaming: Int? = nil) -> [ThreadFeedRow] {
        ids.map { id in
            guard id == streaming else { return .thinking(id: "r\(id)", label: "") }
            let item = ThreadMessageItem(id: "r\(id)", role: .assistant, authorLabel: "GOAT", body: "", timestampLabel: "", isStreaming: true)
            return .message(ThreadFeedMessageRow(
                message: ThreadFeedMessage(item: item, runID: nil, createdAt: .distantPast, updatedAt: .distantPast), showsAssistantMeta: false
            ))
        }
    }

    private func start(_ rows: [ThreadFeedRow], after before: [ThreadFeedRow]? = nil, mayLeave: (String) -> Bool = { _ in true }) -> Int {
        var eager = ThreadFeedEagerRows()
        if let before { _ = eager.start(in: before) { _ in false } }
        return eager.start(in: rows, mayLeave: mayLeave)
    }

    func testAReplyThatIsBeingWrittenNeverStandsInTheLazyStack() {
        XCTAssertEqual(start([]), 0)
        XCTAssertEqual(start(rows(1...3)), 0)
        XCTAssertEqual(start(rows(1...100)), 96, "a feed that was just opened")
        XCTAssertEqual(start(rows(1...100, streaming: 100)), 96)
        XCTAssertEqual(start(rows(1...100, streaming: 61)), 60, "many messages wait below it")
        XCTAssertEqual(start(rows(1...130, streaming: 100), after: rows(1...100)), 99, "the ones above it may go")
    }

    func testRowsAreHandedToTheLazyStackOnlyWhileNobodyLooks() {
        let open = rows(1...100)
        XCTAssertEqual(start(rows(1...101), after: open), 96, "a new row moves none of the others")
        XCTAssertEqual(start(rows(1...120), after: open), 96, "24 rows")
        XCTAssertEqual(start(rows(1...121), after: open), 109, "12 of 25 rows stay")
        XCTAssertEqual(start(rows(1...180), after: open) { _ in false }, 96, "the reader is somewhere else")
        XCTAssertEqual(start(rows(1...121), after: open) { $0 != "r104" }, 96, "one of them is on screen")
        XCTAssertEqual(start(rows(-50...100), after: open), 147, "an older page came above")
    }

    /// A fold takes rows away or gives them another ID. The rows that are left stay where they are.
    func testRowsThatAreLeftStayBelowTheLazyStack() {
        let open = rows(1...100)
        func without(_ gone: ClosedRange<Int>) -> [ThreadFeedRow] { rows(1...110).filter { row in !gone.contains { row.id == "r\($0)" } } }
        XCTAssertEqual(start(without(97...98), after: open), 96, "r99 is the first one now")
        XCTAssertEqual(start(without(90...97), after: open), 89, "neither the first one nor the one above it is left")
        XCTAssertEqual(start(rows(1...98), after: open), 94, "always the last four")
        XCTAssertEqual(start(rows(201...300), after: open), 96, "another feed")
    }

    // MARK: Web visuals in mounted rows

    /// Rows below the lazy stack are mounted wherever they are, and their visuals ask for a place there.
    func testAVisualBelowTheScreenNeverPausesOneThatIsSeen() {
        let pool = LiveHtmlWebViewPoolCoordinator(visibilityRestoreDebounce: .zero)
        let one = UUID(), other = UUID(), third = UUID()
        pool.acquire(slotID: "seen", holder: one)
        pool.reportVisibility(slotID: "seen", holder: one, isVisible: true)
        pool.acquire(slotID: "below 1", holder: other)
        pool.acquire(slotID: "below 2", holder: third)
        XCTAssertEqual(pool.activeSlotIDs, ["seen", "below 2"])
        pool.transition(to: .background)
        pool.transition(to: .memoryWarning)
        pool.beginForegroundRestore()
        XCTAssertTrue(pool.isActive(slotID: "seen"), "the first one back")
        // Out of sight it gives way again.
        pool.reportVisibility(slotID: "seen", holder: one, isVisible: false)
        pool.acquire(slotID: "below 1", holder: other)
        pool.acquire(slotID: "below 2", holder: third)
        XCTAssertEqual(pool.activeSlotIDs, ["below 1", "below 2"])
    }

    // MARK: Scheduled task title

    /// The Rust core answers with the tasks by their ID.
    func testTheTitleOfAScheduledTaskIsFoundByItsID() {
        func title(_ json: String, _ id: String = "sched_1") -> String? {
            ThreadAutomationMessageClassifier.scheduledTaskTitle(taskID: id, in: json)
        }
        XCTAssertEqual(title(#"{"data":{"hydrated":true,"tasks":{"sched_1":{"scheduledTaskId":"sched_1","title":" Nightly "},"sched_2":{"title":"Other"}}}}"#), "Nightly")
        XCTAssertEqual(title(#"{"tasks":{"sched_1":{"title":"Nightly"}}}"#), "Nightly")
        XCTAssertNil(title(#"{"tasks":{"sched_1":{"title":"  "}}}"#))
        XCTAssertNil(title(#"{"tasks":{"sched_2":{"title":"Other"}}}"#))
        XCTAssertEqual(title(#"{"scheduledTasks":[{"scheduledTaskId":"sched_1","title":"Nightly"}]}"#), "Nightly")
        XCTAssertEqual(title(#"{"data":{"tasks":[{"id":"sched_1","title":"Nightly"}]}}"#), "Nightly")
        XCTAssertNil(title("[]"))
    }

    // MARK: A new task after a failover

    private func liveClient() -> LiveGoatCoreClient {
        let machines = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        machines.savePairedMachines(["env-a", "env-b"].map { id in
            PersistedPairedMachineRecord(
                environmentID: id, nodeID: "node-\(id)", displayName: id,
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
        })
        machines.saveActiveMachineID("env-a")
        let client = LiveGoatCoreClient(bridge: FakeNativeClientBridge(), machineStore: machines, enableNetworkMonitor: false)
        client.lock.withLock {
            client.activeMachineID = "env-a"
            for id in ["env-a", "env-b"] {
                client.socketIDByEnv[id] = "sock-\(id)"
                client.connectionStatusByEnv[id] = .online
            }
        }
        return client
    }

    private func opened(_ ref: GoatThreadRef, on client: any GoatCoreClientProtocol) throws -> GoatThreadRef {
        let store = NewTaskDraftStore(fileURL: FileManager.default.temporaryDirectory.appendingPathComponent("b29-\(UUID().uuidString).json"))
        let models = NewTaskDraftModelCache(flow: NewTaskFlowStore(client: client, store: store))
        var route: GoatRoute?
        models.openThreads(on: client) { route = $0 }
        models.onOpenThread(ref)
        return try XCTUnwrap(route?.threadRef)
    }

    /// The header, Board and history of a thread get only its ID. It has to name the computer the task was started on.
    func testANewTaskKeepsItsComputerWhenAnotherOneBecomesActive() throws {
        let client = liveClient()
        let ref = try opened(GoatThreadRef(environmentId: "env-a", threadId: "thr-new"), on: client)
        XCTAssertEqual(ref.environmentId, "env-a")
        XCTAssertEqual(try client.resolveDevSurfaceThreadRoute(scopedOrRawThreadID: ref.threadId).transportEnvID, "env-a")
        client.lock.withLock { client.activeMachineID = "env-b" }
        let route = try client.resolveDevSurfaceThreadRoute(scopedOrRawThreadID: ref.threadId)
        XCTAssertEqual(route.transportEnvID, "env-a")
        XCTAssertEqual(route.rawThreadID, "thr-new")
        XCTAssertEqual(try opened(ref, on: client), ref, "an ID that names its computer stays as it is")
    }

    /// The threads of the Preview are listed without a computer in their ID.
    func testAPreviewTaskKeepsItsID() throws {
        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-new")
        XCTAssertEqual(try opened(ref, on: PreviewGoatCoreClient()), ref)
    }
}

/// Holds the first answer until the test lets it go.
private final class HeldBrowserService: RemoteBrowserServiceProtocol, @unchecked Sendable {
    let base = PreviewRemoteBrowserService()
    private let lock = NSLock()
    private var held: CheckedContinuation<Void, Never>?
    private var wasHeld = false

    var isWaiting: Bool { lock.withLock { held != nil } }
    func answer() { lock.withLock { let waiting = held; held = nil; return waiting }?.resume() }

    func capabilities() async throws -> RemoteBrowserCapabilities {
        await withCheckedContinuation { continuation in
            let passes = lock.withLock { () -> Bool in
                if wasHeld { return true }
                wasHeld = true
                held = continuation
                return false
            }
            if passes { continuation.resume() }
        }
        return .all
    }

    func sessionStates() -> AsyncStream<RemoteBrowserSessionState> { base.sessionStates() }
    func liveAccess(surface: RemoteBrowserSurface) async throws -> RemoteBrowserLiveAccess { .watchAndControl }
    func listTabs(threadId: String) async throws -> [RemoteBrowserTab] { try await base.listTabs(threadId: threadId) }
    func tabUpdates(threadId: String) -> AsyncStream<[RemoteBrowserTab]> { base.tabUpdates(threadId: threadId) }
    func frames(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserFrameEvent> {
        base.frames(surface: surface, threadId: threadId, tabId: tabId)
    }
    func controlUpdates(surface: RemoteBrowserSurface, threadId: String, tabId: String?) -> AsyncStream<RemoteBrowserControlState?> {
        base.controlUpdates(surface: surface, threadId: threadId, tabId: tabId)
    }
    func takeControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? { nil }
    func releaseControl(surface: RemoteBrowserSurface, threadId: String, tabId: String?) async throws -> RemoteBrowserControlState? { nil }
    func sendInput(
        surface: RemoteBrowserSurface, threadId: String, tabId: String?, event: RemoteBrowserInputEvent, session: UInt64?
    ) async throws -> UInt64 { 0 }
    func navigate(threadId: String, tabId: String?, url: String) async throws -> RemoteBrowserControlState? { nil }
    func stopBrowserControl(surface: RemoteBrowserSurface, reason: String) async throws {}
}
