import XCTest
@testable import GoatMobileiOSCore

/// L8-09: queued messages carry `createdAt: Date` and a typed wait reason worded in the view
/// (RN `renderMessageEntry.tsx:551,584-586`, `PendingMessageWaitReason.tsx:62-139`), never a fixed `"Queued"`.
final class S8P8QueuedMessageLabelTests: XCTestCase {
    func testPendingAndAcknowledgedStatusLabelsUsePendingAndFormattedCreatedAt() {
        let createdAt = Date(timeIntervalSince1970: 1_700_000_000)
        let entry = OutboxMessageEntry(
            id: "outbox-1",
            threadID: "thr-1",
            text: "hello",
            createdAt: createdAt,
            waitReason: .offline
        )

        XCTAssertEqual(
            QueuedMessagePresentation.statusLabel(for: entry, acknowledged: false, formatTime: { _ in "22:13" }),
            "Pending"
        )
        XCTAssertEqual(
            QueuedMessagePresentation.statusLabel(for: entry, acknowledged: true, formatTime: { date in
                XCTAssertEqual(date, createdAt)
                return "22:13"
            }),
            "22:13"
        )
    }

    func testTypedWaitReasonsWordInViewMatchingRN() {
        XCTAssertNil(QueuedMessagePresentation.waitReasonText(for: nil))
        XCTAssertEqual(
            QueuedMessagePresentation.waitReasonText(for: .offline),
            "Waiting for connection"
        )
        XCTAssertEqual(
            QueuedMessagePresentation.waitReasonText(for: .planUnavailable(machine: "Mac Studio")),
            "Plan mode isn't available for this engine on Mac Studio. Switch to Build, then send again."
        )
        XCTAssertEqual(
            QueuedMessagePresentation.waitReasonText(for: .uploadRetryExhausted),
            "Attachment upload failed. Retry to send this message."
        )
        XCTAssertTrue(QueuedMessagePresentation.offersRetry(for: .uploadRetryExhausted))
        XCTAssertFalse(QueuedMessagePresentation.offersRetry(for: .offline))
        XCTAssertEqual(
            QueuedMessagePresentation.waitReasonText(for: .serverReason("Waiting for the turn to finish")),
            "Waiting for the turn to finish"
        )
        XCTAssertNil(QueuedMessagePresentation.waitReasonText(for: .serverReason("   ")))
        XCTAssertEqual(
            QueuedMessagePresentation.waitReasonText(for: .deliveryUncertain),
            "The connection dropped before the computer confirmed the message."
        )
        XCTAssertEqual(
            QueuedMessagePresentation.waitReasonText(for: .conflict("Thread state changed")),
            "Thread state changed"
        )
    }

    func testPreviewClientQueuesOutboxEntryWithTypedOfflineWaitReasonAndCreatedAt() async throws {
        let before = Date()
        let client = PreviewGoatCoreClient()
        let entry = try await client.queueOutboxMessage(threadID: "thr-ios-scaffold", text: "queued offline", attachments: [])
        let after = Date()

        XCTAssertEqual(entry.waitReason, .offline)
        XCTAssertGreaterThanOrEqual(entry.createdAt, before)
        XCTAssertLessThanOrEqual(entry.createdAt, after)
    }
}
