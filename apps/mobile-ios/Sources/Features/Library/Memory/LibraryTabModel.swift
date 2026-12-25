import Foundation
import Observation

/// Where Library keeps its last browsable machine (RN hot-shell key `goat.library.machine.v1`,
/// `LibraryTabScreen.tsx:63,139-145,191-202`).
public protocol LibraryMachineStore: AnyObject, Sendable {
    func lastMachineID() -> String?
    func setLastMachineID(_ id: String)
}

public final class UserDefaultsLibraryMachineStore: LibraryMachineStore, @unchecked Sendable {
    public static let key = "goat.library.machine.v1"
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func lastMachineID() -> String? { defaults.string(forKey: Self.key) }
    public func setLastMachineID(_ id: String) { defaults.set(id, forKey: Self.key) }
}

/// The machine control on the path row (RN `LibraryTabScreen.tsx:274-279,424-447`).
public enum LibraryMachineChip: Equatable, Sendable {
    /// One machine (or none to choose from): a chip that does not press.
    case label(String)
    /// Several machines: opens the Machines sheet.
    case opensMachines(String)
    /// No machine: "Pair machine", opens Add Environment.
    case addEnvironment
}

/// What the Memory segment shows (RN `LibraryTabScreen.tsx:451-455,636-698`).
public enum LibraryMemoryRoute: Equatable, Sendable {
    case pairMachine
    /// `HostMemoryBrowser`; `connected` is the machine link and the capabilities both being in.
    case browser(connected: Bool, supported: Bool)
    /// Capabilities are in and the host does not offer memory browsing.
    case denied
}

/// Library tab state that RN keeps in `LibraryTabScreen`: search, the Library-only machine choice,
/// the machine's projects and phone capabilities.
@Observable
@MainActor
public final class LibraryTabModel {
    public var isSearchOpen = false
    public var searchQuery = ""
    public private(set) var lastMachineID: String?
    /// Projects of `projectsMachineID` only, so another machine's list never shows.
    public private(set) var projects: [LibraryProject] = []
    public private(set) var projectsMachineID: String?
    /// nil while not loaded (no session yet), as RN `Goat2PhoneCapabilitiesState.loaded == false`.
    public private(set) var capabilities: [String]?
    public private(set) var capabilitiesMachineID: String?
    private var memoryRoots: [String: String] = [:]
    private var localChoice: (sharedID: String?, revision: UInt64, machineID: String)?
    private let store: any LibraryMachineStore
    private var projectGeneration: UInt64 = 0
    private var capabilityGeneration: UInt64 = 0

    public init(store: any LibraryMachineStore = UserDefaultsLibraryMachineStore()) {
        self.store = store
        self.lastMachineID = store.lastMachineID()
    }

    // MARK: - Search

    /// Closing the search clears the query (`LibraryTabScreen.tsx:282-287`).
    public func toggleSearch() {
        if isSearchOpen { searchQuery = "" }
        isSearchOpen.toggle()
    }

    public nonisolated static func searchPlaceholder(for segment: LibrarySegment) -> String {
        switch segment {
        case .memory: return GoatL10n.sourceText("Filter memory files")
        case .artifacts: return GoatL10n.sourceText("Filter artifacts by title")
        case .files: return GoatL10n.sourceText("Filter projects by name or path")
        }
    }

    public nonisolated static func searchAccessibilityLabel(for segment: LibrarySegment) -> String {
        switch segment {
        case .memory: return GoatL10n.sourceText("Search memory")
        case .artifacts: return GoatL10n.sourceText("Search artifacts")
        case .files: return GoatL10n.sourceText("Search projects")
        }
    }

    // MARK: - Machine

    /// Online machines first, then connecting, then offline, broken by name and id (`LibraryTabScreen.tsx:162-169`).
    public nonisolated static func orderedMachines(_ machines: [MachineSummary]) -> [MachineSummary] {
        machines.sorted { lhs, rhs in
            let lhsRank = availabilityRank(lhs), rhsRank = availabilityRank(rhs)
            if lhsRank != rhsRank { return lhsRank < rhsRank }
            let byName = lhs.name.localizedCompare(rhs.name)
            if byName != .orderedSame { return byName == .orderedAscending }
            return lhs.id < rhs.id
        }
    }

    private nonisolated static func availabilityRank(_ machine: MachineSummary) -> Int {
        if isConnected(machine) { return 0 }
        if isConnecting(machine) { return 1 }
        return 2
    }

    public nonisolated static func isRemoteMachineID(_ id: String) -> Bool {
        let lower = id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return lower.hasPrefix("remote:") || lower.hasPrefix("goat2-remote:")
    }

    /// Returns the best connected online fallback machine when `current` is nil, offline, or a remote peer.
    public func onlineFallbackMachine(
        in machines: [MachineSummary],
        current: MachineSummary?,
        threads: [ThreadSummary] = []
    ) -> MachineSummary? {
        if let current, Self.isConnected(current), !Self.isRemoteMachineID(current.id) {
            return current
        }
        let connected = machines.filter { Self.isConnected($0) && !Self.isRemoteMachineID($0.id) }
        guard !connected.isEmpty else { return current }
        return Self.firstInFleetOrder(connected, threads: threads)
            ?? Self.orderedMachines(connected).first
    }

    public nonisolated static func isConnected(_ machine: MachineSummary) -> Bool {
        machine.status == .online || machine.status == .degraded
    }

    public nonisolated static func isConnecting(_ machine: MachineSummary) -> Bool {
        machine.status == .connecting
    }

    /// RN resolution (`LibraryTabScreen.tsx:154-185`): a Library pick made under the current shared
    /// selection, else the shared selection, else the last Library machine (only while still connected,
    /// or when no machine is connected), else the primary/connected online machine, else the first ordered one.
    /// `revision` is the shared selection's revision (RN selectionRevision): a pick made under an earlier one is gone.
    public func activeMachine(
        in machines: [MachineSummary],
        sharedID: String?,
        revision: UInt64 = 0,
        threads: [ThreadSummary] = [],
        preferredMachineID: String? = nil
    ) -> MachineSummary? {
        let local = localChoice.flatMap { $0.sharedID == sharedID && $0.revision == revision ? $0.machineID : nil }
        let candidate = local ?? sharedID
        if let explicit = machines.first(where: { $0.id == candidate }) {
            return explicit
        }
        let connected = machines.filter { Self.isConnected($0) && !Self.isRemoteMachineID($0.id) }
        if let lastMachineID, !Self.isRemoteMachineID(lastMachineID),
           let remembered = machines.first(where: { $0.id == lastMachineID }),
           Self.isConnected(remembered) || connected.isEmpty {
            return remembered
        }
        if let preferredMachineID,
           let preferred = connected.first(where: { $0.id == preferredMachineID }) {
            return preferred
        }
        if !connected.isEmpty {
            return Self.firstInFleetOrder(connected, threads: threads)
                ?? Self.orderedMachines(connected).first
        }
        return Self.firstInFleetOrder(machines, threads: threads)
    }

    /// RN takes the first of the same ordered list the Machines sheet shows (LibraryTabScreen.tsx:162-182).
    nonisolated static func firstInFleetOrder(_ machines: [MachineSummary], threads: [ThreadSummary]) -> MachineSummary? {
        let first = FleetModel.libraryOrder(FleetMachineSummary.fleet(from: machines, threads: threads)).first
        return machines.first(where: { $0.id == first?.environmentId })
    }

    /// A pick in Library's Machines sheet stays Library's own and becomes its last browsable machine.
    /// Remote peer picks never overwrite the remembered browsable host (RN `LibraryTabScreen.tsx:194-195`).
    public func chooseMachine(_ id: String, sharedID: String?, revision: UInt64 = 0) {
        localChoice = (sharedID, revision, id)
        guard !Self.isRemoteMachineID(id) else { return }
        lastMachineID = id
        store.setLastMachineID(id)
    }

    public nonisolated static func machineChip(machineCount: Int, chosenLabel: String?) -> LibraryMachineChip {
        if machineCount <= 1, let chosenLabel { return .label(chosenLabel) }
        if let chosenLabel { return .opensMachines(chosenLabel) }
        return .addEnvironment
    }

    /// Keeps the memory folder a computer reported, so its path stays right while that computer is away.
    public func noteMemoryRoot(_ path: String?, machineID: String) {
        guard let path, memoryRoots[machineID] != path else { return }
        memoryRoots[machineID] = path
    }

    func memoryRoot(of machine: MachineSummary?) -> String? { machine.flatMap { memoryRoots[$0.id] } }

    /// RN path label (`LibraryTabScreen.tsx:258-272`).
    public func pathLabel(
        segment: LibrarySegment,
        machine: MachineSummary?,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        let machineLabel = machine?.name ?? GoatL10n.sourceText("No machine", locale: locale)
        switch segment {
        case .memory: return "\(memoryRoot(of: machine) ?? HostMemoryCopy.defaultRoot) · \(machineLabel)"
        case .artifacts:
            let artifacts = MobileFeatureL10n.string(.libraryArtifacts, locale: locale)
            return "\(artifacts) · \(machineLabel)"
        case .files:
            guard let first = machineProjects(machine).first else {
                // An offline machine has not said which folders it has.
                if let machine, !Self.isConnected(machine) { return machineLabel }
                return "\(GoatL10n.sourceText("No workspace", locale: locale)) · \(machineLabel)"
            }
            let root = first.workspaceRoot
            return "\(root) · \(machineLabel)"
        }
    }

    // MARK: - Projects

    public func machineProjects(_ machine: MachineSummary?) -> [LibraryProject] {
        guard let machine, projectsMachineID == machine.id else { return [] }
        return projects
    }

    /// True while a machine's projects have not answered yet; RN shows transition rows then
    /// (`LibraryTabScreen.tsx:186-188,486`) instead of an empty state.
    public func isSwitchingProjects(to machine: MachineSummary?) -> Bool {
        guard let machine else { return false }
        return projectsMachineID != machine.id
    }

    /// Projects whose title or workspace root holds the query (`LibraryTabScreen.tsx:222-230`).
    public func filteredProjects(_ machine: MachineSummary?) -> [LibraryProject] {
        let all = machineProjects(machine)
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !query.isEmpty else { return all }
        return all.filter { $0.title.lowercased().contains(query) || $0.workspaceRoot.lowercased().contains(query) }
    }

    /// RN pushes ProjectFiles with the project's machine and id (LibraryTabScreen.tsx:559-566).
    public nonisolated static func projectFilesRoute(_ project: LibraryProject) -> GoatRoute {
        // RN pushes ProjectFiles with the project folder and title (LibraryTabScreen.tsx:560-565).
        .projectFiles(environmentId: project.machineID, projectId: project.id, cwd: project.workspaceRoot, projectName: project.title)
    }

    public nonisolated static func threadCountLabel(_ count: Int) -> String {
        "\(count) \(count == 1 ? "thread" : "threads")"
    }

    /// Loads one machine's projects. Only the newest load may write: an older load that finishes late,
    /// or one whose task was cancelled, never replaces or resets a newer result.
    public func loadProjects(machineID: String, client: any GoatLibraryClientProtocol) async {
        projectGeneration &+= 1
        let generation = projectGeneration
        let loaded = await client.loadLibraryProjects(machineID: machineID)
        guard generation == projectGeneration, !Task.isCancelled else { return }
        projects = loaded.filter { $0.machineID == machineID }
        projectsMachineID = machineID
    }

    // MARK: - Capabilities and memory

    /// Reads the host's phone capabilities while connected; disconnected means not loaded. A failed read
    /// counts as a host that advertises nothing, as RN catches it to `[]` (`goat2PhoneCapabilities.ts:65-70`).
    public func loadCapabilities(machineID: String, connected: Bool, client: any GoatLibraryClientProtocol) async {
        capabilityGeneration &+= 1
        let generation = capabilityGeneration
        capabilities = nil
        capabilitiesMachineID = machineID
        guard connected else { return }
        let loaded: [String]?
        do {
            loaded = try await client.loadPhoneCapabilities(machineID: machineID)
        } catch {
            loaded = []
        }
        guard generation == capabilityGeneration, !Task.isCancelled else { return }
        capabilities = loaded
    }

    public func memoryRoute(machine: MachineSummary?) -> LibraryMemoryRoute {
        guard let machine else { return .pairMachine }
        let connected = Self.isConnected(machine)
        let caps = capabilitiesMachineID == machine.id ? capabilities : nil
        let loaded = caps != nil
        let supported = caps?.contains(goat2PhoneCapabilityHostMemory) ?? false
        if !connected || !loaded || supported {
            return .browser(connected: connected && loaded, supported: supported)
        }
        return .denied
    }
}
