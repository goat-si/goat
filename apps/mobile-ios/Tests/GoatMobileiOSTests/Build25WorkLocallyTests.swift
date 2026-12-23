import XCTest
@testable import GoatMobileiOSCore

/// "Work locally" against a machine that answers as `change_thread_workspace` and `start_thread` do: a thread without a ready
/// worktree has no folder and cannot be moved, and a new thread takes only files that no other thread has.
@MainActor
final class Build25WorkLocallyTests: XCTestCase {
    private lazy var client: LiveGoatCoreClient = {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: "env-1", nodeID: "node-1", displayName: "Studio", remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: [], direct: [], hostAddress: "", routeKindRaw: "tailscale_direct"
        )])
        return LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
    }()
    private let bridge = FakeNativeClientBridge()
    private let setup = ThreadWorktreeSetupController()
    private let script = Script()
    private var opened: [GoatThreadRef] = []

    /// What the machine answers, changed between tries.
    private final class Script: @unchecked Sendable {
        private let lock = NSLock()
        private var refusals: [String: String] = [:]
        private var storedLines: [[String: Any]] = []
        var lines: [[String: Any]] { get { lock.withLock { storedLines } } set { lock.withLock { storedLines = newValue } } }
        func refuse(_ method: String, _ message: String?) { lock.withLock { refusals[method] = message } }
        func refusal(_ method: String) -> String? { lock.withLock { refusals[method] } }

        private var uploads = 0
        private var starts: [String: String] = [:]
        private var losesAnswer = false
        /// Every upload gets an id of its own.
        func nextUpload() -> String { lock.withLock { uploads += 1; return "att-new-\(uploads)" } }
        var upload: String { lock.withLock { "att-new-\(uploads)" } }
        var threads: Int { lock.withLock { starts.count } }
        func loseNextAnswer() { lock.withLock { losesAnswer = true } }
        /// A repeated command starts nothing new, and one with other contents is refused (`dedupe_cache.rs`).
        func start(_ params: String, id: String) -> (Bool, String?, String?) {
            lock.withLock {
                if let known = starts[id], known != params { return (false, nil, "clientRequestId was already used with different arguments") }
                starts[id] = params
                if losesAnswer { losesAnswer = false; return (false, nil, "RPC 'start_thread' timed out") }
                return (true, #"{"threadId":"thr-new"}"#, nil)
            }
        }
    }

    private func screen(_ first: [String: Any], after: [[String: Any]] = [], card extra: [String: Any] = [:]) async throws -> ThreadDetailViewModel {
        slowNetShortTimings(client)
        script.lines = [["v": 1, "seq": 1, "at": "2026-12-23T01:00:00Z", "type": "input.accepted", "from": ["kind": "user"]].merging(first) { $1 }] + after
        script.refuse("change_thread_workspace", "cwd must be an absolute path.")
        bridge.rpcResponder = { [script, bridge, threadID] method, params in
            if let refusal = script.refusal(method) { return (false, nil, refusal) }
            switch method {
            case "read_page": return (true, LiveGoatCoreClientProjections.encodeJSON(["type": "page", "threadId": threadID, "lines": script.lines, "hasMore": false]), nil)
            case "start_thread": return script.start(params, id: bridge.recordedRPCs.last { $0.method == method }?.clientRequestID ?? "")
            case "create_asset_url": return (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok/shot.png","expiresAt":4102444800000}}"#, nil)
            case "create_attachment_upload_url":
                return (true, #"{"attachmentUpload":{"attachmentId":"\#(script.nextUpload())","relativeUrl":"/api/attachments/upload/tok","expiresAt":4102444800000}}"#, nil)
            default: return (true, "{}", nil)
            }
        }
        bridge.penHttpFetchHandler = { _, _ in PenHttpBinaryResponse(status: 200, contentType: "image/png", data: Data("png".utf8)) }
        bridge.penHttpUploadHandler = { [script] _ in
            PenHttpUploadResponse(status: 200, body: #"{"type":"image","id":"\#(script.upload)","name":"shot.png","mimeType":"image/png","sizeBytes":3}"#)
        }
        _ = try await client.loadWorkspaceSnapshot()
        await client.waitForDrainIdle()
        let socket = bridge.openedSockets.last?.socketID ?? ""
        for frame: [String: Any] in [
            ["type": "phone_hello", "environmentId": "env-1", "nodeId": "node-1", "label": "Studio", "scopes": ["orchestration:read", "orchestration:operate"]],
            ["type": "card_changed", "subId": "cards", "card": [
                "id": threadID, "title": "Fix login", "status": "queued", "appliedSeq": 9, "projectId": "proj-1",
                "updatedAt": "2026-12-23T01:00:05Z", "createdAt": "2026-12-23T01:00:00Z",
            ].merging(extra) { $1 }],
        ] { bridge.emitInboundFrame(environmentID: "env-1", socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame)) }
        let screen = ThreadDetailViewModel(threadID: "env-1::\(threadID)", machineID: "env-1", client: client)
        slowNetSeed(screen)
        await screen.load()
        screen.composerConfig = ComposerConfiguration(modelID: "claude-opus", modelLabel: "Opus", providerInstanceID: "claude")
        setup.applySnapshot(WorktreeSetupSnapshot(threadID: "env-1::\(threadID)", phase: .running, startedAt: Date(), sequence: 1))
        return screen
    }

    private func params(_ method: String) -> [[String: Any]] {
        bridge.recordedRPCs.filter { $0.method == method }.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
    }

    /// Each test has a thread of its own: the app remembers for its lifetime which ones went on elsewhere.
    private lazy var threadID = "thr-\(UUID().uuidString.lowercased())"

    private func workLocally(_ screen: ThreadDetailViewModel) async { await screen.workLocally(cancelling: setup) { opened.append($0) } }

    func testTheWaitingMessageStartsALocalThread() async throws {
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"])
        XCTAssertTrue(screen.canWorkLocally)
        await workLocally(screen)
        XCTAssertNil(screen.workspaceActions.failure)
        let steps = bridge.recordedRPCs.map(\.method).filter { ["cancel_worktree_setup", "change_thread_workspace", "start_thread"].contains($0) }
        XCTAssertEqual(steps, ["cancel_worktree_setup", "start_thread"])
        let start = try XCTUnwrap(params("start_thread").first)
        XCTAssertEqual(start["text"] as? String, "Fix the login")
        XCTAssertEqual(start["projectId"] as? String, "proj-1")
        XCTAssertEqual((start["workspaceStrategy"] as? [String: Any])?["type"] as? String, "root")
        XCTAssertEqual(opened, [GoatThreadRef(environmentId: "env-1", threadId: "thr-new")])
        XCTAssertTrue(screen.workspaceActions.leftWorktree)
        let again = ThreadDetailViewModel(threadID: "env-1::\(threadID)", machineID: "env-1", client: client)
        slowNetSeed(again)
        await again.load()
        XCTAssertNotNil(again.waitingMessages)
        XCTAssertFalse(again.canWorkLocally, "opened again, the thread does not offer to start its messages twice")
        screen.workspaceActions.setupChanged(isRunning: false)
        XCTAssertTrue(screen.workspaceActions.leftWorktree)
        screen.workspaceActions.setupChanged(isRunning: true)
        XCTAssertFalse(screen.workspaceActions.leftWorktree, "a later setup shows its own end")
    }

    func testTheFilesOfTheMessageAreSentAgain() async throws {
        let file: [String: Any] = ["type": "image", "id": "att-old", "name": "shot.png", "mimeType": "image/png", "sizeBytes": 3]
        let screen = try await screen(["inputId": "in-1", "text": "Look at this", "attachments": [file]])
        await workLocally(screen)
        XCTAssertNil(screen.workspaceActions.failure)
        XCTAssertEqual(params("create_asset_url").first?["attachmentId"] as? String, "att-old")
        let sent = try XCTUnwrap(params("start_thread").first?["attachments"] as? [[String: Any]])
        XCTAssertEqual(sent.map { $0["id"] as? String }, ["att-new-1"])
    }

    func testAFileThatCannotBeReadChangesNothing() async throws {
        let file: [String: Any] = ["type": "image", "id": "att-old", "name": "shot.png", "mimeType": "image/png", "sizeBytes": 3]
        let screen = try await screen(["inputId": "in-1", "text": "Look at this", "attachments": [file]])
        script.refuse("create_asset_url", "attachment not found")
        await workLocally(screen)
        XCTAssertEqual(screen.workspaceActions.failure?.action, .workLocally)
        XCTAssertTrue(params("cancel_worktree_setup").isEmpty)
        XCTAssertTrue(params("start_thread").isEmpty)
        XCTAssertTrue(opened.isEmpty)
    }

    func testNothingStartsWhenTheSetupCannotBeCancelled() async throws {
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"])
        script.refuse("cancel_worktree_setup", "missing scope")
        await workLocally(screen)
        XCTAssertNotNil(setup.cancelErrorMessage)
        XCTAssertTrue(params("start_thread").isEmpty)
        XCTAssertFalse(screen.workspaceActions.leftWorktree)
    }

    func testAnotherTryAfterALostAnswerStartsTheSameThread() async throws {
        let file: [String: Any] = ["type": "image", "id": "att-old", "name": "shot.png", "mimeType": "image/png", "sizeBytes": 3]
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login", "attachments": [file]])
        script.loseNextAnswer()
        await workLocally(screen)
        XCTAssertEqual(screen.workspaceActions.failure?.action, .workLocally)
        XCTAssertFalse(screen.workspaceActions.leftWorktree, "the card shows the reason and offers the action again")
        let again = ThreadDetailViewModel(threadID: "env-1::\(threadID)", machineID: "env-1", client: client)
        slowNetSeed(again)
        await again.load()
        await workLocally(again)
        XCTAssertNil(again.workspaceActions.failure)
        XCTAssertEqual(opened.count, 1)
        let ids = bridge.recordedRPCs.filter { $0.method == "start_thread" }.map(\.clientRequestID)
        XCTAssertEqual(ids.count, 2)
        XCTAssertEqual(ids.first, ids.last, "the machine knows the repeated command")
        XCTAssertEqual(params("cancel_worktree_setup").count, 1)
        XCTAssertEqual(script.threads, 1)
        XCTAssertEqual(params("create_attachment_upload_url").count, 1, "the files are not sent again")
    }

    // MARK: Restarts (Build 27, P3-A1)

    private lazy var journalFile = FileManager.default.temporaryDirectory.appendingPathComponent("work-locally-\(UUID().uuidString).json")

    /// The app ends and starts again: memory is gone, the file is there.
    private func restart() async -> ThreadDetailViewModel {
        ThreadDetailViewModel.workLocallyJournal = ThreadWorkLocallyJournal(file: journalFile)
        let screen = ThreadDetailViewModel(threadID: "env-1::\(threadID)", machineID: "env-1", client: client)
        slowNetSeed(screen)
        await screen.load()
        screen.composerConfig = ComposerConfiguration(modelID: "claude-opus", modelLabel: "Opus", providerInstanceID: "claude")
        return screen
    }

    private func useJournalOnDisk() {
        ThreadDetailViewModel.workLocallyJournal = ThreadWorkLocallyJournal(file: journalFile)
        addTeardownBlock { @MainActor [journalFile] in
            ThreadDetailViewModel.workLocallyJournal = .shared
            try? FileManager.default.removeItem(at: journalFile)
        }
    }

    private var startIDs: [String?] { bridge.recordedRPCs.filter { $0.method == "start_thread" }.map(\.clientRequestID) }

    func testALostLocalStartIsRepeatedWordForWordAfterARestart() async throws {
        useJournalOnDisk()
        let first = try await screen(["inputId": "in-1", "text": "Fix the login"])
        script.loseNextAnswer()
        await workLocally(first)
        let again = await restart()
        XCTAssertTrue(again.canWorkLocally)
        await workLocally(again)
        XCTAssertEqual(startIDs.count, 2)
        XCTAssertEqual(startIDs.first, startIDs.last, "the machine knows the repeated command")
        XCTAssertEqual(params("start_thread").compactMap { $0["text"] as? String }, ["Fix the login", "Fix the login"])
        XCTAssertEqual(script.threads, 1)
        XCTAssertEqual(opened.count, 1)
    }

    func testAThreadThatMovedOffersNothingAfterARestart() async throws {
        useJournalOnDisk()
        await workLocally(try await screen(["inputId": "in-1", "text": "Fix the login"]))
        let again = await restart()
        XCTAssertNotNil(again.waitingMessages, "the old thread still holds its messages")
        XCTAssertFalse(again.canWorkLocally)
        await workLocally(again)
        XCTAssertEqual(startIDs.count, 1)
    }

    func testTheRecordIsOnDiskBeforeTheStartLeaves() async throws {
        useJournalOnDisk()
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"])
        let file = journalFile, answer = bridge.rpcResponder, seen = SendableBox(false)
        bridge.rpcResponder = { method, params in
            if method == "start_thread" { seen.value = FileManager.default.fileExists(atPath: file.path) }
            return answer?(method, params) ?? (true, "{}", nil)
        }
        await workLocally(screen)
        XCTAssertTrue(seen.value)
    }

    func testWithoutARecordNothingStarts() async throws {
        // A folder that is a file cannot hold the record.
        let blocked = FileManager.default.temporaryDirectory.appendingPathComponent("blocked-\(UUID().uuidString)")
        try Data().write(to: blocked)
        addTeardownBlock { @MainActor in
            ThreadDetailViewModel.workLocallyJournal = .shared
            try? FileManager.default.removeItem(at: blocked)
        }
        ThreadDetailViewModel.workLocallyJournal = ThreadWorkLocallyJournal(file: blocked.appendingPathComponent("journal.json"))
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"])
        await workLocally(screen)
        await workLocally(screen)
        XCTAssertEqual(startIDs.count, 0, "not on another tap either")
        XCTAssertEqual(screen.workspaceActions.failure?.action, .workLocally)
    }

    func testAStartTheMachineMayHaveForgottenIsNotRepeatedByItself() async throws {
        useJournalOnDisk()
        let first = try await screen(["inputId": "in-1", "text": "Fix the login"])
        script.loseNextAnswer()
        await workLocally(first)
        let again = await restart(), later = Date().addingTimeInterval(26 * 60)
        await again.workLocally(cancelling: setup, now: later) { opened.append($0) }
        XCTAssertEqual(startIDs.count, 1, "the first tap only says so")
        XCTAssertEqual(again.workspaceActions.failure?.message, ThreadDetailCopy.mayHaveStarted())
        await again.workLocally(cancelling: setup, now: later) { opened.append($0) }
        XCTAssertEqual(startIDs.count, 2, "the next one decides")
        XCTAssertNotEqual(startIDs.first, startIDs.last)
    }

    func testARepeatThatDoesNotReachTheMachineKeepsTheRecord() async throws {
        useJournalOnDisk()
        let first = try await screen(["inputId": "in-1", "text": "Fix the login"])
        script.loseNextAnswer()
        await workLocally(first)
        script.refuse("start_thread", "not_available: the machine is offline")
        await workLocally(first)
        script.refuse("start_thread", nil)
        await workLocally(first)
        XCTAssertEqual(Set(startIDs).count, 1, "all three are the same command")
        XCTAssertEqual(script.threads, 1)
    }

    func testARemovedComputerLeavesNoMessageButTheThreadsThatMoved() throws {
        addTeardownBlock { [journalFile] in try? FileManager.default.removeItem(at: journalFile) }
        let journal = ThreadWorkLocallyJournal(file: journalFile)
        func ref(_ computer: String, _ thread: String) -> GoatThreadRef { GoatThreadRef(environmentId: computer, threadId: thread) }
        func start(_ computer: String) -> LocalThreadStart { LocalThreadStart(paramsJSON: "{}", transportEnvironmentID: computer, ownerEnvironmentID: computer) }
        try journal.willSend(start("env-1"), for: ref("env-1", "a"))
        try journal.willSend(start("env-2"), for: ref("env-2", "a"))
        try journal.moved(ref("env-1", "b"))
        try journal.discardStarts(environmentID: "env-1")
        let after = ThreadWorkLocallyJournal(file: journalFile)
        XCTAssertNil(try after.unanswered(ref("env-1", "a")))
        XCTAssertNotNil(try after.unanswered(ref("env-2", "a")))
        XCTAssertTrue(after.hasMoved(ref("env-1", "b")))
    }

    func testAnEditedAndReorderedQueueIsWhatStarts() async throws {
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"], after: [
            ["v": 1, "seq": 2, "at": "2026-12-23T01:00:01Z", "type": "input.accepted", "from": ["kind": "user"], "inputId": "in-2", "text": "Then add a test"],
            ["v": 1, "seq": 3, "at": "2026-12-23T01:00:02Z", "type": "input.changed", "inputId": "in-1", "text": "Fix the logout"],
            ["v": 1, "seq": 4, "at": "2026-12-23T01:00:03Z", "type": "input.changed", "inputId": "in-1", "position": 1],
        ])
        await workLocally(screen)
        XCTAssertEqual(params("start_thread").first?["text"] as? String, "Then add a test\n\nFix the logout")
    }

    func testTheAccountAndTheMentionsGoWithTheMessage() async throws {
        let app: [String: Any] = ["kind": "app", "mentionId": "m-1", "appBundleId": "com.apple.Safari", "name": "Safari"]
        let screen = try await screen(["inputId": "in-1", "text": "Look at [App: Safari; ref=m-1]", "contextRecords": [app]])
        screen.composerConfig.providerInstanceID = "claude-work"
        await workLocally(screen)
        let start = try XCTUnwrap(params("start_thread").first)
        XCTAssertEqual((start["modelSelection"] as? [String: Any])?["instanceId"] as? String, "claude-work")
        XCTAssertEqual((start["contextRecords"] as? [[String: Any]])?.compactMap { $0["mentionId"] as? String }, ["m-1"])
    }

    func testAnUnknownModelStopsBeforeTheSetupIsCancelled() async throws {
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"])
        screen.composerConfig = ComposerConfiguration()
        await workLocally(screen)
        XCTAssertEqual(screen.workspaceActions.failure?.action, .workLocally)
        XCTAssertTrue(params("cancel_worktree_setup").isEmpty)
        XCTAssertTrue(params("start_thread").isEmpty)
    }

    func testAThreadWithWorkOfItsOwnIsNotStartedAgain() async throws {
        let started: [String: Any] = ["v": 1, "seq": 2, "type": "run.started", "runId": "r1", "at": "2026-12-23T01:00:01Z"]
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"], after: [started])
        XCTAssertFalse(screen.canWorkLocally)
        await workLocally(screen)
        XCTAssertTrue(params("start_thread").isEmpty)
        XCTAssertTrue(params("cancel_worktree_setup").isEmpty)
    }

    // MARK: A failed setup that is tried again

    private func failure(_ seq: Int, id: String) -> [String: Any] {
        ["v": 1, "seq": seq, "at": "2026-12-23T01:00:0\(seq)Z", "type": "item.completed", "runId": "run-\(id)", "item": [
            "id": id, "type": "workspace_preparation", "error": "setup.sh failed", "canRetry": true,
        ]]
    }

    private func isPreparing(_ seq: Int) -> [String: Any] {
        ["v": 1, "seq": seq, "at": "2026-12-23T01:00:0\(seq)Z", "type": "thread.changed", "workspace": ["preparation": "preparing"]]
    }

    /// The retried setup runs the waiting message. A second thread with it would do the same work twice.
    func testAFailedSetupThatIsTriedAgainKeepsItsMessage() async throws {
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"], after: [failure(2, id: "prep-1")])
        setup.applySnapshot(WorktreeSetupSnapshot(threadID: "env-1::\(threadID)", phase: .failed, sequence: 2))
        XCTAssertTrue(screen.canWorkLocally, "nothing runs the message after a failure")

        script.lines += [isPreparing(3)]
        await screen.refreshSilently(afterSave: false)
        XCTAssertFalse(screen.canWorkLocally)
        screen.composerConfig = ComposerConfiguration(modelID: "claude-opus", modelLabel: "Opus", providerInstanceID: "claude")
        await workLocally(screen)
        XCTAssertNil(screen.workspaceActions.failure)
        XCTAssertTrue(params("start_thread").isEmpty)
        XCTAssertTrue(opened.isEmpty)

        script.lines += [failure(4, id: "prep-2")]
        await screen.refreshSilently(afterSave: false)
        XCTAssertTrue(screen.canWorkLocally, "the next failure leaves the message waiting again")
    }

    /// On a slow link the page after an accepted retry may not arrive, and the screen still shows the old failure.
    func testAnAcceptedRetryCountsBeforeThePageShowsIt() async throws {
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"], after: [failure(2, id: "prep-1")])
        script.refuse("read_page", "RPC 'read_page' timed out")
        await screen.retryWorkspacePreparation(runID: "run-prep-1", skipsSetup: false)
        XCTAssertEqual(params("retry_thread").count, 1)
        XCTAssertFalse(screen.canWorkLocally)
        await workLocally(screen)
        XCTAssertTrue(params("start_thread").isEmpty)
    }

    func testARefusedRetryLeavesTheMessageWaiting() async throws {
        let screen = try await screen(["inputId": "in-1", "text": "Fix the login"], after: [failure(2, id: "prep-1")])
        script.refuse("retry_thread", "missing scope")
        await screen.retryWorkspacePreparation(runID: "run-prep-1", skipsSetup: false)
        XCTAssertTrue(screen.canWorkLocally)
    }

    /// The retry may come from the computer while the files of the message are being sent again.
    func testARetryDuringThePreparationStopsTheMove() async throws {
        let file: [String: Any] = ["type": "image", "id": "att-old", "name": "shot.png", "mimeType": "image/png", "sizeBytes": 3]
        let screen = try await screen(
            ["inputId": "in-1", "text": "Fix the login", "attachments": [file]], after: [failure(2, id: "prep-1")]
        )
        let sending = Gate()
        let upload = bridge.penHttpUploadHandler
        bridge.penHttpUploadHandler = { request in sending.pass(); return try upload?(request) ?? PenHttpUploadResponse(status: 500, body: "") }
        let move = Task { await self.workLocally(screen) }
        await eventually("the file is on its way") { sending.isReached }
        script.lines += [isPreparing(3)]
        await screen.refreshSilently(afterSave: false)
        sending.open()
        await move.value
        XCTAssertTrue(params("start_thread").isEmpty)
        XCTAssertTrue(opened.isEmpty)
    }

    /// Holds a background call until the test lets it go, 10 s at most.
    private final class Gate: @unchecked Sendable {
        private let lock = NSLock(), opened = DispatchSemaphore(value: 0)
        private var reached = false
        var isReached: Bool { lock.withLock { reached } }
        func pass() {
            lock.withLock { reached = true }
            _ = opened.wait(timeout: .now() + 10)
        }
        func open() { opened.signal() }
    }
}
