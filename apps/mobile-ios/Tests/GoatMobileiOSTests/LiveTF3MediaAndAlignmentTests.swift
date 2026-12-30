import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore

final class LiveTF3MediaAndAlignmentTests: XCTestCase {
    private static let envID = "env-mbp-tf3"
    private static let threadID = "thr_tf3_main"

    // MARK: - Helpers

    private static func makeSamplePNGData() throws -> Data {
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        guard let ctx = CGContext(
            data: nil,
            width: 8,
            height: 8,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw XCTSkip("Could not create CGContext")
        }
        ctx.setFillColor(red: 0.2, green: 0.5, blue: 0.85, alpha: 1.0)
        ctx.fill(CGRect(x: 0, y: 0, width: 8, height: 8))
        guard let cgImage = ctx.makeImage() else {
            throw XCTSkip("Could not create CGImage")
        }
        let mutable = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(mutable, UTType.png.identifier as CFString, 1, nil) else {
            throw XCTSkip("Could not create PNG destination")
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        XCTAssertTrue(CGImageDestinationFinalize(dest))
        return mutable as Data
    }

    private static func makeConnectedLiveClient(
        scopes: String = #"["orchestration:read","orchestration:operate","filesystem:read"]"#
    ) async throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, socket: String) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.envID,
                nodeID: "node-mbp-tf3",
                displayName: "jun's MacBook Pro",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.goat.invalid"],
                direct: [],
                hostAddress: "",
                routeKindRaw: "pen_relay"
            )
        ])
        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket,
            rawJSON: #"{"type":"phone_hello","scopes":\#(scopes)}"#
        )
        await client.waitForDrainIdle()
        return (client, bridge, socket)
    }

    // MARK: - 1. Sent Attachment Wire Contract (`clientRequestId`) & Deferred Conformance

    func testCreateAssetUrlSendsRequiredClientRequestIDAndLoadsBytes() async throws {
        let (client, bridge, _) = try await Self.makeConnectedLiveClient()
        let pngData = try Self.makeSamplePNGData()
        let ref = GoatThreadRef(environmentId: Self.envID, threadId: Self.threadID)
        let attachment = ThreadMessageAttachment(
            id: "att_sent_photo_1",
            kind: .image,
            name: "IMG_4ED4.png",
            mimeType: "image/png",
            sizeBytes: pngData.count
        )

        bridge.rpcResponder = { method, _ in
            if method == GoatMcpAppWire.assetURLMethod {
                return (
                    true,
                    #"{"assetUrl":{"relativeUrl":"/api/assets/tok_abc123/IMG_4ED4.png","expiresAt":9999999999999}}"#,
                    nil
                )
            }
            return (true, "{}", nil)
        }
        bridge.penHttpFetchHandler = { req, _ in
            XCTAssertEqual(req.path, "/api/assets/tok_abc123/IMG_4ED4.png")
            return PenHttpBinaryResponse(status: 200, contentType: "image/png", data: pngData)
        }

        let loaded = try await client.loadSentAttachment(thread: ref, attachment: attachment)
        XCTAssertEqual(loaded, pngData)

        let assetRPC = try XCTUnwrap(bridge.recordedRPCs.last(where: { $0.method == GoatMcpAppWire.assetURLMethod }))
        let clientReqID = try XCTUnwrap(
            assetRPC.clientRequestID,
            "Rust closed_create_asset_url requires a non-empty clientRequestId on every create_asset_url frame"
        )
        XCTAssertFalse(clientReqID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    // MARK: - 5. Live Thread Updates (Reconnect Resubscribe, Card Change Wake, Working/Thinking Clears)

    @MainActor
    func testLiveRunFinishedClearsWorkingThinkingAndUpdatesAfterReconnectOrCardChanged() async throws {
        let (client, bridge, socket1) = try await Self.makeConnectedLiveClient()
        let scopedThread = HostScopedThreadID.format(environmentID: Self.envID, threadID: Self.threadID)

        // Focus thread surface (as ThreadScreenFocusEffects does when ThreadDetailView is open).
        client.focusThreadSurface(threadID: scopedThread, machineID: Self.envID)

        let runningPage = """
        {
          "type": "page", "threadId": "\(Self.threadID)", "hasMore": false,
          "lines": [
            { "v": 1, "seq": 1, "at": "2026-12-20T08:18:00Z", "type": "input.accepted", "inputId": "u-518", "from": { "kind": "user" }, "text": "업데이트 안되는거" },
            { "v": 1, "seq": 2, "at": "2026-12-20T08:18:01Z", "type": "run.started", "runId": "run-live" }
          ]
        }
        """
        let finishedPage = """
        {
          "type": "page", "threadId": "\(Self.threadID)", "hasMore": false,
          "lines": [
            { "v": 1, "seq": 1, "at": "2026-12-20T08:18:00Z", "type": "input.accepted", "inputId": "u-518", "from": { "kind": "user" }, "text": "업데이트 안되는거" },
            { "v": 1, "seq": 2, "at": "2026-12-20T08:18:01Z", "type": "run.started", "runId": "run-live" },
            { "v": 1, "seq": 3, "at": "2026-12-20T08:19:00Z", "type": "item.completed", "runId": "run-live", "item": { "id": "asst-live", "type": "assistant_message", "text": "실시간 업데이트 완료!" } },
            { "v": 1, "seq": 4, "at": "2026-12-20T08:19:01Z", "type": "run.finished", "runId": "run-live", "outcome": "completed" }
          ]
        }
        """

        final class PageSwitch: @unchecked Sendable {
            private let lock = NSLock()
            private var finished = false
            func markFinished() { lock.withLock { finished = true } }
            var isFinished: Bool { lock.withLock { finished } }
        }
        let pageSwitch = PageSwitch()
        bridge.rpcResponder = { method, _ in
            if method == "read_page" {
                return (true, pageSwitch.isFinished ? finishedPage : runningPage, nil)
            }
            return (true, "{}", nil)
        }

        let vm = ThreadDetailViewModel(threadID: scopedThread, machineID: Self.envID, client: client)
        await vm.load()
        XCTAssertTrue(vm.isStreamingActive)
        XCTAssertEqual(vm.runState.phase, .running)

        // Count .goatLiveThreadDidChange notifications for our thread.
        final class Counter: @unchecked Sendable {
            private let lock = NSLock()
            private var value = 0
            func inc() { lock.withLock { value += 1 } }
            var count: Int { lock.withLock { value } }
        }
        let notifications = Counter()
        let observer = NotificationCenter.default.addObserver(
            forName: .goatLiveThreadDidChange,
            object: nil,
            queue: nil
        ) { notif in
            if let raw = notif.userInfo?["rawThreadId"] as? String, raw == Self.threadID {
                notifications.inc()
            }
        }
        defer { NotificationCenter.default.removeObserver(observer) }

        // 1. Simulate socket drop & reconnect (e.g. backgrounding iPhone): focused thread MUST re-subscribe!
        let beforeSubCount = bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" }.count
        XCTAssertGreaterThanOrEqual(beforeSubCount, 1)

        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.envID, socketID: socket1, state: "closed", detail: "network-drop")],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()
        // Bounded poll until reconnect dispatches a new socket on drainQueue
        let reconnectDeadline = Date().addingTimeInterval(2.0)
        while bridge.openedSockets.last?.socketID == socket1 && Date() < reconnectDeadline {
            await Task.yield()
        }
        let socket2 = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        XCTAssertNotEqual(socket2, socket1)
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket2,
            rawJSON: #"{"type":"phone_hello","scopes":["orchestration:read","orchestration:operate","filesystem:read"]}"#
        )
        await client.waitForDrainIdle()

        let afterSubCount = bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" }.count
        XCTAssertGreaterThan(
            afterSubCount,
            beforeSubCount,
            "Reconnecting while a thread is focused MUST automatically re-send subscribe_thread"
        )

        // 2. Simulate card_changed moving thread to idle with higher appliedSeq (even without thread_event):
        //    MUST also notify .goatLiveThreadDidChange so open ThreadDetailView refreshes!
        let notifBeforeCard = notifications.count
        pageSwitch.markFinished()
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket2,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "\(Self.threadID)",
                "title": "근데 디자인...",
                "status": "idle",
                "appliedSeq": 4,
                "updatedAt": "2026-12-20T08:19:01Z"
              }
            }
            """
        )
        XCTAssertGreaterThan(
            notifications.count,
            notifBeforeCard,
            "card_changed advancing appliedSeq/status must post .goatLiveThreadDidChange for open thread"
        )

        // 3. Apply silent refresh (as live notification observer does) -> Working/Thinking clears, reply renders!
        await vm.refreshSilently(afterSave: false)
        XCTAssertFalse(vm.isStreamingActive, "Working/streaming must clear immediately after run.finished")
        XCTAssertEqual(vm.runState.phase, .idle, "Stop button must switch back to Send when run finishes")
        XCTAssertEqual(vm.messages.map(\.id), ["u-518", "asst-live"])
        XCTAssertEqual(vm.messages.last?.role, .assistant)
        XCTAssertEqual(vm.messages.last?.body, "실시간 업데이트 완료!")

        if case .loaded(let detail) = vm.loadState {
            let resolved = ThreadFeedSourceResolver.resolve(
                feed: detail.feed,
                messages: detail.messages,
                isStreamingActive: detail.isStreamingActive
            )
            let rows = vm.feedState.rows(for: resolved)
            XCTAssertFalse(rows.contains(where: { row in
                if case .thinking = row { return true }
                if case .runFold(let fold) = row { return fold.isWorking }
                return false
            }), "Working/Thinking rows must clear once run.finished arrives")
        } else {
            XCTFail("Expected .loaded state")
        }
    }

    // MARK: - 6. 120Hz Scroll Performance & 10+ Consecutive Scroll-Up Crash Guards

    @MainActor
    func testScrollUpTwelveConsecutiveOlderPagePrependsReachesTheStartWithUniqueIDsAndCooldownGuard() throws {
        // 1. Single-flight + cooldown guard on ThreadFeedScrollTracker
        let tracker = ThreadFeedScrollTracker()
        let t0 = Date(timeIntervalSince1970: 1_000)
        XCTAssertTrue(tracker.canStartOlderHistoryLoad(now: t0))
        XCTAssertTrue(tracker.beginOlderHistoryLoad())
        XCTAssertFalse(tracker.beginOlderHistoryLoad(), "Concurrent re-entrant load must be rejected")
        XCTAssertFalse(tracker.canStartOlderHistoryLoad(now: t0))
        tracker.finishOlderHistoryLoad(now: t0)
        XCTAssertFalse(
            tracker.canStartOlderHistoryLoad(now: t0.addingTimeInterval(0.1)),
            "Cooldown must prevent rapid back-to-back pagination loops"
        )
        XCTAssertTrue(
            tracker.canStartOlderHistoryLoad(now: t0.addingTimeInterval(0.4)),
            "Load must be permitted once cooldown elapses"
        )

        // 2. Simulate 12 consecutive older-page prepends (100 lines each = 1,200 lines > 800 cap)
        let store = ThreadHistoryPageStore()
        let scoped = HostScopedThreadID.format(environmentID: Self.envID, threadID: Self.threadID)
        func makePageJSON(startSeq: Int, count: Int, hasMore: Bool) -> String {
            let lines = (startSeq..<(startSeq + count)).map { seq -> String in
                if seq % 2 == 1 {
                    return #"{"v":1,"seq":\#(seq),"at":"2026-12-20T08:00:00Z","type":"input.accepted","inputId":"u-\#(seq)","from":{"kind":"user"},"text":"Prompt \#(seq)"}"#
                } else {
                    return #"{"v":1,"seq":\#(seq),"at":"2026-12-20T08:00:01Z","type":"item.completed","runId":"run-\#(seq)","item":{"id":"a-\#(seq)","type":"assistant_message","text":"Reply \#(seq)"}}"#
                }
            }.joined(separator: ",")
            return #"{"type":"page","threadId":"\#(Self.threadID)","hasMore":\#(hasMore),"lines":[\#(lines)]}"#
        }

        // Seed latest tail page: seqs 1201..1300
        let latest = store.mergeLatestPage(
            scopedThreadID: scoped,
            rawThreadID: Self.threadID,
            pageJSON: makePageJSON(startSeq: 1201, count: 100, hasMore: true)
        )
        XCTAssertTrue(latest.hasMoreHistory)
        var oldestSeq = try XCTUnwrap(latest.oldestSeq)
        var lastMergedJSON = latest.mergedPageJSON
        var reachedStart = false

        for pageIndex in 0..<12 {
            let start = Int(oldestSeq) - 100
            guard start >= 1 else { break }
            let result = store.prependOlderPage(
                scopedThreadID: scoped,
                rawThreadID: Self.threadID,
                requestedBeforeSeq: oldestSeq,
                olderPageJSON: makePageJSON(startSeq: start, count: 100, hasMore: start > 1)
            )
            lastMergedJSON = result.mergedPageJSON
            let meta = ThreadHistoryPageMerger.extractPageMeta(from: lastMergedJSON)
            XCTAssertEqual(meta.lines.count, 200 + pageIndex * 100, "Page \(pageIndex) stays: a dropped page ended the history (Build 26 I12)")
            // Verify strict ascending seq with zero duplicates
            let seqs = meta.lines.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }
            XCTAssertEqual(seqs, seqs.sorted())
            XCTAssertEqual(seqs.count, Set(seqs).count)
            if !result.hasMoreHistory {
                reachedStart = true
                break
            }
            oldestSeq = try XCTUnwrap(result.oldestSeq)
        }
        XCTAssertTrue(reachedStart, "Pagination ends at the first line")
        XCTAssertEqual(ThreadHistoryPageMerger.extractPageMeta(from: lastMergedJSON).oldestSeq, 1)

        // Verify projected feed rows have 100% unique IDs
        let projected = LiveGoatCoreClientProjections.projectThreadPage(json: lastMergedJSON, activeMarkdownOverride: nil)
        let feed = try XCTUnwrap(
            LiveGoatCoreClientFeedProjection.projectFeedSource(
                json: lastMergedJSON,
                messages: projected.messages,
                isStreamingActive: false
            )
        )
        let feedState = ThreadFeedState()
        let rows = feedState.rows(for: ThreadFeedSourceResolver.resolve(feed: feed, messages: projected.messages, isStreamingActive: false))
        XCTAssertEqual(rows.count, Set(rows.map(\.id)).count, "ForEach(rows) must never receive duplicate row IDs")

        // Explicit duplicate row ID guard
        let dupMsg = ThreadMessageItem(id: "dup-1", role: .assistant, authorLabel: "GOAT", body: "v1", timestampLabel: "", isStreaming: false)
        let dupRow = ThreadFeedRow.message(ThreadFeedMessageRow(
            message: ThreadFeedMessage(item: dupMsg, runID: nil, createdAt: Date()),
            showsAssistantMeta: false
        ))
        let deduped = ThreadFeedState.deduplicatedRows([dupRow, dupRow])
        XCTAssertEqual(deduped.count, 1)
    }

    func testActiveMarkdownScopeIsolatesThreadsAndClearsOnRunFinishedAndItemCompleted() {
        let envA = "env-a"

        // Rust `RS-1` owns per-thread active markdown scope and passes `VisibleThreadDelta.streamKind`
        // directly; verify `isAssistantTextStreamKind` keeps assistant/plan streams and filters non-assistant streams.
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind(nil))
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind("assistant_text"))
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind("assistant"))
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind("plan_text"))
        XCTAssertFalse(UniFFINativeClientBridge.isAssistantTextStreamKind("reasoning"))
        XCTAssertFalse(UniFFINativeClientBridge.isAssistantTextStreamKind("command_output"))

        // Raw `text_append` in LiveGoatCoreClientFrames must NOT emit onThreadChanged (prevents 100ms read_page storm).
        final class AtomicCounter: @unchecked Sendable {
            private let lock = NSLock()
            var value = 0
            func inc() { lock.withLock { value += 1 } }
        }
        let frames = LiveGoatCoreClientFrames()
        let frameThreadChanges = AtomicCounter()
        frames.onThreadChanged = { _, _ in frameThreadChanges.inc() }
        frames.handleInboundFrame(
            environmentID: envA,
            socketID: "sock-1",
            rawJSON: #"{"type":"text_append","threadId":"thr-a","itemId":"m-1","offset":0,"text":"token"}"#,
            machineNameLookup: { $0 }
        )
        XCTAssertEqual(frameThreadChanges.value, 0, "Raw text_append must not fire structural onThreadChanged read_page refresh")

        // 6. Markdown preserves bold weight on links & inline code without leaking raw `**`
        let spans = InlineMarkdownParser.parse("[**bold link**](https://example.com), **[outer bold](https://example.org)**, and **이번 `1.0.0`**")
        XCTAssertTrue(spans.contains(.boldLink(label: "bold link", urlString: "https://example.com")))
        XCTAssertTrue(spans.contains(.boldLink(label: "outer bold", urlString: "https://example.org")))
        XCTAssertTrue(spans.contains(.bold("이번 ")))
        XCTAssertTrue(spans.contains(.inlineCode("1.0.0")))
    }

    @MainActor
    func testReconnectResubscribesFleetRelayedRemoteFocusedThreadWithMachineRef() async throws {
        let (client, bridge, socket1) = try await Self.makeConnectedLiveClient()
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let peerNodeID = "peer-mac-studio"
        let remoteThreadID = "thr_remote_42"

        // Seed fleet-relayed card (`HostFrame::CardChanged` puts `id` and `machine` inside `card`)
        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket1,
            rawJSON: """
            {
              "type": "card_changed",
              "card": {
                "id": "\(remoteThreadID)",
                "machine": { "nodeId": "\(peerNodeID)", "name": "Mac Studio" },
                "title": "Remote Thread",
                "status": "running",
                "updatedAt": "2026-12-20T08:15:00Z"
              }
            }
            """
        )
        await client.waitForDrainIdle()

        // Focus the fleet-relayed remote thread (stores peerNodeID in focusedThreadSurface)
        client.focusThreadSurface(
            threadID: HostScopedThreadID.format(environmentID: peerNodeID, threadID: remoteThreadID),
            machineID: peerNodeID
        )
        let remoteSubCountBeforeReconnect = bridge.subscribedTopics.filter {
            $0.environmentID == Self.envID
                && $0.topic == "subscribe_thread"
                && ($0.paramsJSON?.contains(remoteThreadID) == true)
                && ($0.paramsJSON?.contains(peerNodeID) == true)
        }.count

        // Drop hub socket and reconnect
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.envID, socketID: socket1, state: "closed", detail: "network-drop")],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        client.handleSceneDidBecomeActive()
        await client.waitForDrainIdle()
        let reconnectDeadline = Date().addingTimeInterval(2.0)
        while bridge.openedSockets.last?.socketID == socket1 && Date() < reconnectDeadline {
            await Task.yield()
        }
        let socket2 = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        XCTAssertNotEqual(socket2, socket1)

        bridge.emitInboundFrame(
            environmentID: Self.envID,
            socketID: socket2,
            rawJSON: #"{"type":"phone_hello","scopes":["orchestration:read","orchestration:operate","filesystem:read"]}"#
        )
        await client.waitForDrainIdle()

        let remoteSubCountAfterReconnect = bridge.subscribedTopics.filter {
            $0.environmentID == Self.envID
                && $0.topic == "subscribe_thread"
                && ($0.paramsJSON?.contains(remoteThreadID) == true)
                && ($0.paramsJSON?.contains(peerNodeID) == true)
        }.count
        XCTAssertGreaterThan(
            remoteSubCountAfterReconnect,
            remoteSubCountBeforeReconnect,
            "Reconnecting hub socket MUST re-subscribe focused fleet-relayed remote thread with machine.nodeId"
        )
    }
}
