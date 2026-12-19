import XCTest
@testable import GoatMobileiOSCore

/// Machines sheet rules against RN fleetModel.ts / FleetSwitcherSheet.tsx.
final class FleetMachinesTests: XCTestCase {
    private func machine(_ id: String, _ status: FleetMachineStatus, waiting: Int = 0, running: Int = 0, label: String? = nil, url: String? = nil) -> FleetMachineSummary {
        FleetMachineSummary(environmentId: id, label: label ?? id, status: status, waitingCount: waiting, runningCount: running, displayUrl: url)
    }

    private var fleet: [FleetMachineSummary] {
        [
            machine("studio", .online, running: 2, label: "Mac Studio"),
            machine("mini", .connecting, label: "Mac mini"),
            machine("air", .online, waiting: 1, label: "MacBook Air"),
            machine("nas", .sleeping, label: "homelab nas"),
            machine("old", .switchedOff, label: "old box"),
            machine("broken", .error, label: "broken vm"),
        ]
    }

    // fleetModel.ts:136-151: Online counts status == online only; Offline covers sleeping/switched off/error.
    func testCountsUseOnlineOnlyAndOfflineIncludesSleepingSwitchedOffError() {
        let counts = FleetModel.counts(fleet)
        XCTAssertEqual(counts.total, 6)
        XCTAssertEqual(counts.online, 2, "connecting must not count as online in the header or chip")
        XCTAssertEqual(counts.needsYou, 1)
        XCTAssertEqual(counts.offline, 3)
    }

    // fleetModel.ts:101-103,153-167: the Online filter also includes connecting.
    func testOnlineFilterIncludesConnectingWhileCountDoesNot() {
        let ids = FleetModel.filterAndSort(fleet, query: "", filter: .online).map(\.environmentId)
        XCTAssertEqual(Set(ids), ["studio", "mini", "air"])
        XCTAssertEqual(FleetModel.filterAndSort(fleet, query: "", filter: .needsYou).map(\.environmentId), ["air"])
        XCTAssertEqual(Set(FleetModel.filterAndSort(fleet, query: "", filter: .offline).map(\.environmentId)), ["nas", "old", "broken"])
    }

    // fleetModel.ts:118-134: Needs you -> Online (more running first) -> other -> Error.
    func testFleetOrder() {
        let ids = FleetModel.filterAndSort(fleet, query: "", filter: .all).map(\.environmentId)
        XCTAssertEqual(ids.first, "air")
        XCTAssertEqual(ids[1], "studio")
        XCTAssertEqual(ids.last, "broken")
    }

    // fleetModel.ts:178-187: search label, id and display URL, case-insensitive.
    func testSearchMatchesLabelIdAndDisplayURL() {
        var machines = fleet
        machines.append(machine("x1", .online, label: "Build host", url: "100.64.1.9:3773"))
        XCTAssertEqual(FleetModel.filterAndSort(machines, query: "  MAC STUDIO ", filter: .all).map(\.environmentId), ["studio"])
        XCTAssertEqual(FleetModel.filterAndSort(machines, query: "broken", filter: .all).map(\.environmentId), ["broken"])
        XCTAssertEqual(FleetModel.filterAndSort(machines, query: "100.64", filter: .all).map(\.environmentId), ["x1"])
    }

    // fleetModel.ts:211-233: searching flattens the list: no sections, no All machines row.
    func testSearchingFlattensListAndHidesAllMachinesRow() {
        let items = FleetModel.listItems(fleet, query: "mac", filter: .all, pinnedIds: ["studio"], recentIds: ["mini"], includeAllOption: true)
        XCTAssertFalse(items.contains { if case .section = $0 { return true } else { return false } })
        XCTAssertFalse(items.contains { if case .allMachines = $0 { return true } else { return false } })
        XCTAssertEqual(items.count, 3)
        let filtered = FleetModel.listItems(fleet, query: "", filter: .offline, pinnedIds: [], recentIds: [], includeAllOption: true)
        XCTAssertFalse(filtered.contains { if case .allMachines = $0 { return true } else { return false } })
    }

    // fleetModel.ts:212-219,256-309: All machines row first, Pinned, Recent without pinned, All repeats pinned.
    func testUnfilteredSectionsAllMachinesRowAndRepeatedPinned() {
        let items = FleetModel.listItems(fleet, query: "", filter: .all, pinnedIds: ["studio"], recentIds: ["studio", "nas"], includeAllOption: true)
        XCTAssertEqual(items.first, .allMachines(total: 6, online: 2))
        XCTAssertEqual(items[1], .section(.pinned, count: 1))
        XCTAssertEqual(items[3], .section(.recent, count: 1))
        guard case .machine(let recent, _, .recent, _) = items[4] else { return XCTFail("recent row expected") }
        XCTAssertEqual(recent.environmentId, "nas", "a pinned machine never repeats under Recent")
        let allRows = items.compactMap { item -> (String, Bool)? in
            if case .machine(let m, let pinned, .all, _) = item { return (m.environmentId, pinned) }
            return nil
        }
        XCTAssertEqual(allRows.count, 6)
        XCTAssertTrue(allRows.contains { $0.0 == "studio" && $0.1 }, "All machines repeats the pinned machine with its pin state")
    }

    func testAllMachinesRowNeedsOptionAndMachines() {
        XCTAssertFalse(FleetModel.listItems(fleet, query: "", filter: .all, pinnedIds: [], recentIds: [], includeAllOption: false)
            .contains { if case .allMachines = $0 { return true } else { return false } })
        XCTAssertTrue(FleetModel.listItems([], query: "", filter: .all, pinnedIds: [], recentIds: [], includeAllOption: true).isEmpty)
    }

    func testPinnedSectionCapsAtFive() {
        let many = (0..<8).map { machine("m\($0)", .online) }
        let items = FleetModel.listItems(many, query: "", filter: .all, pinnedIds: many.map(\.environmentId), recentIds: [], includeAllOption: false)
        XCTAssertEqual(items.first, .section(.pinned, count: 5))
    }

    func testPreserveOrderKeepsCallerOrder() {
        let ids = FleetModel.filterAndSort(fleet, query: "", filter: .all, preserveOrder: true).map(\.environmentId)
        XCTAssertEqual(ids, fleet.map(\.environmentId))
    }

    // FleetSwitcherSheet.tsx:184-199.
    func testRowMetaLabels() {
        XCTAssertEqual(FleetRowCopy.metaLabel(machine("a", .online, waiting: 2, running: 3)), "Needs you · 2")
        XCTAssertEqual(FleetRowCopy.metaLabel(machine("a", .online, running: 3)), "Online · 3 working")
        XCTAssertEqual(FleetRowCopy.metaLabel(machine("a", .switchedOff)), "Switched off")
    }

    // FleetSwitcherSheet.tsx:124-128: query and filter reset on close.
    func testSheetStateResetsQueryAndFilter() {
        var state = FleetSwitcherSheetState(query: "mac", filter: .offline)
        state.reset()
        XCTAssertEqual(state, FleetSwitcherSheetState())
        XCTAssertEqual(state.filter, .all)
    }

    // FleetSwitcherSheet.tsx:273-302.
    func testOfflineHubPromptPrefersAlwaysOnStandbyAndAddsLaptopNoteOnlyForLaptops() throws {
        let machines = [
            machine("hub", .offline, label: "Old Hub"),
            machine("laptop", .online, label: "MacBook Pro"),
            machine("studio", .online, label: "Mac Studio"),
        ]
        let pair = try XCTUnwrap(FleetModel.offlineHubStandby(machines: machines, hubEnvironmentId: "hub"))
        XCTAssertEqual(pair.standby.environmentId, "studio")
        let prompt = FleetHubPrompt(hub: pair.hub, standby: pair.standby)
        XCTAssertEqual(prompt.bannerTitle, "Hub (Old Hub) is offline")
        XCTAssertEqual(prompt.alertTitle, "Set Mac Studio as Hub?")
        XCTAssertFalse(prompt.alertMessage.contains("Laptops sleep"))
        let laptopOnly = FleetModel.offlineHubStandby(machines: Array(machines.prefix(2)), hubEnvironmentId: "hub")
        XCTAssertTrue(FleetHubPrompt(hub: laptopOnly!.hub, standby: laptopOnly!.standby).alertMessage.contains("Laptops sleep when closed."))
        XCTAssertNil(FleetModel.offlineHubStandby(machines: [machine("hub", .online)] + machines.dropFirst(), hubEnvironmentId: "hub"))
    }

    // fleetModel.ts:572-608,738-768 and steadyShells.ts:213-224.
    @MainActor
    func testPinAndSelectionPersistAcrossRelaunch() throws {
        let suite = "goat.fleet.tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = FleetUIStore(defaults: defaults)
        store.togglePin("studio")
        store.select("air")
        XCTAssertNotNil(defaults.string(forKey: "goat.fleet.ui.v1"))
        let relaunched = FleetUIStore(defaults: defaults)
        XCTAssertEqual(relaunched.pinnedIds, ["studio"])
        XCTAssertEqual(relaunched.selectedEnvironmentId, "air")
        XCTAssertEqual(relaunched.recentIds, ["air"])
        relaunched.togglePin("studio")
        XCTAssertEqual(FleetUIStore(defaults: defaults).pinnedIds, [])
    }

    func testSelectMovesToRecentFrontCapsFiveAndAllMachinesKeepsRecent() {
        var state = FleetUIState()
        for id in ["a", "b", "c", "d", "e", "f"] { state = state.selecting(id) }
        XCTAssertEqual(state.recentIds, ["f", "e", "d", "c", "b"])
        state = state.selecting("c")
        XCTAssertEqual(state.recentIds, ["c", "f", "e", "d", "b"])
        state = state.selecting(nil)
        XCTAssertNil(state.selectedEnvironmentId)
        XCTAssertEqual(state.recentIds, ["c", "f", "e", "d", "b"])
    }

    func testPinPrependsAndCapsFive() {
        var state = FleetUIState()
        for id in ["a", "b", "c", "d", "e", "f"] { state = state.togglingPin(id) }
        XCTAssertEqual(state.pinnedIds, ["f", "e", "d", "c", "b"])
    }

    @MainActor
    func testCorruptOrDirtyRecordIsSanitized() throws {
        let suite = "goat.fleet.tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set("{not json", forKey: "goat.fleet.ui.v1")
        XCTAssertEqual(FleetUIStore(defaults: defaults).state, .empty)
        defaults.set(#"{"selectedEnvironmentId":"","pinnedIds":["a","a","",7,"b"],"recentIds":"x"}"#, forKey: "goat.fleet.ui.v1")
        let store = FleetUIStore(defaults: defaults)
        XCTAssertNil(store.selectedEnvironmentId)
        XCTAssertEqual(store.pinnedIds, ["a", "b"])
        XCTAssertEqual(store.recentIds, [])
    }

    // Threads/Inbox/Bots set the shared selection, All machines included; Library keeps its pick
    // (ThreadListFilters.tsx:466-468, InboxTabScreen.tsx:1607, LibraryTabScreen.tsx:191-202,714-716).
    @MainActor
    func testSheetPickSetsSharedSelectionExceptLibrary() throws {
        let suite = "goat.fleet.tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = FleetUIStore(defaults: defaults)

        XCTAssertEqual(store.recordPick("studio", from: .threads), .shared("studio"))
        XCTAssertEqual(store.selectedEnvironmentId, "studio")
        XCTAssertEqual(store.recordPick(nil, from: .threads), .allMachines)
        XCTAssertNil(store.selectedEnvironmentId)
        XCTAssertEqual(store.recentIds, ["studio"])
        XCTAssertNil(FleetUIStore(defaults: defaults).selectedEnvironmentId, "All machines persists across relaunch")

        XCTAssertEqual(store.recordPick("nas", from: .library), .libraryOnly("nas"))
        XCTAssertNil(store.selectedEnvironmentId, "a Library pick never changes the shared selection")
        XCTAssertEqual(store.recentIds, ["nas", "studio"])
        XCTAssertEqual(store.recordPick(nil, from: .library), .ignored)
        XCTAssertEqual(store.recordPick("mbp", from: .inbox), .shared("mbp"))
    }

    // Pill rules (BotsTabScreen.tsx:768-771, InboxTabScreen.tsx:914-917, ThreadListFilters.tsx:368, LibraryTabScreen.tsx:274-279,424-428).
    func testMachinePillActions() {
        XCTAssertEqual(MachinePillSurface.bots.action(machineCount: 0), .pairMachine)
        XCTAssertEqual(MachinePillSurface.bots.action(machineCount: 2), .openMachines)
        XCTAssertEqual(MachinePillSurface.inbox.action(machineCount: 0), .pairMachine)
        XCTAssertEqual(MachinePillSurface.threads.action(machineCount: 0), .openMachines)
        XCTAssertEqual(MachinePillSurface.library.action(machineCount: 1, chosenMachineLabel: "Mac Studio"), .staticChip)
        XCTAssertEqual(MachinePillSurface.library.action(machineCount: 3, chosenMachineLabel: "Mac Studio"), .openMachines)
        XCTAssertEqual(MachinePillSurface.library.action(machineCount: 0), .pairMachine)
        XCTAssertFalse(MachinePillSurface.library.allowsAllMachines)
        XCTAssertTrue(MachinePillSurface.threads.allowsAllMachines)
    }

    // use-remote-environment-registry.ts:205-239 and hub-dependents.ts.
    func testRemovalConfirmationCopy() {
        let plain = MachineRemovalConfirmation(environmentId: "studio", label: "Mac Studio")
        XCTAssertEqual(MachineRemovalConfirmation.title, "Remove from this device?")
        XCTAssertEqual(plain.message, "Forget Mac Studio and its cached threads on this device. Switch it off instead to keep it saved.")
        let hub = MachineRemovalConfirmation(environmentId: "hub", label: "Hub", isRelayManaged: true, dependentLabels: ["A", "B", "C"])
        XCTAssertTrue(hub.message.contains("A, B and C are reached only through Hub, so they go too, with their drafts and unsent messages."))
        XCTAssertTrue(hub.message.hasSuffix("Deregister it under GOAT Account → GOAT Connect to free it."))
    }

    func testNativeStatusMapping() {
        let threads = [
            ThreadSummary.fixture(id: "t1", machineID: "m", runState: .running),
            ThreadSummary.fixture(id: "t2", machineID: "m", runState: .needsApproval),
            ThreadSummary.fixture(id: "t3", machineID: "other", runState: .running),
        ]
        let degraded = FleetMachineSummary.fleet(from: MachineSummary(id: "m", name: "M", transportLabel: "Pen Relay", status: .degraded, activeThreadCount: 2), threads: threads)
        XCTAssertEqual(degraded.status, .online)
        XCTAssertEqual(degraded.runningCount, 1)
        XCTAssertEqual(degraded.waitingCount, 1)
        let expired = FleetMachineSummary.fleet(from: MachineSummary(id: "m", name: "M", transportLabel: "LAN", status: .authExpired, activeThreadCount: 0), threads: [])
        XCTAssertEqual(expired.status, .error)
    }

    /// RN `computeFleetActivityCounts` (`fleetModel.ts:404-436`): archived threads are left out
    /// (`fleetModel.ts:418`), a pending approval or question is waiting (`isFleetThreadWaiting`, `fleetModel.ts:370-379`),
    /// and a thread whose runtime is live is running (`isThreadWorking`, `fleetModel.ts:381-397`,
    /// `threadInbox.ts:21-35`). The list status `waiting` is a live run waiting on a child, a held start or an idle
    /// runtime (`threadListPriority.ts:47-58`), which RN counts as running. A guest message (`request`,
    /// `threadListPriority.ts:44-46`) is neither waiting nor proof of a live run.
    func testLoadedThreadCountsFollowRNPerStatusAndSkipArchived() {
        var threads = ThreadListStatus.allCases.map { status in
            ThreadSummary.fixture(id: status.rawValue, machineID: "m", status: status)
        }
        threads.append(ThreadSummary.fixture(id: "archived-approval", machineID: "m", status: .approval, isArchived: true))
        threads.append(ThreadSummary.fixture(id: "archived-working", machineID: "m", status: .working, isArchived: true))
        threads.append(ThreadSummary.fixture(id: "elsewhere", machineID: "other", status: .approval))

        let row = FleetMachineSummary.fleet(
            from: MachineSummary(id: "m", name: "M", transportLabel: "LAN", status: .online, activeThreadCount: threads.count),
            threads: threads
        )

        XCTAssertEqual(row.waitingCount, 2, "approval and input wait on you; request, archived and other machines do not")
        XCTAssertEqual(row.runningCount, 2, "working and waiting are live runs; archived threads do not count")
        for status in ThreadListStatus.allCases {
            let one = FleetLoadedThreadCounts(threads: [ThreadSummary.fixture(id: "t", machineID: "m", status: status)], machineID: "m")
            let expected: (waiting: Int, running: Int) = switch status {
            case .approval, .input: (1, 0)
            case .working, .waiting: (0, 1)
            case .request, .failed, .limited, .ready: (0, 0)
            }
            XCTAssertEqual(one.waiting, expected.waiting, "waiting for \(status)")
            XCTAssertEqual(one.running, expected.running, "running for \(status)")
        }
    }
}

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
