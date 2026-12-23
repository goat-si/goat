import XCTest
@testable import GoatMobileiOSCore

/// Build 26, thread screen: fork, edit and resend (D1-NEW-13, D1-NEW-14, D1-NEW-15), and dates on the iOS 27.2 beta (D3-NEW-03).
@MainActor
final class Build26ThreadBranchTests: XCTestCase {
    private nonisolated static func json(_ value: [String: Any]) -> String { LiveGoatCoreClientProjections.encodeJSON(value) }

    private nonisolated static func turn(_ seq: Int, run: String, input: String, text: String) -> [[String: Any]] {
        let at = "2026-12-23T00:\(String(format: "%02d", seq % 60)):00Z"
        return [
            ["seq": seq, "at": at, "type": "input.accepted", "inputId": input, "from": ["kind": "user"], "createdBy": "user", "text": text,
             "mode": "steer", "startsRun": true],
            ["seq": seq + 1, "at": at, "type": "run.started", "runId": run, "inputIds": [input]],
            ["seq": seq + 2, "at": at, "type": "input.delivered", "inputId": input, "runId": run, "as": "turn", "outcome": "accepted"],
            ["seq": seq + 3, "at": at, "type": "item.completed", "runId": run,
             "item": ["id": "reply-\(run)", "type": "assistant_message", "text": "Reply \(run)", "status": "completed"]],
            ["seq": seq + 4, "at": at, "type": "run.finished", "runId": run, "outcome": "completed"],
        ]
    }

    private nonisolated static var twoTurns: [[String: Any]] {
        [["seq": 1, "at": "2026-12-23T00:00:00Z", "type": "thread.created"]]
            + turn(2, run: "run_1", input: "in_1", text: "Build X") + turn(7, run: "run_2", input: "in_2", text: "Use SQLite")
    }

    /// run_2 was replaced by run_3.
    private nonisolated static var replaced: [[String: Any]] {
        twoTurns + [["seq": 12, "at": "2026-12-23T00:12:00Z", "type": "branch.switched", "activeHeadRunId": "run_1",
                     "executionMode": "context_carryover", "rewoundBeforeRunId": "run_2"]]
            + turn(13, run: "run_3", input: "in_3", text: "Use Postgres")
    }

    private final class Script: @unchecked Sendable {
        private let lock = NSLock()
        private var storedLines: [[String: Any]] = Build26ThreadBranchTests.twoTurns
        private var storedLost = true
        var lines: [[String: Any]] { get { lock.withLock { storedLines } } set { lock.withLock { storedLines = newValue } } }
        /// The machine runs a rewind and its answer never arrives.
        var losesAnswers: Bool { get { lock.withLock { storedLost } } set { lock.withLock { storedLost = newValue } } }
    }

    private func open(_ host: SlowNetHost, _ script: Script) async -> ThreadDetailViewModel {
        host.bridge.inner.rpcStructuredResponder = { method, params in
            switch method {
            case "read_page":
                return (true, Self.json(["type": "page", "threadId": "thr-1", "lines": script.lines, "hasMore": false]), nil, nil)
            case "rewind_branch":
                if script.losesAnswers { return (false, nil, "timeout", "RPC 'rewind_branch' timed out after 120000ms.") }
                return (true, #"{"branchSwitched":{"threadId":"thr-1","seq":12,"executionMode":"context_carryover"}}"#, nil, nil)
            case "checkpoint_restore":
                return (true, Self.json(["status": "planned", "plan": [
                    "checkpointId": "turn:1", "targetCommit": "c", "planHash": String(repeating: "a", count: 64),
                    "created": [["path": "src/new.ts"]], "modified": [["path": "src/app.ts"], ["path": "logo.png", "isBinary": true]],
                    "deleted": [["path": "old.ts"]], "dirtyConflicts": ["src/app.ts"],
                    "unifiedDiff": "--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1 +1 @@\n-old\n+new\n", "unifiedDiffTruncated": true,
                ]]), nil, nil)
            default:
                return (true, "{}", nil, nil)
            }
        }
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        await vm.refreshBranchProjection()
        vm.branchState.hostSupportsBranching = true
        vm.branchState.hostRestoresFiles = true
        return vm
    }

    private func rewinds(_ host: SlowNetHost) -> [FakeNativeClientBridge.RecordedRPC] {
        host.bridge.inner.recordedRPCs.filter { $0.method == "rewind_branch" }
    }

    // MARK: - D1-NEW-14

    func testResendingAfterALostAnswerNamesTheSameRequest() async throws {
        let host = try await SlowNetHost(), script = Script()
        let vm = await open(host, script)
        XCTAssertTrue(vm.canUseBranchControls)
        vm.beginRewindEdit(targetRunID: "run_2", originalText: "Use Postgres")
        let first = await vm.sendRewindEdit()
        XCTAssertNil(first)
        XCTAssertEqual(vm.branchState.pendingRewindRunID, "run_2", "the edit stays open")
        script.losesAnswers = false
        let second = await vm.sendRewindEdit()
        XCTAssertNotNil(second)
        let sent = rewinds(host)
        XCTAssertEqual(sent.count, 2)
        XCTAssertNotNil(sent[0].clientRequestID)
        XCTAssertEqual(sent[0].clientRequestID, sent[1].clientRequestID, "a second key would run the prompt twice")
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(sent[0].timeoutMs), 120_000)

        // The outcome is known now, so the next edit is a request of its own.
        vm.beginRewindEdit(targetRunID: "run_1", originalText: "Build Y")
        _ = await vm.sendRewindEdit()
        XCTAssertEqual(Set(rewinds(host).compactMap(\.clientRequestID)).count, 2)
    }

    func testARefusalIsAnAnswerSoTheNextTryIsANewRequest() async throws {
        let host = try await SlowNetHost(), script = Script()
        let vm = await open(host, script)
        let page = Self.json(["type": "page", "threadId": "thr-1", "lines": script.lines, "hasMore": false])
        host.bridge.inner.rpcStructuredResponder = { method, _ in
            if method == "rewind_branch" { return (false, nil, "busy", "A turn is running.") }
            return (true, page, nil, nil)
        }
        vm.beginRewindEdit(targetRunID: "run_2", originalText: "Use Postgres")
        _ = await vm.sendRewindEdit()
        _ = await vm.sendRewindEdit()
        XCTAssertEqual(Set(rewinds(host).compactMap(\.clientRequestID)).count, 2)
    }

    func testResendIsBlockedOnceTheEditedMessageWasReplaced() async throws {
        let host = try await SlowNetHost(), script = Script()
        let vm = await open(host, script)
        vm.beginRewindEdit(targetRunID: "run_2", originalText: "Use Postgres")
        _ = await vm.sendRewindEdit()
        // The first request did run, and its turn is over.
        script.lines = Self.replaced
        vm.branchState.rewindEditedText = "Use Postgres 17"
        _ = await vm.sendRewindEdit()
        XCTAssertEqual(rewinds(host).count, 1, "another text would have made a second version")
        XCTAssertTrue(vm.branchState.projection.hiddenRunIDs.contains("run_2"))
        XCTAssertFalse(vm.canSendRewindEdit)
        XCTAssertEqual(vm.branchState.rewindEditedText, "Use Postgres 17", "the typed text stays")
    }

    // MARK: - D1-NEW-15

    func testTheRestorePreviewNamesEveryFile() async throws {
        let host = try await SlowNetHost(), script = Script()
        let vm = await open(host, script)
        vm.beginRewindEdit(targetRunID: "run_2", originalText: "Use Postgres")
        vm.branchState.fileRestore.turn = 1
        await vm.setRestoresFilesWithRewind(true)
        guard case .ready(let plan) = vm.branchState.fileRestore.plan else { return XCTFail("\(vm.branchState.fileRestore.plan)") }
        XCTAssertEqual([plan.added, plan.edited, plan.deleted, plan.overwrites], [1, 2, 1, 1])
        let asked = try XCTUnwrap(host.bridge.inner.recordedRPCs.last { $0.method == "checkpoint_restore" })
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(asked.timeoutMs), 120_000)
        let shown = Mirror(reflecting: plan).children.map { "\($0.value)" }.joined(separator: " ")
        for path in ["src/new.ts", "src/app.ts", "logo.png", "old.ts", "+new"] { XCTAssertTrue(shown.contains(path), path) }
    }

    // MARK: - D1-NEW-13

    func testAForkUnderAnInheritedReplyNamesTheThreadThatHasIt() async throws {
        let host = try await SlowNetHost()
        let own = Self.turn(2, run: "run_9", input: "in_9", text: "After the fork")
        let page = Self.json(["type": "page", "threadId": "thr-1", "lines": own, "hasMore": false, "inheritedHistory": [
            "status": "resolved", "segments": [[
                "threadId": "thr-parent", "epoch": "e1", "through": 11, "contextLines": [], "lines": Self.twoTurns,
            ]],
        ]])
        host.bridge.inner.rpcStructuredResponder = { method, _ in
            (true, method == "read_page" ? page : #"{"forkedThread":{"threadId":"thr-new","title":"Fork"}}"#, nil, nil)
        }
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        for (run, thread) in [("run_1", "thr-parent"), ("run_9", "thr-1")] {
            _ = await vm.forkThread(runID: run)
            let sent = try XCTUnwrap(host.bridge.inner.recordedRPCs.last { $0.method == "fork_thread" })
            let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON))
            XCTAssertEqual(params["threadId"] as? String, thread, run)
            XCTAssertEqual(params["runId"] as? String, run)
        }
        _ = await vm.forkThread()
        let whole = try XCTUnwrap(host.bridge.inner.recordedRPCs.last { $0.method == "fork_thread" })
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(whole.paramsJSON)?["threadId"] as? String, "thr-1")
    }

    // MARK: - D3-NEW-03

    /// `Date` lost `<=` and `>=` in the iOS 27.2 beta: an app that calls them stops at launch or at the call.
    func testNoDateIsComparedWithOperatorsTheBetaDropped() throws {
        let folder = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Threads/Detail")
        let pattern = try NSRegularExpression(pattern: #"\b\w*(?:updatedAt|createdAt|liveAt|savedAt|newest|Date\(\))\s*(?:<=|>=)|(?:<=|>=)\s*(?:\w+\.)?(?:updatedAt|createdAt|savedAt|newest\b|Date\(\))"#)
        for name in try FileManager.default.contentsOfDirectory(atPath: folder.path) where name.hasSuffix(".swift") {
            let source = try String(contentsOf: folder.appendingPathComponent(name), encoding: .utf8)
            for line in source.split(separator: "\n").map(String.init)
            where pattern.firstMatch(in: line, range: NSRange(line.startIndex..., in: line)) != nil && !line.contains("Seq") {
                XCTFail("\(name): \(line.trimmingCharacters(in: .whitespaces))")
            }
        }
    }
}
