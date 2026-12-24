#if canImport(GoatClientCore)
import Foundation
import GoatClientCore
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I9 through the real Rust client: which live text reaches the phone's screen. `Build26ThinkingHangTests` covers the
/// same fixes with a fake bridge, which has no opinion about the active surface.
@MainActor
final class Build26ThinkingHangRustTests: XCTestCase {
    private struct Core {
        let bridge: UniFFINativeClientBridge
        let client: LiveGoatCoreClient
        let epoch: UInt64

        /// One frame from the hub's socket.
        func receive(_ frame: [String: Any]) throws {
            _ = try bridge.handle.ingestRawFrame(
                environmentId: "env-1", socketId: "sock-1", attachmentEpoch: epoch,
                rawJson: LiveGoatCoreClientProjections.encodeJSON(frame), nowMs: UniFFINativeClientBridge.nowMs()
            )
        }

        func text(_ text: String, at offset: Int, sub: String = "sub-1", kind: String? = nil, item: String = "m1", replace: Bool = false) throws {
            var frame: [String: Any] = [
                "type": "text_append", "subId": sub, "threadId": "thr-9", "itemId": item, "offset": offset, "text": text,
                "machine": ["nodeId": "node-9", "name": "Attic"],
            ]
            if let kind { frame["streamKind"] = kind }
            if replace { frame["replace"] = true }
            try receive(frame)
        }
    }

    private func makeCore() throws -> Core {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b26-i9-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        let bridge = try UniFFINativeClientBridge(
            conversationsDBPath: folder.appendingPathComponent("conversations.sqlite").path,
            shellStorePath: folder.appendingPathComponent("shell.sqlite").path
        )
        let client = LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false
        )
        let attached = try bridge.handle.attachSocket(environmentId: "env-1", socketId: "sock-1", nowMs: UniFFINativeClientBridge.nowMs())
        return Core(bridge: bridge, client: client, epoch: attached.attachmentEpoch)
    }

    /// The Rust client keeps at most 512 subscriptions of a socket (rpc/subscriptions.rs).
    func testAThreadOpenedManyTimesKeepsOneRecord() throws {
        let session = LiveHostRpcSessionCoordinator()
        for index in 1...600 {
            XCTAssertNoThrow(try session.registerSubscription(
                scopeID: "\(LiveHostRpcSessionCoordinator.threadScopePrefix)env-1::thr-1", environmentID: "env-1", socketID: "sock-1",
                topic: "subscribe_thread", paramsJSON: "{\"threadId\":\"thr-1\"}"
            ), "\(index)")
        }
    }

    /// The core gathers live text for 48 ms (`DEFAULT_STREAM_COALESCE_MS`), and the next piece releases it.
    private func pause() async { try? await Task.sleep(for: .milliseconds(80)) }  // discipline-allow: test-fixed-sleep the core's window

    /// The reply text the client hands to the screens meanwhile.
    private func shown(while act: () async throws -> Void) async rethrows -> String {
        let texts = Texts()
        let observer = NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: nil) { note in
            if let text = note.userInfo?["deltaText"] as? String { texts.add(text) }
        }
        defer { NotificationCenter.default.removeObserver(observer) }
        try await act()
        try? await Task.sleep(for: .milliseconds(300))  // discipline-allow: test-fixed-sleep a set time for text that may not come
        return texts.all.joined()
    }

    func testAnInboxThreadOfAMachineBehindTheHubStreams() async throws {
        let core = try makeCore()
        core.client.focusThreadSurface(threadID: "env-1::goat2-remote:node-9:thr-9", machineID: "env-1")
        let text = try await shown {
            try core.text("Hel", at: 0)
            await pause()
            try core.text("lo", at: 3)
        }
        XCTAssertEqual(text, "Hello")

        // What the screen published before: the core drops the text of a thread under that name.
        core.bridge.setActiveSurface(.thread(environmentID: "env-1", threadID: "goat2-remote:node-9:thr-9"))
        let lost = try await shown {
            try core.text(" aga", at: 5)
            await pause()
            try core.text("in", at: 9)
        }
        XCTAssertEqual(lost, "")
    }

    func testTextSentAgainAfterTheClaimIsWhole() async throws {
        let core = try makeCore()
        core.client.focusThreadSurface(threadID: "env-1::goat2-remote:node-9:thr-9", machineID: "env-1")
        _ = try await shown { try core.text("One two ", at: 0) }
        core.client.releaseThreadSurface()
        let away = try await shown { try core.text("three ", at: 8) }
        XCTAssertEqual(away, "", "Nothing shows the thread")

        core.client.focusThreadSurface(threadID: "env-1::goat2-remote:node-9:thr-9", machineID: "env-1")
        let back = try await shown {
            // The renewed feed starts with the whole text, which the core releases at once.
            try core.text("One two three ", at: 0, sub: "sub-2", replace: true)
        }
        XCTAssertEqual(back, "One two three ")
        let next = try await shown {
            try core.text("fo", at: 14, sub: "sub-2")
            await pause()
            try core.text("ur", at: 16, sub: "sub-2")
        }
        XCTAssertEqual(next, "four")
        XCTAssertEqual(core.bridge.activeMarkdownSnapshot(environmentID: "node-9", threadID: "thr-9"), "One two three four")
    }

    func testReasoningReachesTheRuntimeStoreAndNotTheReply() async throws {
        let core = try makeCore()
        core.client.focusThreadSurface(threadID: "env-1::goat2-remote:node-9:thr-9", machineID: "env-1")
        let store = core.client.frames.botSettings.runtimeStore
        store.handleFrame("thread_event", root: [
            "type": "thread_event", "threadId": "thr-9", "machine": ["nodeId": "node-9"],
            "line": ["seq": 2, "type": "run.started", "runId": "r1", "at": "2026-12-22T01:00:00Z"],
        ], environmentID: "env-1")
        let reply = try await shown {
            try core.text("Reading ", at: 0, kind: "reasoning_text", item: "rs1")
            await pause()
            try core.text("the test", at: 8, kind: "reasoning_text", item: "rs1")
        }
        XCTAssertEqual(reply, "")
        XCTAssertEqual(store.runningToolItems(environmentID: "node-9", rawThreadID: "thr-9").first?.item["text"] as? String, "Reading the test")
    }

    /// The core sends through a socket this test does not have, but it names the feed before that.
    func testTheBridgeNamesTheFeedItOpened() throws {
        let core = try makeCore()
        let params = #"{"threadId":"thr-9","compactWindow":true}"#
        let cursor = #"{"epoch":"e1","seq":4}"#
        _ = try? core.bridge.subscribeTopic(
            socketID: "sock-1", environmentID: "env-1", topic: "subscribe_thread", paramsJSON: params, cursor: cursor
        )
        let id = try XCTUnwrap(core.bridge.subscriptionID(environmentID: "env-1", topic: "subscribe_thread", paramsJSON: params))
        XCTAssertTrue(id.hasPrefix("sub-"), id)
        XCTAssertNil(core.bridge.subscriptionID(environmentID: "env-1", topic: "subscribe_thread", paramsJSON: "{}"))
        _ = try? core.bridge.unsubscribeTopic(socketID: "sock-1", environmentID: "env-1", topic: "subscribe_thread", paramsJSON: params)
        XCTAssertNil(core.bridge.subscriptionID(environmentID: "env-1", topic: "subscribe_thread", paramsJSON: params))
    }
}

private final class Texts: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: [String] = []
    func add(_ text: String) { lock.withLock { stored.append(text) } }
    var all: [String] { lock.withLock { stored } }
}
#endif
