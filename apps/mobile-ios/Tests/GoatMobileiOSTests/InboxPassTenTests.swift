import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 10 rows for the Inbox.
@MainActor
final class InboxPassTenTests: XCTestCase {
    /// P10O1-03: a selected machine that left the machine list still names the pill (RN resolveMachineLabel falls back
    /// to the environment id, InboxTabScreen.tsx:601-608,781-785,906-913), so the pill never reads "All machines" while
    /// the filter is on.
    func testAnUnavailableSelectedMachineStillNamesThePill() {
        let studio = MachineSummary(id: "env-a", name: "Studio", transportLabel: "LAN", status: .online, activeThreadCount: 0)
        XCTAssertEqual(inboxMachinePillName(filter: "env-a", machines: [studio]), "Studio")
        XCTAssertEqual(inboxMachinePillName(filter: "env-gone", machines: [studio]), "env-gone")
        XCTAssertNil(inboxMachinePillName(filter: nil, machines: [studio]))
    }
}
