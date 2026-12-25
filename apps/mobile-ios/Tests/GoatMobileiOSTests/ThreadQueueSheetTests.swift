import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The sheet with the messages of a thread that wait on this device.
@MainActor
final class ThreadQueueSheetTests: XCTestCase {
    private typealias Fixture = Build23ThreadDetailSteerSyncTests

    private func addMessage(_ host: Fixture.Host) {
        host.bridge.outboxEntries = [NativeOutboxEntryRecord(
            entryID: "outbox-req-1", clientRequestID: "req-1", environmentID: "env-1", scopeID: "thr-1", kind: .threadMessage,
            payloadJSON: Fixture.json(["threadId": "thr-1", "text": "First words"]), status: "queued"
        )]
    }

    private func disconnect(_ host: Fixture.Host) async {
        host.bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: host.socket, state: "disconnected", detail: "1006")], hasMore: false
        ))
        await host.client.waitForDrainIdle()
    }

    private func openSheet(_ host: Fixture.Host) async -> ThreadQueueSheetModel {
        let model = ThreadQueueSheetModel(client: host.client, threadID: Fixture.threadID, machineID: "env-1")
        await model.load()
        return model
    }

    private func waitFor(_ condition: () -> Bool) async {
        let end = Date().addingTimeInterval(5)
        while !condition(), Date() < end {
            try? await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep bounded poll
        }
    }

    func testRetryKeepsTheMessageWhileTheComputerIsAway() async throws {
        let host = try await Fixture().makeHost(lines: { Fixture.running })
        await disconnect(host)
        addMessage(host)
        let model = await openSheet(host)
        let entry = try XCTUnwrap(model.entries?.first)
        await model.retry(entry)
        XCTAssertEqual(model.entries?.map(\.text), ["First words"])
        XCTAssertEqual(host.bridge.outboxEntries.map(\.entryID), ["outbox-req-1"])
        XCTAssertNotNil(model.notes[entry.id], "The person reads why it still waits")
        XCTAssertTrue(model.busyIDs.isEmpty)
    }

    func testTheMessageStaysInTheListUntilTheComputerHasIt() async throws {
        let host = try await Fixture().makeHost(lines: { Fixture.running })
        addMessage(host)
        let model = await openSheet(host)
        let entry = try XCTUnwrap(model.entries?.first)
        let answering = host.bridge.rpcResponder
        host.bridge.rpcResponder = nil
        let retry = Task { await model.retry(entry) }
        await waitFor { host.bridge.recordedRPCs.contains { $0.method == "send_input" } }
        XCTAssertEqual(model.entries?.map(\.id), [entry.id], "Nobody has answered yet")
        XCTAssertTrue(model.busyIDs.contains(entry.id))
        host.bridge.rpcResponder = answering
        await disconnect(host)
        await retry.value
        XCTAssertEqual(model.entries?.map(\.id), [entry.id], "The answer never came")
    }

    func testAnUnreadQueueIsNotAnEmptyOne() async {
        let model = ThreadQueueSheetModel(client: UnconfiguredGoatCoreClient(), threadID: "thr-1", machineID: nil)
        XCTAssertNil(model.entries)
        await model.load()
        XCTAssertNil(model.entries)
        XCTAssertNotNil(model.loadError)
    }

    func testDeleteAsksFirstAndSaysThatTheMessageWasNotSent() {
        let ko = Locale(identifier: "ko"), en = Locale(identifier: "en")
        let waiting = OutboxMessageEntry(id: "outbox-1", threadID: "t", text: "Hi", waitReason: .offline)
        XCTAssertEqual(QueuedMessageDeleteQuestion.title(ko), "이 메시지를 삭제할까요?")
        XCTAssertTrue(QueuedMessageDeleteQuestion.message(for: waiting, en).hasPrefix("This message has not been sent."))
        let unsure = OutboxMessageEntry(id: "outbox-2", threadID: "t", text: "Hi", waitReason: .deliveryUncertain)
        XCTAssertFalse(QueuedMessageDeleteQuestion.message(for: unsure, en).contains("has not been sent"))
    }

    /// The connection dropped, and the thread on screen has not heard of it yet.
    func testAMessageSentAsTheConnectionDropsWaitsAndIsGoneOnceDeleted() async throws {
        let fixture = Fixture()
        let host = try await fixture.makeHost(lines: { Fixture.running })
        let vm = await fixture.openThread(host)
        await disconnect(host)
        XCTAssertFalse(vm.isMachineOffline)
        vm.draftText = "Do not lose me"
        let sent = await vm.sendDraft()
        XCTAssertTrue(sent)
        XCTAssertEqual(vm.outboxEntries.map(\.text), ["Do not lose me"])
        let isOnItsWay = vm.messages.contains { if case .sending = $0.localTime { true } else { false } }
        XCTAssertFalse(isOnItsWay, "It waits here, nothing is sending it")

        let model = await openSheet(host)
        await model.delete(try XCTUnwrap(model.entries?.first))
        XCTAssertEqual(model.entries, [])
        await vm.refreshSilently()
        XCTAssertTrue(vm.outboxEntries.isEmpty)
        XCTAssertFalse(vm.messages.contains { $0.body == "Do not lose me" }, "A deleted message must not look like one being sent")
    }

    func testTheThreadAsksBeforeItDeletesAWaitingMessage() async throws {
        let fixture = Fixture()
        let host = try await fixture.makeHost(lines: { Fixture.running })
        await disconnect(host)
        addMessage(host)
        let vm = await fixture.openThread(host)
        let entry = try XCTUnwrap(vm.outboxEntries.first)
        let row = try XCTUnwrap(ThreadQueuedMessages.messages(for: [entry]).first)
        ThreadFeedRowView.resolveCancelQueuedAction(for: row, viewModel: vm)?()
        XCTAssertEqual(vm.queuedMessageToDelete?.id, entry.id)
        XCTAssertEqual(host.bridge.outboxEntries.count, 1)
    }

    // MARK: Rows with several buttons

    /// Reviewed by hand: neither puts two buttons into one List row at the same time.
    private static let reviewed: Set<String> = [
        "FileWebPreview.swift", // a page of its own
        "SettingsProviderAccountControls.swift", // the form or the one button that opens it
    ]

    func testNoListRowRunsSeveralButtonsWithOneTap() throws {
        let app = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let sources = FileManager.default.enumerator(at: app.appendingPathComponent("Sources"), includingPropertiesForKeys: nil)
        let files = try (sources?.allObjects as? [URL] ?? []).filter { $0.pathExtension == "swift" }
            .map { (name: $0.lastPathComponent, text: try String(contentsOf: $0, encoding: .utf8)) }
            .filter { $0.text.contains("import SwiftUI") }
        XCTAssertGreaterThan(files.count, 500)
        XCTAssertEqual(
            ListRowButtonScan.findings(in: files).filter { !Self.reviewed.contains($0.file) }, [],
            "Give the buttons of a List row a style, such as .settingsRowAction. Without one a tap anywhere in the row runs them all."
        )
    }

    func testTheScanFindsTheRowThatDeletedMessages() {
        func scan(_ style: String) -> [[Int]] {
            let text = """
            struct Sheet: View {
                var body: some View {
                    List { ForEach(entries) { entry in Row(entry: entry) } }
                }
            }
            struct Row: View {
                var body: some View {
                    VStack {
                        Text("\\(entry.text) {")
                        HStack {
                            Button("Retry") { retry() }
                            Button("Cancel", role: .destructive) { cancel() }
                        }\(style)
                    }
                    .swipeActions { Button("More") {} }
                }
            }
            """
            return ListRowButtonScan.findings(in: [("Sheet.swift", text)]).map(\.lines)
        }
        XCTAssertEqual(scan(""), [[11, 12]])
        XCTAssertEqual(scan(".buttonStyle(.settingsRowAction)"), [])
    }
}
