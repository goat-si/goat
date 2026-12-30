import XCTest
@testable import GoatMobileiOSCore

private extension ThreadSummary {
    static func fixture(id: String, machineID: String, runState: ThreadRunState) -> ThreadSummary {
        ThreadSummary(
            id: id, title: id, projectName: "p", machineName: machineID, previewText: "",
            runState: runState, unreadCount: 0, isPinned: false, machineID: machineID
        )
    }

    static func fixture(id: String, machineID: String, status: ThreadListStatus, isArchived: Bool = false) -> ThreadSummary {
        ThreadSummary(
            id: id, title: id, projectName: "p", machineName: machineID, previewText: "",
            runState: status.runState, unreadCount: 0, isPinned: false, isArchived: isArchived,
            machineID: machineID, status: status
        )
    }
}
