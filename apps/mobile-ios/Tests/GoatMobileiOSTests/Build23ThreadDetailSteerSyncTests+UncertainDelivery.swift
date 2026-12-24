import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 lane L5: a message the host may already have is never sent as a second one.
@MainActor
extension Build23ThreadDetailSteerSyncTests {
    private static let photo: [String: Any] = [
        "type": "image", "id": "att_1", "name": "photo.png", "mimeType": "image/png", "sizeBytes": 5,
    ]

    /// A message that was tried once without a certain answer.
    private func addTriedMessage(_ host: Host, status: String = "queued", attachments: [[String: Any]] = []) {
        var payload: [String: Any] = ["threadId": "thr-1", "text": "First words"]
        if !attachments.isEmpty { payload["attachments"] = attachments }
        host.bridge.outboxEntries = [NativeOutboxEntryRecord(
            entryID: "outbox-req-1", clientRequestID: "req-1", environmentID: "env-1", scopeID: "thr-1", kind: .threadMessage,
            payloadJSON: Self.json(payload), status: status, lastError: "socket reconnected before delivery ack",
            attachmentPathCount: attachments.count
        )]
    }

    private func waitFor(_ condition: () -> Bool) async {
        let end = Date().addingTimeInterval(5)
        while !condition(), Date() < end {
            try? await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep bounded poll
        }
    }

    func testAFailedMessageTheHostHasStaysOutOfTheComposer() async throws {
        let log = Log(Self.running)
        let host = try await makeHost(lines: { log.lines })
        addTriedMessage(host, status: "failed")
        let vm = await openThread(host)
        XCTAssertEqual(vm.outboxEntries.map(\.id), ["outbox-req-1"])
        log.append(Self.line(6, "input.accepted", ["inputId": "in_7", "text": "First words", "clientRequestId": "req-1"]))
        let taken = await vm.editPendingOutboxEntry(id: "outbox-req-1")
        XCTAssertFalse(taken)
        XCTAssertEqual(vm.draftText, "", "Sending it from the composer would send it twice")
        XCTAssertEqual(host.bridge.outboxEntries.map(\.clientRequestID), ["req-1"])
        XCTAssertNotNil(vm.sendErrorMessage)
    }

    func testAFailedMessageTheHostLacksGoesBackToTheComposer() async throws {
        let host = try await makeHost(lines: { Self.running })
        addTriedMessage(host, status: "failed")
        let vm = await openThread(host)
        let taken = await vm.editPendingOutboxEntry(id: "outbox-req-1")
        XCTAssertTrue(taken, vm.sendErrorMessage ?? "")
        XCTAssertEqual(vm.draftText, "First words")
        XCTAssertTrue(host.bridge.outboxEntries.isEmpty)
    }

    func testAnEditKeepsAPhotoThatIsAlreadyUploaded() async throws {
        let host = try await makeHost(lines: { Self.running })
        addTriedMessage(host, attachments: [Self.photo])
        let vm = await openThread(host)
        let opened = await vm.editPendingOutboxEntry(id: "outbox-req-1")
        XCTAssertTrue(opened)
        XCTAssertTrue(vm.stagedAttachments.isEmpty, "The composer cannot send a photo without its file")
        XCTAssertEqual(host.bridge.outboxEntries.count, 1)
        vm.draftText = "Better words"
        let saved = await vm.saveEditedQueuedMessage()
        XCTAssertTrue(saved, vm.sendErrorMessage ?? "")
        let kept = try XCTUnwrap(host.bridge.outboxEntries.first)
        XCTAssertTrue(kept.payloadJSON.contains("Better words"))
        XCTAssertTrue(kept.payloadJSON.contains("att_1"))
        XCTAssertNotEqual(kept.clientRequestID, "req-1")
    }

    func testAnEditIsNotSavedWhileTheMessageIsSentAgain() async throws {
        let host = try await makeHost(lines: { Self.running })
        addTriedMessage(host)
        let vm = await openThread(host)
        // The same thread in a second window.
        let other = await openThread(host)
        let answering = host.bridge.rpcResponder
        vm.beginEditingQueuedMessage(try XCTUnwrap(vm.outboxEntries.first))
        vm.draftText = "Better words"
        other.beginEditingQueuedMessage(try XCTUnwrap(other.outboxEntries.first))
        other.draftText = "Other words"

        host.bridge.rpcResponder = nil
        let resend = Task { await vm.retryOutboxEntry(id: "outbox-req-1") }
        await waitFor { host.bridge.recordedRPCs.contains { $0.method == "send_input" } }
        host.bridge.rpcResponder = answering
        let saved = await vm.saveEditedQueuedMessage()
        let savedElsewhere = await other.saveEditedQueuedMessage()
        XCTAssertFalse(saved)
        XCTAssertFalse(savedElsewhere)
        XCTAssertEqual(host.bridge.outboxEntries.map(\.clientRequestID), ["req-1"], "The first text may arrive at any moment")

        host.bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-1", socketID: host.socket, state: "disconnected", detail: "1006")], hasMore: false
        ))
        await resend.value
    }

    func testAPlanIsOpenAgainOnceItsWaitingAnswerIsDiscarded() async throws {
        let host = try await makeHost(lines: { Self.running }, other: { method, _ in
            method == "send_input" ? (false, nil, "RPC 'send_input' timed out after 30000 ms") : nil
        })
        let vm = await openThread(host)
        _ = await vm.approveProposedPlan(ThreadProposedPlanCard(planID: "plan-1", markdown: "# Plan"))
        XCTAssertNotNil(vm.sendErrorMessage, "The host has not answered")
        let waiting = try XCTUnwrap(vm.outboxEntries.first)
        await vm.cancelOutboxEntry(id: waiting.id)
        XCTAssertTrue(vm.outboxEntries.isEmpty)
        XCTAssertNil(vm.settledProposedPlanStatusByID["plan-1"])
    }

    nonisolated private static func planLines() -> [[String: Any]] {
        running + [line(6, "item.completed", ["runId": "run_1", "item": [
            "id": "plan-1", "type": "proposed_plan", "markdown": "# Plan", "runId": "run_1",
        ]])]
    }

    func testAPlanStaysAnsweredOnANewScreenWhileItsAnswerWaits() async throws {
        let host = try await makeHost(lines: { Self.planLines() }, other: { method, _ in
            method == "send_input" ? (false, nil, "RPC 'send_input' timed out after 30000 ms") : nil
        })
        let vm = await openThread(host)
        let plan = try XCTUnwrap(vm.messages.compactMap(\.proposedPlan).first)
        XCTAssertEqual(plan.status, .pending)
        _ = await vm.approveProposedPlan(plan)
        let waiting = try XCTUnwrap(vm.outboxEntries.first)

        let next = await openThread(host)
        XCTAssertEqual(next.messages.compactMap(\.proposedPlan).first?.status, .approved, "A second approval would start the work twice")
        await next.cancelOutboxEntry(id: waiting.id)
        XCTAssertEqual(next.messages.compactMap(\.proposedPlan).first?.status, .pending)
        let last = await openThread(host)
        XCTAssertEqual(last.messages.compactMap(\.proposedPlan).first?.status, .pending)
    }

    func testAReplyTypedAfterCancellingAnEditSurvivesItsSave() async throws {
        let host = try await makeHost(lines: { Self.running })
        addTriedMessage(host)
        let vm = await openThread(host)
        let answering = host.bridge.rpcResponder
        vm.draftText = "My reply"
        vm.beginEditingQueuedMessage(try XCTUnwrap(vm.outboxEntries.first))
        vm.draftText = "Better words"
        let asked = host.bridge.recordedRPCs.count
        host.bridge.rpcResponder = { method, params in
            // The host answers slowly enough for the person to go on.
            Thread.sleep(forTimeInterval: 0.4)  // discipline-allow: test-fixed-sleep a slow host
            return answering?(method, params) ?? (true, "{}", nil)
        }
        let save = Task { await vm.saveEditedQueuedMessage() }
        await waitFor { host.bridge.recordedRPCs.count > asked }
        vm.cancelEditingQueuedMessage()
        vm.draftText = "My reply, longer"
        _ = await save.value
        XCTAssertEqual(vm.draftText, "My reply, longer")
        XCTAssertNil(vm.editingQueuedEntry)
    }
}
