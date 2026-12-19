import Foundation
import Observation

/// Pinned, recent and selected machines, persisted under `goat.fleet.ui.v1` (RN fleetModel.ts:572-608).
public struct FleetUIState: Sendable, Equatable, Codable {
    /// `nil` is "All machines".
    public var selectedEnvironmentId: String?
    public var pinnedIds: [String]
    public var recentIds: [String]

    public init(selectedEnvironmentId: String? = nil, pinnedIds: [String] = [], recentIds: [String] = []) {
        self.selectedEnvironmentId = selectedEnvironmentId
        self.pinnedIds = pinnedIds
        self.recentIds = recentIds
    }

    public static let empty = FleetUIState()

    /// Same rules as RN `sanitizeEnvironmentIdList`: drop empty and repeated ids, keep the first `max`.
    static func sanitized(_ ids: [String], max: Int) -> [String] {
        var seen = Set<String>()
        var result: [String] = []
        for id in ids where !id.isEmpty && !seen.contains(id) {
            seen.insert(id)
            result.append(id)
            if result.count >= max { break }
        }
        return result
    }

    /// Selecting a machine moves it to the front of Recent (cap 5); All machines leaves Recent alone
    /// (fleetModel.ts:738-768).
    public func selecting(_ environmentId: String?) -> FleetUIState {
        var next = self
        next.selectedEnvironmentId = environmentId
        if let environmentId {
            next.recentIds = Array(([environmentId] + recentIds.filter { $0 != environmentId }).prefix(FleetModel.maxRecentMachines))
        }
        return next
    }

    /// Pin prepends, unpin removes, cap 5 (RN steadyShells.ts:213-224).
    public func togglingPin(_ environmentId: String) -> FleetUIState {
        var next = self
        if pinnedIds.contains(environmentId) {
            next.pinnedIds = pinnedIds.filter { $0 != environmentId }
        } else {
            next.pinnedIds = Array(([environmentId] + pinnedIds).prefix(FleetModel.maxPinnedMachines))
        }
        return next
    }

    /// A machine picked for one screen only (Library) joins Recent without changing the selection
    /// (fleetModel.ts:790-801).
    public func recordingRecent(_ environmentId: String) -> FleetUIState {
        var next = self
        next.recentIds = Array(([environmentId] + recentIds.filter { $0 != environmentId }).prefix(FleetModel.maxRecentMachines))
        return next
    }
}

/// Observable owner of `FleetUIState`. Reads once at init and writes on every change; a corrupt or missing
/// record starts empty (fleetModel.ts:571-608). Writes never throw into the UI.
@Observable
@MainActor
public final class FleetUIStore {
    public private(set) var state: FleetUIState
    /// +1 whenever the shared selection changes, so a Library-only pick lasts only until the next shared
    /// selection (RN fleetUi.selectionRevision, fleetModel.ts:636-644). In memory only, like RN.
    public private(set) var selectionRevision: UInt64 = 0
    @ObservationIgnored private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        self.state = FleetUIStore.read(from: defaults)
    }

    public var selectedEnvironmentId: String? { state.selectedEnvironmentId }
    public var pinnedIds: [String] { state.pinnedIds }
    public var recentIds: [String] { state.recentIds }

    public func select(_ environmentId: String?) {
        apply(state.selecting(environmentId))
    }

    public func togglePin(_ environmentId: String) {
        apply(state.togglingPin(environmentId))
    }

    public func recordRecent(_ environmentId: String) {
        apply(state.recordingRecent(environmentId))
    }

    private func apply(_ next: FleetUIState) {
        guard next != state else { return }
        if next.selectedEnvironmentId != state.selectedEnvironmentId { selectionRevision &+= 1 }
        state = next
        if let data = try? JSONEncoder().encode(next) {
            defaults.set(String(decoding: data, as: UTF8.self), forKey: FleetModel.storageKey)
        }
    }

    static func read(from defaults: UserDefaults) -> FleetUIState {
        guard let raw = defaults.string(forKey: FleetModel.storageKey),
              !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              let object = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any] else {
            return .empty
        }
        let selected = (object["selectedEnvironmentId"] as? String).flatMap { $0.isEmpty ? nil : $0 }
        return FleetUIState(
            selectedEnvironmentId: selected,
            pinnedIds: FleetUIState.sanitized((object["pinnedIds"] as? [Any] ?? []).compactMap { $0 as? String }, max: FleetModel.maxPinnedMachines),
            recentIds: FleetUIState.sanitized((object["recentIds"] as? [Any] ?? []).compactMap { $0 as? String }, max: FleetModel.maxRecentMachines)
        )
    }
}

/// What a pick in the Machines sheet did (RN callers of FleetSwitcherSheet).
public enum MachinesSheetPick: Sendable, Equatable {
    /// Bots, Inbox, Threads: the shared selection changed to this machine; the workspace focuses it.
    case shared(String)
    /// Bots, Inbox, Threads: "All machines" (InboxTabScreen.tsx:1607, ThreadListFilters.tsx:466-468).
    case allMachines
    /// Library: the pick stays Library's own and only joins Recent (LibraryTabScreen.tsx:191-202,714-716).
    case libraryOnly(String)
    /// Library ignores "All machines" (it never lists it).
    case ignored
}

extension FleetUIStore {
    /// Records a Machines sheet pick for the surface that opened the sheet.
    @discardableResult
    public func recordPick(_ environmentId: String?, from surface: MachinePillSurface) -> MachinesSheetPick {
        if surface == .library {
            guard let environmentId else { return .ignored }
            recordRecent(environmentId)
            return .libraryOnly(environmentId)
        }
        select(environmentId)
        return environmentId.map(MachinesSheetPick.shared) ?? .allMachines
    }
}

/// What Library reads as the shared selection: the Machines sheet's choice and its revision, not the
/// workspace's active machine (RN LibraryTabScreen.tsx:154-185; nil = All machines).
@MainActor
public struct LibrarySharedSelection {
    public let id: String?
    public let revision: UInt64

    public init(workspace: WorkspaceViewModel) {
        id = workspace.fleetUI.selectedEnvironmentId
        revision = workspace.fleetUI.selectionRevision
    }
}
