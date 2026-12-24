import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The saved thread list, which is the first screen after a launch while no computer has answered.
@MainActor
final class SavedThreadsTests: XCTestCase {
    private typealias Host = LaunchedHost
    private typealias Client = ScriptedGroupsClient

    private func record(_ card: [String: Any], on machine: String = Host.env) -> NativeShellCardRecord {
        let isRunning = card["status"] as? String == "running"
        var record = NativeShellCardRecord(
            environmentID: machine, threadID: card["id"] as? String ?? "", title: "", projectName: "", previewText: "", status: isRunning ? "running" : "idle",
            running: isRunning, needsYou: false, archived: false, pinned: false, ownedAgent: false, unreadCount: 0, updatedAtMs: 1
        )
        record.readFold(from: card)
        return record
    }

    /// The phone did not hold these threads in this run. They are only in the saved list.
    func testThreadsThatTheFirstAnswerLeftOutLeaveTheSavedList() async throws {
        let host = try await Host.connect()
        host.fake.shellCards = ["gone", "stays"].map { record(Host.card($0, running: true)) }
            + ["slow", "slow-gone"].map { record(Host.card($0, running: true), on: "node-slow") } + [record(Host.card("x", running: true), on: "node-other")]
        func saved() -> Set<String> { Set(host.fake.shellCards.map(\.threadID)) }
        await host.sayHello(Host.newHost)
        let subID = try XCTUnwrap(host.frames("subscribe_cards").last?["subId"] as? String)
        await host.emit(["type": "cards_changed", "subId": subID, "cards": [Host.card("stays", running: true)]])
        await host.emit(["type": "cards_caught_up", "subId": subID, "cursor": ["epoch": "e", "cardSeq": 1] as [String: Any]])
        XCTAssertEqual(saved(), ["stays", "slow", "slow-gone", "x"], "the linked machine has not answered")
        await host.emit(["type": "cards_changed", "subId": subID, "cards": [Host.card("slow", running: true, node: "node-slow")]])
        await host.emit(["type": "cards_caught_up", "subId": subID, "cursor": [
            "epoch": "e", "cardSeq": 1, "remotes": [["nodeId": "node-slow", "epoch": "e", "cardSeq": 1]],
        ] as [String: Any]])
        XCTAssertEqual(saved(), ["stays", "slow", "x"])
    }

    func testASavedCoordinatorKeepsItsLineAndItsThreads() throws {
        let lead = Host.card("lead").merging(["children": ["total": 7, "running": 2, "needsYou": 0, "failed": 0, "done": 5]]) { $1 }
        let threads = LiveGoatCoreClient(bridge: FakeNativeClientBridge(), identity: .preview, enableNetworkMonitor: false)
            .savedThreads([record(lead), record(Host.card("c", running: true, launcher: "lead"))])
        XCTAssertEqual(threads.first?.childCounts.total, 7)
        XCTAssertEqual(threads.last?.launchOrigin?.threadID, "lead")
        let layout = ThreadListPartition.build(ThreadListPartitionInput(threads: threads))
        XCTAssertEqual(layout.rows.map(\.id), [Host.scoped("lead")])
        let lines = layout.items.compactMap { if case .launchGroup(let group) = $0 { group.counts } else { nil } }
        XCTAssertEqual(lines.map(\.total), [7])
        XCTAssertEqual(lines.map(\.running), [2])
    }

    #if canImport(GoatClientCore)
    func testTheCoreRemovesThemAndReadsTheRestWithItsCoordinator() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("saved-threads-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let bridge = try UniFFINativeClientBridge(
            conversationsDBPath: folder.appendingPathComponent("conversations.sqlite").path, shellStorePath: folder.appendingPathComponent("shell.sqlite").path
        )
        let lead = Host.card("lead").merging(["children": ["total": 7, "running": 2, "needsYou": 0, "failed": 0, "done": 5]]) { $1 }
        // Another number than the one the bridge takes when it knows none.
        _ = try bridge.handle.attachSocket(environmentId: Host.env, socketId: "before", nowMs: UniFFINativeClientBridge.nowMs())
        let epoch = try bridge.handle.attachSocket(environmentId: Host.env, socketId: "s", nowMs: UniFFINativeClientBridge.nowMs()).attachmentEpoch
        bridge.recordAttachmentEpoch(environmentID: Host.env, socketID: "s", epoch: epoch)
        // The app reads the list at launch, which opens the file.
        XCTAssertEqual(try bridge.savedThreadIDs(machineID: Host.env), [])
        func receive(_ frame: [String: Any]) throws {
            _ = try bridge.handle.ingestRawFrame(
                environmentId: Host.env, socketId: "s", attachmentEpoch: epoch, rawJson: LiveGoatCoreClientProjections.encodeJSON(frame),
                nowMs: UniFFINativeClientBridge.nowMs()
            )
        }
        try receive(["type": "cards_changed", "subId": "x", "cards": [
            lead, Host.card("c", running: true, launcher: "lead"), Host.card("gone", running: true), Host.card("far", running: true, node: "node-b"),
        ]])
        func rows(_ count: Int, _ machine: String) async throws -> [String] {
            var found: [String] = []
            for _ in 0..<1_000 {
                found = try bridge.savedThreadIDs(machineID: machine)
                if found.count == count { break }
                try await Task.sleep(for: .milliseconds(5)) // discipline-allow: test-fixed-sleep bounded poll of the writer
            }
            return found.sorted()
        }
        let before = try await rows(3, Host.env), far = try await rows(1, "node-b")
        XCTAssertEqual(before, ["c", "gone", "lead"])
        XCTAssertEqual(far, ["far"])
        try bridge.removeSavedCard(threadID: "gone", nodeID: nil, environmentID: Host.env, socketID: "s")
        try bridge.removeSavedCard(threadID: "far", nodeID: "node-b", environmentID: Host.env, socketID: "s")
        let after = try await rows(2, Host.env), farAfter = try await rows(0, "node-b")
        XCTAssertEqual(after, ["c", "lead"])
        XCTAssertEqual(farAfter, [])
        let cards = try bridge.queryShellCards(environmentID: Host.env, limit: 10)
        XCTAssertEqual(cards.first { $0.threadID == "lead" }?.fold?.childCounts.total, 7)
        XCTAssertEqual(cards.first { $0.threadID == "c" }?.fold?.launchOrigin?.threadID, "lead")
    }
    #endif
}
