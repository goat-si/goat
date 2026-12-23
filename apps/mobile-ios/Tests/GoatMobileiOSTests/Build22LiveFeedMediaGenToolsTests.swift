import CryptoKit
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane I2: running tools in the feed (P1-30), media generation cards (P1-07), live command output (P2-12),
/// live screen jump (P1-26), fork into a worktree (P2-11), tasks banner (P2-14), linked pull requests (P2-58) and
/// real surface icons (P2-69).
@MainActor
final class Build22LiveFeedMediaGenToolsTests: XCTestCase {
    private nonisolated static let hubEnvID = "env-b22-i2-hub"
    private nonisolated static let hubNodeID = "node-b22-i2-hub"
    private nonisolated static let threadID = "thr_b22_i2"
    private nonisolated static let samplePub = Data(repeating: 0x33, count: 32).base64EncodedString()

    // MARK: - Harness

    private func makeConnectedHubClient(fake: FakeNativeClientBridge) async throws -> (LiveGoatCoreClient, String) {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID, nodeID: Self.hubNodeID, displayName: "Studio Hub",
                remoteNoisePubB64: Self.samplePub, relays: ["wss://relay.goat.si"], direct: [],
                hostAddress: "wss://relay.goat.si", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: fake, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socket = fake.openedSockets.first(where: { $0.nodeID == Self.hubNodeID })?.socketID ?? "sock-\(Self.hubEnvID)"
        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: socket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        emit(fake, socket, [
            "type": "phone_hello", "host": ["id": Self.hubNodeID, "name": "Studio Hub"], "nodeId": Self.hubNodeID,
            "scopes": ["orchestration:read", "orchestration:operate"],
        ])
        await client.waitForDrainIdle()
        return (client, socket)
    }

    private func emit(_ fake: FakeNativeClientBridge, _ socket: String, _ frame: [String: Any]) {
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID, socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame)
        )
    }

    private nonisolated static func commandItem(id: String, status: String, output: String? = nil) -> [String: Any] {
        var item: [String: Any] = [
            "id": id, "threadId": threadID, "runId": "run-1", "ordinal": 2, "status": status,
            "startedAt": "2026-12-22T01:00:02.000Z", "updatedAt": "2026-12-22T01:00:02.000Z",
            "type": "command_execution", "input": "npm test",
        ]
        if let output { item["output"] = output }
        return item
    }

    private nonisolated static var openRunLines: [[String: Any]] {[
        ["seq": 1, "type": "run.started", "runId": "run-1", "at": "2026-12-22T01:00:00.000Z"],
        [
            "seq": 2, "type": "item.completed", "runId": "run-1", "at": "2026-12-22T01:00:01.000Z",
            "item": ["id": "msg-1", "type": "assistant_message", "text": "Running the tests."],
        ],
    ]}

    private func activities(_ feed: ThreadFeedSource?) -> [ThreadFeedActivity] {
        (feed?.entries ?? []).compactMap { entry in
            if case .activity(let activity) = entry { return activity }
            return nil
        }
    }

    // MARK: - P1-30 Running tools

    func testRunningToolAppearsInLiveFeedAndCompletesWithoutDuplicate() async throws {
        let fake = FakeNativeClientBridge()
        let (client, socket) = try await makeConnectedHubClient(fake: fake)
        let page = LinesBox(Self.openRunLines)
        fake.rpcResponder = { method, _ in
            guard method == "read_page" else { return (true, "{}", nil) }
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "page": ["threadId": Self.threadID, "lines": page.lines, "hasMore": false],
            ]), nil)
        }
        let scoped = HostScopedThreadID.format(environmentID: Self.hubEnvID, threadID: Self.threadID)

        emit(fake, socket, [
            "type": "item_started", "subId": "sub-1", "threadId": Self.threadID,
            "item": Self.commandItem(id: "cmd-1", status: "running"),
        ])
        let running = try await client.loadThreadDetail(threadID: scoped, machineID: Self.hubEnvID)
        let live = activities(running.feed).filter { $0.id == "cmd-1" }
        XCTAssertEqual(live.count, 1, "a running tool must be in the feed before item.completed")
        XCTAssertEqual(live.first?.lifecycle, .inProgress)
        XCTAssertEqual(live.first?.callText, "npm test")
        XCTAssertEqual(live.first?.runID, "run-1")

        let completed: [String: Any] = [
            "seq": 3, "type": "item.completed", "runId": "run-1", "at": "2026-12-22T01:00:05.000Z",
            "item": Self.commandItem(id: "cmd-1", status: "completed", output: "ok"),
        ]
        page.append(completed)
        emit(fake, socket, ["type": "thread_event", "subId": "sub-1", "threadId": Self.threadID, "line": completed])
        let settled = try await client.loadThreadDetail(threadID: scoped, machineID: Self.hubEnvID)
        let done = activities(settled.feed).filter { $0.id == "cmd-1" }
        XCTAssertEqual(done.map(\.lifecycle), [.completed], "the completed row replaces the running one")
        XCTAssertEqual(done.first?.detail, "ok")
    }

    // MARK: - P1-07 Media generation card

    func testMediaGenOutputMetaProjectsCardOutsideTheTurnFold() throws {
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: Self.mediaLines, foldedTurns: nil, messages: [], isStreamingActive: false, threadID: Self.threadID
        )
        XCTAssertTrue((feed?.entries.map(\.id) ?? []).contains("media-gen:img-1"))
        let source = try XCTUnwrap(feed)
        let folded = ThreadFeedPresenter.presentedRows(for: source, disclosure: ThreadFeedDisclosure())
        XCTAssertTrue(folded.contains { $0.id == "media-gen:img-1" }, "a folded turn must keep the card")
        XCTAssertFalse(folded.contains { $0.id.contains("cmd-9") }, "ordinary work stays folded")
    }

    private nonisolated static var mediaLines: [[String: Any]] {[
        ["seq": 1, "type": "run.started", "runId": "run-m", "at": "2026-12-22T01:00:00.000Z"],
        [
            "seq": 2, "type": "item.completed", "runId": "run-m", "at": "2026-12-22T01:00:01.000Z",
            "item": ["id": "cmd-9", "type": "command_execution", "status": "completed", "input": "ls", "output": "a"],
        ],
        [
            "seq": 3, "type": "item.completed", "runId": "run-m", "at": "2026-12-22T01:00:09.000Z",
            "item": [
                "id": "img-1", "type": "dynamic_tool", "status": "completed", "toolName": "mcp__goat__media_generate_image",
                "input": ["prompt": "ignored, the meta wins"],
                "outputMeta": ["mediaGen": [
                    "kind": "image", "operation": "generate_image", "status": "completed", "provider": "openai",
                    "model": "gpt-image-2", "attachmentId": "att_img1", "mimeType": "image/png",
                    "width": 1024, "height": 1024, "aspectRatio": "1:1", "prompt": "A goat on a ridge",
                ]],
            ],
        ],
        [
            "seq": 4, "type": "item.completed", "runId": "run-m", "at": "2026-12-22T01:00:10.000Z",
            "item": ["id": "msg-m", "type": "assistant_message", "text": "Here it is."],
        ],
        ["seq": 5, "type": "run.finished", "runId": "run-m", "outcome": "completed", "at": "2026-12-22T01:00:11.000Z"],
    ]}

    // MARK: - P2-58 Linked pull requests

    private nonisolated static func pullRequest(_ number: Int, state: String = "open", watching: Bool = false) -> [String: Any] {
        [
            "host": "github.com", "repository": "goat-si/goat", "number": number, "title": "PR \(number)", "state": state,
            "url": "https://github.com/goat-si/goat/pull/\(number)", "isDraft": false, "watching": watching,
            "headBranch": "h\(number)", "baseBranch": "goat2",
        ]
    }

    func testThreadCardPullRequestsArrayReachesGitOverview() {
        let store = LiveThreadRuntimeStore()
        store.handleFrame("card_changed", root: ["card": [
            "id": "t-pr", "status": "idle",
            "pullRequests": [Self.pullRequest(11), Self.pullRequest(12, watching: true), Self.pullRequest(11)],
        ]], environmentID: "env")
        let linked = store.linkedPullRequests(environmentID: "env", rawThreadID: "t-pr")
        XCTAssertEqual(linked.map(\.number), [11, 12], "every linked PR once, in host order")
        XCTAssertEqual(linked.map(\.isWatching), [false, true])

        // A change to one PR must not drop the others.
        store.handleFrame("pull_request_changed", root: [
            "threadId": "t-pr", "detail": ["threadId": "t-pr", "summary": Self.pullRequest(12, state: "merged")],
        ], environmentID: "env")
        let updated = store.linkedPullRequests(environmentID: "env", rawThreadID: "t-pr")
        XCTAssertEqual(updated.map(\.number), [11, 12])
        XCTAssertEqual(updated.map(\.state), ["open", "merged"])

        // The host omits the array once nothing is linked.
        store.handleFrame("card_changed", root: ["card": ["id": "t-pr", "status": "idle"]], environmentID: "env")
        XCTAssertTrue(store.linkedPullRequests(environmentID: "env", rawThreadID: "t-pr").isEmpty)
    }

    func testLateStartAndRunEndNeverLeaveAStaleRunningRow() {
        let store = LiveThreadRuntimeStore()
        func start(_ id: String, run: String = "run-1") {
            var item = Self.commandItem(id: id, status: "running")
            item["runId"] = run
            store.handleFrame("item_started", root: ["threadId": "t", "item": item], environmentID: "env")
        }
        func line(_ line: [String: Any]) { store.handleFrame("thread_event", root: ["threadId": "t", "line": line], environmentID: "env") }
        func running() -> [String] {
            store.runningToolItems(environmentID: "env", rawThreadID: "t").filter { $0.completedSeq == nil }.map(\.itemID)
        }
        start("a"); start("b"); start("a")
        XCTAssertEqual(running(), ["a", "b"], "a resent start keeps its place")
        line(["seq": 5, "type": "item.completed", "runId": "run-1", "item": Self.commandItem(id: "a", status: "completed")])
        start("a")
        XCTAssertEqual(running(), ["b"], "a start replayed after the completion is ignored")
        start("c", run: "run-2")
        line(["seq": 6, "type": "run.finished", "runId": "run-1", "outcome": "interrupted"])
        XCTAssertEqual(running(), ["c"], "a finished run takes only its own items")

        // The host resends what still runs after a replay, so the set restarts empty.
        store.handleFrame("thread_reset", root: ["threadId": "t", "lines": []], environmentID: "env")
        XCTAssertEqual(running(), [])
        start("d")
        store.clearEnvironment("env")
        XCTAssertEqual(running(), [])
    }

    func testToolThatFinishedAfterThePageWasReadStaysVisible() {
        let store = LiveThreadRuntimeStore()
        store.handleFrame("item_started", root: ["threadId": "t", "item": Self.commandItem(id: "cmd-1", status: "running")], environmentID: "env")
        store.handleFrame("thread_event", root: ["threadId": "t", "line": [
            "seq": 3, "type": "item.completed", "runId": "run-1", "item": Self.commandItem(id: "cmd-1", status: "completed", output: "ok"),
        ]], environmentID: "env")
        let tools = store.runningToolItems(environmentID: "env", rawThreadID: "t")

        func feed(_ lines: [[String: Any]]) -> [ThreadFeedActivity] {
            activities(LiveGoatCoreClientFeedProjection.projectFeedSource(
                lines: lines, foldedTurns: nil, messages: [], isStreamingActive: true, threadID: "t", runningTools: tools
            ))
        }
        XCTAssertEqual(feed(Self.openRunLines).map(\.lifecycle), [.completed], "the page ends before the completion line")
        let newer = Self.openRunLines + [["seq": 9, "type": "input.accepted", "inputId": "i9", "text": "next"]]
        XCTAssertTrue(feed(newer).isEmpty, "a page past that line decides alone, so an old item never lands at the end")
    }

    func testRunningToolKeepsItsRunWhenThePageStartsAfterRunStarted() throws {
        let store = LiveThreadRuntimeStore()
        store.handleFrame("item_started", root: ["threadId": "t", "item": Self.commandItem(id: "cmd-1", status: "running")], environmentID: "env")
        let feed = try XCTUnwrap(LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: [["seq": 90, "type": "item.completed", "runId": "run-1", "item": ["id": "m", "type": "assistant_message", "text": "Hi"]]],
            foldedTurns: nil, messages: [], isStreamingActive: false, threadID: "t",
            runningTools: store.runningToolItems(environmentID: "env", rawThreadID: "t")
        ))
        XCTAssertEqual(feed.latestRun?.runID, "run-1")
        XCTAssertEqual(feed.latestRun?.isUnsettled, true)
        let rows = ThreadFeedPresenter.presentedRows(for: feed, disclosure: ThreadFeedDisclosure()).flatMap { row -> [ThreadWorkActivityRow] in
            if case .workLog(let model) = row { return model.rows }
            return []
        }
        XCTAssertEqual(rows.map(\.activity.id), ["cmd-1"], "the presenter draws the running row")
        XCTAssertTrue(rows.allSatisfy { ThreadRunningToolRowView.handles($0.activity) })
    }

    // MARK: - P2-12 Live command output

    private nonisolated static func delta(
        _ offset: UInt64, _ text: String, item: String = "cmd-1", env: String = "env", replace: Bool = false
    ) -> LiveToolOutputDelta {
        LiveToolOutputDelta(environmentID: env, threadID: "t-out", itemID: item, offsetUTF16: offset, text: text, replace: replace)
    }

    func testStreamKindRoutesToolOutputAwayFromAssistantText() {
        func route(_ kind: String?, node: String? = nil) -> LiveToolOutputDelta? {
            UniFFINativeClientBridge.toolOutputDelta(
                environmentID: "env", machineNodeID: node, threadID: "t", itemID: "i", offsetUTF16: 4, text: "x", streamKind: kind, replace: false
            )
        }
        XCTAssertNotNil(route("command_output"))
        XCTAssertNotNil(route("file_change_output"))
        XCTAssertEqual(route("command_output", node: "node-2")?.environmentID, "node-2", "a relayed thread belongs to its machine")
        for other in [nil, "assistant_text", "reasoning_text", "plan_text", "widget_html", "unknown"] { XCTAssertNil(route(other)) }
    }

    func testOutputBufferMergesByOffsetAndStaysBounded() {
        var buffer = LiveToolOutputBuffer()
        XCTAssertTrue(buffer.apply(offset: 0, text: "hello", replace: false))
        XCTAssertFalse(buffer.apply(offset: 0, text: "hel", replace: false), "a replayed prefix changes nothing")
        XCTAssertTrue(buffer.apply(offset: 3, text: "lo world", replace: false))
        XCTAssertEqual(buffer.text, "hello world")
        XCTAssertTrue(buffer.apply(offset: 50, text: "tail", replace: false), "after a gap the newest text is kept")
        XCTAssertEqual(buffer.text, "tail")
        XCTAssertEqual(buffer.baseOffset, 50)
        XCTAssertTrue(buffer.apply(offset: 0, text: "fresh", replace: true))
        XCTAssertEqual(buffer.text, "fresh")

        var offset = buffer.endOffset
        for index in 0..<3_000 {
            let chunk = "🐐 line \(index)\n"
            XCTAssertTrue(buffer.apply(offset: offset, text: chunk, replace: false))
            offset += UInt64(chunk.utf16.count)
        }
        XCTAssertLessThanOrEqual(buffer.text.utf16.count, LiveToolOutputBuffer.maxUTF16)
        XCTAssertGreaterThan(buffer.text.utf16.count, LiveToolOutputBuffer.maxUTF16 - 4)
        XCTAssertEqual(buffer.endOffset, offset)
        XCTAssertTrue(buffer.text.hasSuffix("🐐 line 2999\n"))
        XCTAssertFalse(buffer.text.unicodeScalars.contains("\u{FFFD}"), "no split surrogate pair")
    }

    func testOutputReachesTheRunningRowAndIsDroppedWithItsItem() async throws {
        let store = LiveThreadRuntimeStore()
        store.recordLocalNodeID("node-1", forTransport: "env")
        var updates = LiveToolOutputRouter.shared.updates(environmentID: "env", threadID: "t-out", itemID: "cmd-1").makeAsyncIterator()
        // The host sends live text before the item's start on subscribe.
        LiveToolOutputRouter.shared.receive(Self.delta(0, "one\n", env: "node-1"))
        store.handleFrame("item_started", root: ["threadId": "t-out", "item": Self.commandItem(id: "cmd-1", status: "running")], environmentID: "env")
        let first = await updates.next()
        XCTAssertEqual(first, "one\n")
        LiveToolOutputRouter.shared.receive(Self.delta(4, "two\n"))
        let second = await updates.next()
        XCTAssertEqual(second, "one\ntwo\n")

        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: Self.openRunLines, foldedTurns: nil, messages: [], isStreamingActive: true, threadID: "t-out",
            runningTools: store.runningToolItems(environmentID: "env", rawThreadID: "t-out")
        )
        XCTAssertEqual(activities(feed).first?.detail, "one\ntwo\n")
        XCTAssertEqual(activities(feed).first?.lifecycle, .inProgress)

        store.handleFrame("thread_event", root: ["threadId": "t-out", "line": [
            "seq": 3, "type": "item.completed", "runId": "run-1", "item": Self.commandItem(id: "cmd-1", status: "completed", output: "all"),
        ]], environmentID: "env")
        XCTAssertNil(store.toolOutput(environmentID: "env", rawThreadID: "t-out", itemID: "cmd-1"))

        for index in 0..<100 { _ = store.recordToolOutput(Self.delta(0, "x", item: "orphan-\(index)")) }
        XCTAssertEqual(store.toolOutputs.buffers.count, LiveToolOutputTable.maxBuffers)
    }

    func testOutputStreamEndsWithItsReader() async {
        let before = LiveToolOutputRouter.shared.subscriberCount
        let reader = Task {
            for await _ in LiveToolOutputRouter.shared.updates(environmentID: "e", threadID: "reader-thread", itemID: "i") {}
        }
        await waitUntil { LiveToolOutputRouter.shared.subscriberCount == before + 1 }
        reader.cancel()
        await reader.value
        await waitUntil { LiveToolOutputRouter.shared.subscriberCount == before }
    }

    private func waitUntil(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        for _ in 0..<2_000 {
            if condition() { return }
            // discipline-allow: test-fixed-sleep bounded poll, a stream's end is handled on a queue, no child process
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTFail("condition not reached", file: file, line: line)
    }

    func testTerminalOutputBecomesReadablePlainText() {
        XCTAssertEqual(ThreadLiveCommandOutput.plainText("\u{1B}[32mPASS\u{1B}[0m a\r\nb"), "PASS a\nb")
        XCTAssertEqual(ThreadLiveCommandOutput.plainText("10%\r50%\r100%\ndone"), "100%\ndone")
        XCTAssertEqual(ThreadLiveCommandOutput.plainText("\u{1B}]0;title\u{07}x\u{1B}]8;;u\u{1B}\\y"), "xy")
        XCTAssertEqual(ThreadLiveCommandOutput.plainText("cut \u{1B}["), "cut ")
        XCTAssertEqual(ThreadLiveCommandOutput.tail("a\n\nb\n  \nc\nd\n", maxLines: 3), "b\nc\nd")
    }

    // MARK: - P1-26 Live screen jump

    private func screenStep(target: String, status: String = "running") throws -> ThreadFeedActivity {
        let feed = LiveGoatCoreClientFeedProjection.projectFeedSource(
            lines: Self.openRunLines, foldedTurns: nil, messages: [], isStreamingActive: true, threadID: "t",
            runningTools: [LiveRunningToolItem(itemID: "s", runID: "run-1", startedAt: nil, order: 1, completedSeq: nil, item: [
                "id": "s", "type": "dynamic_tool", "status": status, "toolName": "goat_screen_run", "title": "Screen tool", "input": NSNull(),
                "outputMeta": ["screenRun": ["status": status, "targets": [["kind": target, "label": "Finder", "iconHash": Self.iconHash]]]],
            ])]
        )
        return try XCTUnwrap(activities(feed).first)
    }

    /// The host clears a screen call's input and output, and a step that just started has no targets yet
    /// (turn_item/sanitize.rs redact_screen_tool).
    func testStartedScreenStepWithoutTargetsIsALiveStep() throws {
        func step(_ status: String, meta: [String: Any]?) throws -> ThreadFeedActivity {
            var item: [String: Any] = ["id": "s", "type": "dynamic_tool", "status": status, "toolName": "goat_screen_run", "title": "Screen tool", "input": NSNull()]
            if let meta { item["outputMeta"] = ["screenRun": meta] }
            return try XCTUnwrap(activities(LiveGoatCoreClientFeedProjection.projectFeedSource(
                lines: Self.openRunLines, foldedTurns: nil, messages: [], isStreamingActive: true, threadID: "t",
                runningTools: [LiveRunningToolItem(itemID: "s", runID: "run-1", startedAt: nil, order: 1, completedSeq: nil, item: item)]
            )).first)
        }
        let registry = GoatDestinationRegistry()
        let navigator = GoatNavigator(registry: registry)
        LiveSurfaceDestinations.register(into: registry, navigator: navigator, clients: .previewDemo)
        for started in [try step("running", meta: nil), try step("running", meta: ["title": "Check the page"])] {
            XCTAssertEqual(started.screenCell?.status, .running)
            XCTAssertTrue(ThreadRunningToolRowView.handles(started))
            XCTAssertNotNil(LiveSurfaceActions.liveStepAction(for: started, thread: GoatThreadRef(environmentId: "env", threadId: "t"), navigator: navigator))
            XCTAssertEqual(started.action, .device, "the row's glyph names the screen it opens")
        }
        XCTAssertNil(try step("completed", meta: nil).screenCell, "a finished call with no recorded step stays an ordinary tool")
    }

    func testRunningComputerUseStepOpensItsLiveScreen() throws {
        let registry = GoatDestinationRegistry()
        let navigator = GoatNavigator(registry: registry)
        let thread = GoatThreadRef(environmentId: "env", threadId: "t")
        let desktop = try screenStep(target: "app")
        XCTAssertTrue(ThreadRunningToolRowView.handles(desktop))
        XCTAssertNil(LiveSurfaceActions.liveStepAction(for: desktop, thread: thread, navigator: navigator), "no dead control before registration")

        LiveSurfaceDestinations.register(into: registry, navigator: navigator, clients: .previewDemo)
        let route = GoatRoute.threadBrowserPreview(thread)
        for (target, surface) in [("app", RemoteBrowserSurface.desktop), ("tab", .browser)] {
            let open = try XCTUnwrap(LiveSurfaceActions.liveStepAction(for: try screenStep(target: target), thread: thread, navigator: navigator))
            open()
            XCTAssertEqual(navigator.presentations.last?.root, route)
            XCTAssertEqual(LiveSurfaceDestinations.requests(for: navigator).take(for: route, in: navigator), .browser(tabId: nil, surface: surface))
            navigator.dismissPresentation()
        }
        let finished = try screenStep(target: "app", status: "completed")
        XCTAssertNil(LiveSurfaceActions.liveStepAction(for: finished, thread: thread, navigator: navigator))
    }

    // MARK: - P2-11 Fork into a worktree

    func testForkSendsWorktreeOnlyWhenAsked() async throws {
        let fake = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(fake: fake)
        fake.rpcResponder = { _, _ in (true, #"{"forkedThread":{"threadId":"thr_fork","title":"Fork"}}"#, nil) }
        let scoped = HostScopedThreadID.format(environmentID: Self.hubEnvID, threadID: Self.threadID)

        _ = try await client.forkThread(threadID: scoped, runID: "run-1", title: nil)
        _ = try await client.forkThread(threadID: scoped, runID: "run-1", title: nil, worktree: nil)
        _ = try await client.forkThread(threadID: scoped, runID: "run-1", title: nil, worktree: ThreadForkWorktreeOptions())
        let forked = try await client.forkThread(
            threadID: scoped, runID: "run-1", title: nil, worktree: ThreadForkWorktreeOptions(includeUncommitted: false)
        )
        XCTAssertTrue(forked.id.hasSuffix("thr_fork"))
        let payloads = fake.recordedRPCs.filter { $0.method == "fork_thread" }
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        XCTAssertEqual(payloads.count, 4)
        guard payloads.count == 4 else { return }
        XCTAssertNil(payloads[0]["worktree"])
        XCTAssertNil(payloads[1]["worktree"])
        XCTAssertEqual((payloads[2]["worktree"] as? [String: Any])?.isEmpty, true, "the host default carries uncommitted files")
        XCTAssertEqual((payloads[3]["worktree"] as? [String: Any])?["includeUncommitted"] as? Bool, false)
        XCTAssertTrue(payloads.allSatisfy { $0["runId"] as? String == "run-1" })
    }

    func testReplyForkOffersANewWorktree() async throws {
        let fake = FakeNativeClientBridge()
        let (client, scoped) = try await makeConnectedHubClient(fake: fake)
        fake.rpcResponder = { _, _ in (true, #"{"forkedThread":{"threadId":"thr_fork"}}"#, nil) }
        let model = ThreadDetailViewModel(threadID: scoped, client: client)
        let inPlace = await model.forkThread(runID: "run-1")
        XCTAssertNotNil(inPlace)
        let inWorktree = await model.forkThread(runID: "run-1", worktree: ThreadForkWorktreeOptions())
        XCTAssertNotNil(inWorktree)
        let payloads = fake.recordedRPCs.filter { $0.method == "fork_thread" }
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
        XCTAssertEqual(payloads.count, 2)
        XCTAssertNil(payloads.first?["worktree"])
        XCTAssertNotNil(payloads.last?["worktree"] as? [String: Any])
        XCTAssertTrue(payloads.allSatisfy { ($0["runId"] as? String) == "run-1" })
    }

    func testReplyForkAsksWhereOnlyWhenAWorktreeIsPossible() async throws {
        let (live, _) = try await makeConnectedHubClient(fake: FakeNativeClientBridge())
        XCTAssertTrue(ThreadDetailViewModel.offersForkIntoWorktree(client: live, isMainThread: true))
        XCTAssertFalse(ThreadDetailViewModel.offersForkIntoWorktree(client: live, isMainThread: false), "a side chat forks in place")
        XCTAssertFalse(ThreadDetailViewModel.offersForkIntoWorktree(client: PreviewGoatCoreClient(), isMainThread: true), "this client cannot send the choice")
    }

    // MARK: - P2-14 Tasks banner

    private nonisolated static func todo(_ seq: Int, run: String, id: String? = nil, _ statuses: [String]) -> [String: Any] {
        ["seq": seq, "type": "item.completed", "runId": run, "item": [
            "id": id ?? "todo-\(seq)", "type": "todo_list", "explanation": "Ship it",
            "steps": statuses.enumerated().map { ["text": "Step \($0.offset + 1)", "status": $0.element] },
        ] as [String: Any]]
    }

    private func feed(_ lines: [[String: Any]]) -> ThreadFeedSource? {
        LiveGoatCoreClientFeedProjection.projectFeedSource(lines: lines, foldedTurns: nil, messages: [], isStreamingActive: false, threadID: "t")
    }

    func testTasksBannerFollowsTheLatestListOfTheCurrentRun() throws {
        let start: [String: Any] = ["seq": 1, "type": "run.started", "runId": "r1"]
        let lines = [start, Self.todo(2, run: "r1", ["running", "pending", "pending"]), Self.todo(3, run: "r1", ["completed", "running", "pending"])]
        let live = try XCTUnwrap(ThreadTasksProgressSnapshot.latest(in: feed(lines), isBusy: true))
        XCTAssertEqual([live.completed, live.total], [1, 3])
        XCTAssertEqual(live.currentStep, "Step 2")
        XCTAssertEqual(live.explanation, "Ship it")
        XCTAssertEqual(live.steps.map(\.status), [.completed, .running, .pending])
        XCTAssertTrue(live.isLive)

        // Codex sends every update of a turn's plan under one id (plan:<turn>), so the last one wins.
        let updates = [(2, ["running", "pending", "pending"]), (3, ["completed", "running", "pending"]), (4, ["completed", "completed", "running"])]
        let codex = feed([start] + updates.map { Self.todo($0.0, run: "r1", id: "plan:t1", $0.1) })
        let plan = try XCTUnwrap(ThreadTasksProgressSnapshot.latest(in: codex, isBusy: true))
        XCTAssertEqual([plan.completed, plan.total], [2, 3])
        XCTAssertEqual(plan.currentStep, "Step 3")
        XCTAssertEqual(activities(codex).filter { $0.id == "plan:t1" }.count, 1, "one row for the plan")

        let done = [start, Self.todo(2, run: "r1", ["completed", "completed"])]
        XCTAssertNotNil(ThreadTasksProgressSnapshot.latest(in: feed(done), isBusy: true), "stays up while the run works")
        let settled = done + [["seq": 3, "type": "run.finished", "runId": "r1", "outcome": "completed"]]
        XCTAssertNil(ThreadTasksProgressSnapshot.latest(in: feed(settled), isBusy: false))

        let nextRun = lines + [["seq": 4, "type": "run.finished", "runId": "r1", "outcome": "completed"], ["seq": 5, "type": "run.started", "runId": "r2"]]
        XCTAssertNil(ThreadTasksProgressSnapshot.latest(in: feed(nextRun), isBusy: true), "a later run leaves the old list behind")
        let kept = ThreadTasksProgressSnapshot.latest(in: feed(nextRun), isBusy: true, keepsListAcrossRuns: true)
        XCTAssertEqual(kept?.completed, 1)
        XCTAssertEqual(kept?.isLive, false)
        XCTAssertNil(ThreadTasksProgressSnapshot.latest(in: feed([start]), isBusy: true))
    }

    // MARK: - P2-69 Surface icons

    /// A 2x2 PNG and its SHA-256, as the host names it.
    private nonisolated static let iconPNG: Data = {
        let context = CGContext(
            data: nil, width: 2, height: 2, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )
        context?.setFillColor(gray: 0.5, alpha: 1)
        context?.fill(CGRect(x: 0, y: 0, width: 2, height: 2))
        let bytes = NSMutableData()
        guard let image = context?.makeImage(),
              let sink = CGImageDestinationCreateWithData(bytes, "public.png" as CFString, 1, nil) else { return Data() }
        CGImageDestinationAddImage(sink, image, nil)
        CGImageDestinationFinalize(sink)
        return bytes as Data
    }()
    private nonisolated static var iconHash: String { SHA256.hash(data: iconPNG).map { String(format: "%02x", $0) }.joined() }

    func testScreenStepCarriesTheIconOfTheTargetItNames() throws {
        XCTAssertEqual(try screenStep(target: "app").screenCell?.iconHash, Self.iconHash)
        func hash(_ run: [String: Any]) -> String? {
            ThreadScreenCellParser.parseScreenCellItem(["id": "s", "output": ["screenRun": run]], hostTitle: "").iconHash
        }
        XCTAssertNil(hash(["targets": [["kind": "tab", "label": "a", "iconHash": Self.iconHash], ["kind": "tab", "label": "b"]]]), "never another target's icon")
        XCTAssertEqual(hash(["calls": [["subject": ["kind": "app", "label": "Finder", "iconHash": Self.iconHash]]]]), Self.iconHash)
        XCTAssertNil(hash(["targets": [["kind": "app", "label": "x", "iconHash": "../../etc"]]]))
    }

    func testSurfaceIconIsDownloadedAndCheckedAgainstItsHash() async throws {
        let fake = FakeNativeClientBridge()
        let (client, _) = try await makeConnectedHubClient(fake: fake)
        fake.rpcResponder = { _, _ in (true, #"{"assetUrl":{"relativeUrl":"/api/assets/tok/surface-icon.png","expiresAt":1}}"#, nil) }
        fake.penHttpFetchHandler = { request, maxBytes in
            XCTAssertEqual(request.path, "/api/assets/tok/surface-icon.png")
            XCTAssertEqual(maxBytes, 65_536)
            return PenHttpBinaryResponse(status: 200, contentType: "image/png", data: Self.iconPNG)
        }
        let data = try await client.loadSurfaceIcon(environmentID: Self.hubEnvID, iconHash: Self.iconHash)
        XCTAssertEqual(data, Self.iconPNG)
        do {
            _ = try await client.loadSurfaceIcon(environmentID: Self.hubEnvID, iconHash: String(repeating: "a", count: 64))
            XCTFail("bytes that do not match the hash must be refused")
        } catch {}
    }

    func testSurfaceIconLoaderCachesSharesAndBacksOff() async {
        let loader = WorkLogSurfaceIconLoader()
        let calls = CallCounter()
        let now = Date(timeIntervalSince1970: 1_000)
        let good: @Sendable (String) async throws -> Data = { _ in calls.increment(); return Self.iconPNG }
        async let one = loader.image(iconHash: Self.iconHash, environmentID: "env", now: now, fetch: good)
        async let two = loader.image(iconHash: Self.iconHash.uppercased(), environmentID: "env", now: now, fetch: good)
        let both = await [one, two]
        XCTAssertFalse(both.contains { $0 == nil })
        XCTAssertEqual(calls.value, 1, "one download for concurrent rows")
        XCTAssertNotNil(loader.cachedImage(Self.iconHash))

        let missing = String(repeating: "b", count: 64)
        let bad: @Sendable (String) async throws -> Data = { _ in calls.increment(); return Data("not an image".utf8) }
        for offset in [0.0, 1.0, WorkLogSurfaceIconLoader.retryDelay + 1] {
            let image = await loader.image(iconHash: missing, environmentID: "env", now: now.addingTimeInterval(offset), fetch: bad)
            XCTAssertNil(image)
        }
        XCTAssertEqual(calls.value, 3, "a failure waits before it is tried again")
        let invalid = await loader.image(iconHash: "short", environmentID: "env", now: now, fetch: good)
        XCTAssertNil(invalid)
        XCTAssertEqual(calls.value, 3)
    }

    // MARK: - P1-07 Card details

    private func media(_ item: [String: Any], tool: String = "media.generate_image") -> ThreadMediaGenCardModel? {
        ThreadMediaGenCardModel(item: item, itemID: "m", toolName: tool)
    }

    func testMediaCardReadsMetaThenOutputThenInput() throws {
        let image = try XCTUnwrap(media([
            "status": "completed", "input": ["prompt": "a", "aspectRatio": "4:5", "referenceImages": ["x"]] as [String: Any],
            "outputMeta": ["mediaGen": [
                "kind": "image", "operation": "edit_image", "prompt": "b", "attachmentId": "att", "width": 10, "height": 20,
            ] as [String: Any]],
        ]))
        XCTAssertEqual(image.prompt, "b")
        XCTAssertEqual(image.operation, .editImage)
        XCTAssertEqual(image.chips, ["10x20", "4:5", ThreadLiveFeedL10n.references(1)])
        XCTAssertEqual(image.preview, .attachment(id: "att", mimeType: "image/png"))

        let video = try XCTUnwrap(media([
            "status": "completed", "input": ["prompt": "v", "durationSeconds": 8, "audio": true] as [String: Any],
            "output": ["savedPath": "out/a b.mp4"],
        ], tool: "mcp__goat__media_generate_video"))
        XCTAssertEqual(video.kind, .video)
        XCTAssertEqual(video.durationMs, 8_000)
        XCTAssertTrue(video.hasAudio)
        XCTAssertEqual(video.preview, .workspace(path: "out/a b.mp4"))

        XCTAssertEqual(media(["status": "running"])?.status, .running)
        XCTAssertEqual(media(["status": "running"])?.preview, ThreadMediaGenCardModel.Preview.none)
        XCTAssertEqual(media(["status": "failed", "output": "boom"])?.errorMessage, "boom")
        let summarized = try XCTUnwrap(media(["status": "completed", "toolSummary": "Done. Looks good"]))
        XCTAssertNil(summarized.savedPath)
        XCTAssertNil(media(["status": "completed"], tool: "Read"))
    }

    func testGeneratedVideoAttachmentIsPlayable() throws {
        for (mime, path) in [("video/mp4", nil), ("application/octet-stream", "/tmp/clip"), (nil, "/tmp/clip.mov")] as [(String?, String?)] {
            var meta: [String: Any] = ["kind": "video", "status": "completed", "attachmentId": "att-1"]
            meta["mimeType"] = mime
            meta["savedPath"] = path
            let media = try XCTUnwrap(ThreadMediaGenCardModel(item: ["outputMeta": ["mediaGen": meta]], itemID: "v", toolName: "media.generate_video"))
            let item = try XCTUnwrap(media.playableVideo)
            XCTAssertEqual(item.id, "att-1")
            XCTAssertTrue(SentAttachmentMediaClassifier.isVideo(item))
            XCTAssertTrue(["mp4", "mov"].contains((item.name as NSString).pathExtension), "the player reads the type from the file name")
        }
        let image = ThreadMediaGenCardModel(item: ["outputMeta": ["mediaGen": ["kind": "image", "attachmentId": "a"]]], itemID: "i", toolName: "x")
        XCTAssertNotNil(image)
        XCTAssertNil(image?.playableVideo)
    }

    func testReuseAndEditFillTheStudioDraft() throws {
        let made = try XCTUnwrap(media(["status": "completed", "outputMeta": ["mediaGen": [
            "kind": "image", "model": "gen-1", "prompt": "goat", "aspectRatio": "16:9", "attachmentId": "att",
        ]]]))
        var stale = MediaStudioDraft(prompt: "old", references: [MediaStudioReference(path: "/old.png")], maskPath: "/mask")
        stale.provider = "other"
        let reuse = ThreadMediaGenStudio.draft(stale, from: made, intent: .reuse, source: nil)
        XCTAssertEqual(reuse.prompt, "goat")
        XCTAssertEqual(reuse.modelId, "gen-1")
        XCTAssertNil(reuse.provider)
        XCTAssertEqual(reuse.aspectRatio, "16:9")
        XCTAssertTrue(reuse.references.isEmpty)
        XCTAssertNil(reuse.maskPath)

        let item = MediaLibraryItem(id: "lib", kind: .image, prompt: "goat", inputPath: "/blobs/goat.png")
        let edit = ThreadMediaGenStudio.draft(stale, from: made, intent: .edit, source: item)
        XCTAssertEqual(edit.mode, .edit)
        XCTAssertEqual(edit.references.map(\.path), ["/blobs/goat.png"])
        XCTAssertNil(edit.modelId, "the model that generates may not edit")
        XCTAssertEqual(ThreadMediaGenStudio.draft(stale, from: made, intent: .edit, source: nil).mode, .image)
    }

    // MARK: - Rendering

    func testNewViewsRenderInLightAndDark() throws {
        let command = ThreadFeedActivity(
            id: "cmd", createdAt: Date(timeIntervalSince1970: 0), runID: "r", kind: .commandExecution, lifecycle: .inProgress,
            action: .command, callText: "npm test", detail: "\u{1B}[32m✓\u{1B}[0m parser (12)\n✓ store (8)\n✓ feed (31)\nrunning router…"
        )
        let step = try screenStep(target: "app")
        let done = try XCTUnwrap(media(["status": "completed", "outputMeta": ["mediaGen": [
            "kind": "video", "model": "veo-3", "provider": "google", "prompt": "A goat on a ridge at dawn", "attachmentId": "a",
            "width": 1280, "height": 720, "durationMs": 8000, "aspectRatio": "16:9",
        ] as [String: Any]]]))
        let failed = try XCTUnwrap(media(["status": "failed", "output": ["error": "content_policy"]]))
        let tasks = try XCTUnwrap(ThreadTasksProgressSnapshot.latest(
            in: feed([["seq": 1, "type": "run.started", "runId": "r1"], Self.todo(2, run: "r1", ["completed", "running", "pending"])]), isBusy: true
        ))
        func row(_ activity: ThreadFeedActivity) -> some View {
            ThreadRunningToolRowView(
                row: ThreadWorkActivityRow(activity: activity, isLive: false, standInGroupID: nil, standInLabel: nil),
                isExpanded: false, isCopied: false, onToggle: {}, onCopied: {}
            )
        }
        for (name, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
            let view = VStack(alignment: .leading, spacing: 16) {
                row(command)
                row(step)
                ThreadMediaGenCardView(media: done, onReuse: {}, onEdit: {})
                ThreadMediaGenCardView(media: failed, onReuse: {}, onEdit: nil)
                ThreadTasksProgressBannerView(snapshot: tasks)
                ThreadTasksProgressBannerView(snapshot: tasks, initiallyExpanded: true)
            }
            .padding(16)
            .frame(width: 390)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.threadFeedStaticRendering, true)
            .environment(\.colorScheme, name == "dark" ? .dark : .light)
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            let image = try XCTUnwrap(renderer.cgImage, name)
            XCTAssertGreaterThan(image.height, 1_000)
            if let folder = ProcessInfo.processInfo.environment["B22_I2_RENDER_DIR"] {
                let url = URL(fileURLWithPath: folder).appendingPathComponent("b22-i2-\(name).png")
                let sink = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(sink, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(sink))
            }
        }
    }
}

private final class CallCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    func increment() { lock.withLock { count += 1 } }
}

private final class LinesBox: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: [[String: Any]]
    init(_ lines: [[String: Any]]) { stored = lines }
    var lines: [[String: Any]] { lock.withLock { stored } }
    func append(_ line: [String: Any]) { lock.withLock { stored.append(line) } }
}
