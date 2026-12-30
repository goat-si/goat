import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Reopen on a row of the Threads shelf. Which threads stand there is tested in Rust (partition_list_rules_tests.rs).
@MainActor
final class ThreadsShelfRuleTests: XCTestCase {
    private func thread(_ id: String) -> ThreadSummary {
        ThreadSummary(id: id, title: id, projectName: "p", machineName: "m", previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: "m")
    }

    func testAShelfRowOffersReopenAndTheOpenThreadStaysInTheClosedShelf() throws {
        var closed = ThreadListPartitionInput(threads: [thread("a"), thread("b")])
        closed.lifecycle.capabilities = ["m": [.settlement, .snooze]]
        closed.preferences.settledShelfExpanded = false
        closed.selectedThreadID = "b"
        let layout = ThreadListPartition.build(closed)
        XCTAssertEqual(layout.rows.map(\.id), ["b"])
        let row = try XCTUnwrap(layout.items.compactMap { if case .row(let row) = $0 { row } else { nil } }.first)
        XCTAssertTrue(ThreadRowActionContext(row: row, capabilities: [.settlement], calls: [.unsettle]).canUnsettle)
    }

    func testReopenIsReadFromTheCardAndKeepsTheStoredStateApart() {
        func record(_ override: String?) -> LiveThreadCardLifecycleRecord {
            LiveThreadListCatalogStore.parseLifecycleRecord(
                from: override.map { ["settledOverride": $0] } ?? [:], transportEnvironmentID: "e", rawThreadID: "t", status: .ready, branch: nil,
                providerInstanceID: nil, updatedAtMs: 0
            )
        }
        XCTAssertEqual([record(nil), record("active"), record("settled")].map(\.isKeptActive), [false, true, false])
        XCTAssertEqual([record(nil), record("active"), record("settled")].map(\.settled), [false, false, true])
    }
}
