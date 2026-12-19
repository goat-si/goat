import XCTest
@testable import GoatMobileiOSCore

/// Pass 7 (P7T1a-09, P7T2b-04): the Machines sheet opened from Library lists Library's ordered machines with
/// preserveOrder and checks Library's own machine (LibraryTabScreen.tsx:162-169,705-713).
@MainActor
final class MachinesSheetConfigurationTests: XCTestCase {
    private func machine(_ id: String, _ status: MachineConnectionStatus, name: String? = nil) -> MachineSummary {
        MachineSummary(id: id, name: name ?? id, transportLabel: "Direct LAN", status: status, activeThreadCount: 0)
    }

    private func waiting(on machineID: String) -> ThreadSummary {
        ThreadSummary(id: "t-\(machineID)", title: "t", projectName: "p", machineName: machineID, previewText: "",
                      runState: .needsApproval, unreadCount: 0, isPinned: false, machineID: machineID)
    }

    func testLibraryGetsItsOrderPreserveOrderAndItsOwnMachineChecked() {
        let machines = [
            machine("z", .offline, name: "Zeta"),
            machine("a", .connecting, name: "Alpha"),
            machine("c", .online, name: "Charlie"),
            machine("b", .online, name: "Bravo"),
        ]
        let config = MachinesSheetConfiguration.make(
            surface: .library, machines: machines, threads: [waiting(on: "c")],
            sharedSelection: "a", librarySelection: "z", activeMachineID: "b"
        )
        // RN: online (incl. connecting) first, then Needs you -> online -> other -> error, then name.
        XCTAssertEqual(config.machines.map(\.environmentId), ["c", "b", "a", "z"])
        XCTAssertTrue(config.preserveOrder)
        XCTAssertFalse(config.allowAllOption)
        XCTAssertEqual(config.selectedEnvironmentId, "z", "Library checks its own machine, not the shared or active one")
    }

    func testLibraryWithoutItsOwnChoiceChecksTheActiveMachine() {
        let config = MachinesSheetConfiguration.make(
            surface: .library, machines: [machine("a", .online), machine("b", .online)], threads: [],
            sharedSelection: nil, librarySelection: nil, activeMachineID: "b"
        )
        XCTAssertEqual(config.selectedEnvironmentId, "b")
    }

    func testOtherTabsUseFleetOrderAllMachinesAndTheSharedSelection() {
        for surface in [MachinePillSurface.threads, .inbox, .bots] {
            let config = MachinesSheetConfiguration.make(
                surface: surface, machines: [machine("a", .online), machine("b", .online)], threads: [],
                sharedSelection: nil, librarySelection: "a", activeMachineID: "b"
            )
            XCTAssertFalse(config.preserveOrder)
            XCTAssertTrue(config.allowAllOption)
            XCTAssertNil(config.selectedEnvironmentId, "All machines is checked when nothing is picked")
        }
    }
}
