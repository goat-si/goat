import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class InMemoryLibraryMachineStore: LibraryMachineStore, @unchecked Sendable {
    private var stored: String?
    init(_ initial: String? = nil) { stored = initial }
    func lastMachineID() -> String? { stored }
    func setLastMachineID(_ id: String) { stored = id }
}

/// Library client whose project loads wait until the test releases them, in any order.
actor GatedLibraryClient: GoatLibraryClientProtocol {
    private var waiting: [CheckedContinuation<[LibraryProject], Never>] = []
    var capabilities: [String]? = []
    var capabilitiesError: (any Error)?

    func requestCount() -> Int { waiting.count }

    func release(_ index: Int, with projects: [LibraryProject], file: StaticString = #filePath, line: UInt = #line) {
        guard waiting.indices.contains(index) else {
            XCTFail("Project load \(index) was never requested (\(waiting.count) arrived)", file: file, line: line)
            return
        }
        waiting[index].resume(returning: projects)
    }

    func setCapabilitiesError(_ error: any Error) { capabilitiesError = error }

    nonisolated func loadLibraryProjects(machineID: String) async -> [LibraryProject] {
        await withCheckedContinuation { continuation in
            Task { await self.enqueue(continuation) }
        }
    }

    private func enqueue(_ continuation: CheckedContinuation<[LibraryProject], Never>) {
        waiting.append(continuation)
    }

    func loadPhoneCapabilities(machineID: String) async throws -> [String]? {
        if let capabilitiesError { throw capabilitiesError }
        return capabilities
    }

    func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot { .unavailable }

    func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        throw HostMemoryLocalError.readUnavailable
    }

    /// Waits by wall time for the model's project loads to reach the client; fails the test with XCTFail on timeout.
    @discardableResult
    func waitForRequests(_ count: Int, file: StaticString = #filePath, line: UInt = #line) async -> Bool {
        await waitUntilPolled("\(count) project load request(s)", file: file, line: line) { self.waiting.count >= count }
    }
}

func libraryMachine(_ id: String, status: MachineConnectionStatus = .online) -> MachineSummary {
    MachineSummary(id: id, name: id, transportLabel: "Direct LAN", status: status, activeThreadCount: 0)
}

@MainActor
final class LibraryTabModelTests: XCTestCase {
    func testLibraryOpensOnMemoryLikeRN() {
        // RN LibraryTabScreen.tsx:132 starts on "memory"; the old native default was Files.
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        XCTAssertEqual(workspace.librarySegment, .memory)
    }

    func testSearchCopyFollowsTheSegment() {
        XCTAssertEqual(LibraryTabModel.searchPlaceholder(for: .memory), "Filter memory files")
        XCTAssertEqual(LibraryTabModel.searchPlaceholder(for: .artifacts), "Filter artifacts by title")
        XCTAssertEqual(LibraryTabModel.searchPlaceholder(for: .files), "Filter projects by name or path")
        XCTAssertEqual(LibraryTabModel.searchAccessibilityLabel(for: .memory), "Search memory")
        XCTAssertEqual(LibraryTabModel.searchAccessibilityLabel(for: .artifacts), "Search artifacts")
        XCTAssertEqual(LibraryTabModel.searchAccessibilityLabel(for: .files), "Search projects")
    }

    func testClosingSearchClearsTheQuery() {
        let model = LibraryTabModel(store: InMemoryLibraryMachineStore())
        model.toggleSearch()
        model.searchQuery = "goat"
        model.toggleSearch()
        XCTAssertFalse(model.isSearchOpen)
        XCTAssertEqual(model.searchQuery, "")
    }

    func testFilesFilterMatchesProjectNameOrWorkspaceRoot() async {
        let model = LibraryTabModel(store: InMemoryLibraryMachineStore())
        let mac = libraryMachine("mac-studio")
        await model.loadProjects(machineID: mac.id, client: PreviewLibraryClient())
        XCTAssertEqual(model.filteredProjects(mac).map(\.title), ["goat2", "pen-node", "design-system"])
        model.searchQuery = "PEN"
        XCTAssertEqual(model.filteredProjects(mac).map(\.title), ["pen-node"])
        model.searchQuery = "developer/design"
        XCTAssertEqual(model.filteredProjects(mac).map(\.title), ["design-system"])
        model.searchQuery = "nothing"
        XCTAssertEqual(model.filteredProjects(mac), [])
        XCTAssertEqual(model.machineProjects(mac).count, 3, "No matching folders needs the unfiltered list")
        XCTAssertEqual(model.filteredProjects(libraryMachine("other")), [], "Another machine never shows these projects")
        XCTAssertEqual(LibraryTabModel.threadCountLabel(1), "1 thread")
        XCTAssertEqual(LibraryTabModel.threadCountLabel(4), "4 threads")
    }

    func testPathLabelPerSegment() async {
        let model = LibraryTabModel(store: InMemoryLibraryMachineStore())
        let mac = libraryMachine("mac-studio")
        XCTAssertEqual(model.pathLabel(segment: .files, machine: mac), "No workspace · mac-studio")
        let away = libraryMachine("mac-studio", status: .offline)
        XCTAssertEqual(model.pathLabel(segment: .files, machine: away), "mac-studio", "An offline machine has not said that it has no folders")
        await model.loadProjects(machineID: mac.id, client: PreviewLibraryClient())
        XCTAssertEqual(model.pathLabel(segment: .files, machine: mac), "~/Developer/goat2 · mac-studio")
        XCTAssertEqual(model.pathLabel(segment: .memory, machine: mac), "~/.goat2/memory · mac-studio")
        XCTAssertEqual(model.pathLabel(segment: .artifacts, machine: nil), "Artifacts · No machine")
    }

    func testMachineChipForZeroOneAndSeveralMachines() {
        XCTAssertEqual(LibraryTabModel.machineChip(machineCount: 0, chosenLabel: nil), .addEnvironment)
        XCTAssertEqual(LibraryTabModel.machineChip(machineCount: 1, chosenLabel: "mac-studio"), .label("mac-studio"))
        XCTAssertEqual(LibraryTabModel.machineChip(machineCount: 3, chosenLabel: "mac-studio"), .opensMachines("mac-studio"))
    }

    func testLibraryPickStaysLocalUntilTheSharedSelectionChangesAndIsRemembered() {
        let store = InMemoryLibraryMachineStore()
        let model = LibraryTabModel(store: store)
        let machines = [libraryMachine("a"), libraryMachine("b"), libraryMachine("c", status: .offline)]
        XCTAssertEqual(model.activeMachine(in: machines, sharedID: "a")?.id, "a")
        model.chooseMachine("b", sharedID: "a")
        XCTAssertEqual(model.activeMachine(in: machines, sharedID: "a")?.id, "b")
        XCTAssertEqual(store.lastMachineID(), "b")
        XCTAssertEqual(model.activeMachine(in: machines, sharedID: "c")?.id, "c", "A new shared selection wins")
        let relaunched = LibraryTabModel(store: store)
        XCTAssertEqual(relaunched.activeMachine(in: machines, sharedID: nil)?.id, "b", "The last Library machine survives a relaunch")
        let fresh = LibraryTabModel(store: InMemoryLibraryMachineStore())
        XCTAssertEqual(fresh.activeMachine(in: [libraryMachine("z", status: .offline), libraryMachine("y")], sharedID: nil)?.id, "y", "Online machines come first")
    }

    func testNewerProjectLoadWinsOverACancelledOlderLoad() async {
        let client = GatedLibraryClient()
        let model = LibraryTabModel(store: InMemoryLibraryMachineStore())
        let older = Task { await model.loadProjects(machineID: "a", client: client) }
        guard await client.waitForRequests(1) else { return }
        let newer = Task { await model.loadProjects(machineID: "b", client: client) }
        guard await client.waitForRequests(2) else { return }
        let projectB = LibraryProject(id: "pb", machineID: "b", title: "B", workspaceRoot: "/b", activeThreadCount: 0)
        await client.release(1, with: [projectB])
        await newer.value
        older.cancel()
        let projectA = LibraryProject(id: "pa", machineID: "a", title: "A", workspaceRoot: "/a", activeThreadCount: 0)
        await client.release(0, with: [projectA])
        await older.value
        XCTAssertEqual(model.projectsMachineID, "b")
        XCTAssertEqual(model.projects, [projectB])
    }

    func testACancelledLoadNeverResetsTheShownProjects() async {
        let client = GatedLibraryClient()
        let model = LibraryTabModel(store: InMemoryLibraryMachineStore())
        let first = Task { await model.loadProjects(machineID: "a", client: client) }
        guard await client.waitForRequests(1) else { return }
        let projectA = LibraryProject(id: "pa", machineID: "a", title: "A", workspaceRoot: "/a", activeThreadCount: 2)
        await client.release(0, with: [projectA])
        await first.value
        let second = Task { await model.loadProjects(machineID: "a", client: client) }
        guard await client.waitForRequests(2) else { return }
        second.cancel()
        await client.release(1, with: [])
        await second.value
        XCTAssertEqual(model.projects, [projectA])
    }

    func testMemoryRouteDeniedOnlyWhenCapabilitiesAreKnownOff() async {
        let model = LibraryTabModel(store: InMemoryLibraryMachineStore())
        let online = libraryMachine("a")
        XCTAssertEqual(model.memoryRoute(machine: nil), .pairMachine)
        XCTAssertEqual(model.memoryRoute(machine: online), .browser(connected: false, supported: false), "Not loaded yet: the connect card")

        let client = GatedLibraryClient()
        await model.loadCapabilities(machineID: online.id, connected: true, client: client)
        XCTAssertEqual(model.memoryRoute(machine: online), .denied, "A host that advertises nothing")

        await model.loadCapabilities(machineID: online.id, connected: true, client: PreviewLibraryClient())
        XCTAssertEqual(model.memoryRoute(machine: libraryMachine("a")), .denied)
        await model.loadCapabilities(machineID: "mac-studio", connected: true, client: PreviewLibraryClient())
        XCTAssertEqual(model.memoryRoute(machine: libraryMachine("mac-studio")), .browser(connected: true, supported: true))

        let offline = libraryMachine("mac-studio", status: .offline)
        await model.loadCapabilities(machineID: offline.id, connected: false, client: PreviewLibraryClient())
        XCTAssertEqual(model.memoryRoute(machine: offline), .browser(connected: false, supported: false))

        await client.setCapabilitiesError(GoatCoreError.rpcFailure(message: "boom"))
        await model.loadCapabilities(machineID: online.id, connected: true, client: client)
        XCTAssertEqual(model.memoryRoute(machine: online), .denied, "RN catches a failed read to an empty list")
    }

    func testUnattachedClientShowsRNUnavailableStates() async throws {
        let workspaceClient = UnconfiguredGoatCoreClient()
        let library = GoatLibraryClientResolver.resolve(workspaceClient)
        XCTAssertTrue(library is UnattachedLibraryClient)
        let capabilities = try await library.loadPhoneCapabilities(machineID: "a")
        XCTAssertEqual(capabilities, [])
        let memory = HostMemoryBrowserModel(client: library, machineID: "a", machineLabel: "a")
        await memory.connectionChanged(connected: true, supported: true)
        XCTAssertEqual(memory.listState, .ready(available: false, status: nil, files: []), "RN unavailable card with Retry")
        XCTAssertTrue(GoatLibraryClientResolver.resolve(PreviewGoatCoreClient()) is PreviewGoatCoreClient)
        XCTAssertTrue(GoatLibraryClientResolver.resolveArtifacts(workspaceClient) is UnattachedArtifactsClient)
    }
}
