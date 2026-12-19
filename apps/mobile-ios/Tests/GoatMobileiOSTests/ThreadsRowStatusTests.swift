import XCTest
@testable import GoatMobileiOSCore

/// L8-03: the row shows RN's status word and icon for the host's 8-case status, and nothing for ready
/// (`thread-list-v2-row-meta.tsx:23-66`, `threadListPriority.ts:36-64,164-185`).
final class ThreadsRowStatusTests: XCTestCase {
    private func thread(_ status: ThreadListStatus, unread: Int = 0) -> ThreadSummary {
        ThreadSummary(id: "t", title: "T", projectName: "", machineName: "", previewText: "", runState: .idle,
                      unreadCount: unread, isPinned: false, machineID: "m", status: status)
    }

    func testEachStatusShowsRNsWordAndIcon() {
        let expected: [(ThreadListStatus, String, String, ThreadRowStatusPresentation.Tone)] = [
            (.approval, "Approval", "exclamationmark.shield", .warning),
            (.input, "Input", "questionmark.bubble", .focus),
            (.request, "Request", "person.crop.circle", .focus),
            (.working, "Working", "circle.dashed", .muted),
            (.waiting, "Waiting", "circle.dashed.inset.filled", .muted),
            (.failed, "Failed", "exclamationmark.circle", .danger),
            (.limited, "Limited", "exclamationmark.circle", .warning),
        ]
        for (status, word, icon, tone) in expected {
            let presentation = ThreadRowStatusPresentation.presentation(for: status)
            XCTAssertEqual(presentation?.label, word, "\(status)")
            XCTAssertEqual(presentation?.systemImage, icon, "\(status)")
            XCTAssertEqual(presentation?.tone, tone, "\(status)")
        }
        XCTAssertEqual(ThreadRowStatusPresentation.presentation(for: .working)?.showsSpinner, true)
        XCTAssertNil(ThreadRowStatusPresentation.presentation(for: .ready), "a finished row shows the time instead")
    }

    func testOnlyApprovalAndInputAskThePersonAndWorkingAndWaitingRun() {
        let rank = { (status: ThreadListStatus) in
            ThreadListPartition.priorityRank(self.thread(status), settled: false, heldSettled: nil)
        }
        XCTAssertEqual(rank(.approval), 0)
        XCTAssertEqual(rank(.input), 0)
        XCTAssertNil(rank(.request), "RN does not rank a guest request")
        XCTAssertEqual(rank(.working), 1)
        XCTAssertEqual(rank(.waiting), 1)
        XCTAssertNil(rank(.failed))
        XCTAssertNil(rank(.limited))
        XCTAssertNil(rank(.ready))
    }

    func testTheLegacyRunStateStillMapsOntoTheStatus() {
        let legacy = ThreadSummary(id: "t", title: "T", projectName: "", machineName: "", previewText: "", 
                                   runState: .needsApproval, unreadCount: 0, isPinned: false)
        XCTAssertEqual(legacy.status, .approval)
        XCTAssertEqual(thread(.input).runState, .needsApproval)
        XCTAssertEqual(thread(.waiting).runState, .running)
        XCTAssertEqual(thread(.limited).runState, .failed)
        XCTAssertEqual(thread(.ready).runState, .idle)
    }
}
