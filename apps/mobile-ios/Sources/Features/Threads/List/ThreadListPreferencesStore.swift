import Foundation
import Observation

/// RN `ThreadListFilters` (`persistence/mobile-preferences`): the machine and project the list was filtered to.
public struct ThreadListFilters: Codable, Equatable, Sendable {
    public var environmentId: String?
    public var projectKey: String?

    public init(environmentId: String? = nil, projectKey: String? = nil) {
        self.environmentId = environmentId
        self.projectKey = projectKey
    }
}

/// The RN mobile preference fields the Threads tab reads and writes, under RN's own names.
public struct ThreadListPreferences: Codable, Equatable, Sendable {
    public var threadListFilters: ThreadListFilters?
    public var threadListSnoozedShelfExpanded: Bool?
    public var threadListSettledShelfExpanded: Bool?
    public var threadListWorkingShelfExpanded: Bool?
    /// Nil is Last activity.
    public var threadListSort: ThreadListSort?
    /// The list by project, and the projects that are closed in it. Nil until one was.
    public var threadListByProject: Bool?
    public var threadListClosedProjects: Set<String>?
    /// Settings › Thread behavior owns this toggle; the list only reads it (default on).
    public var workingShelfEnabled: Bool?
    public init() {}
}

/// Persists the list filters (`home-list-options.ts:58-71`) and shelf expansion
/// (`use-thread-list-v2-shelf-preferences.ts:6-55`) across tab switches and relaunch.
@MainActor
@Observable
public final class ThreadListPreferencesStore {
    public static let storageKey = "goat.mobile.preferences.threadList"

    @ObservationIgnored private let defaults: UserDefaults
    public private(set) var preferences: ThreadListPreferences

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        if let data = defaults.data(forKey: Self.storageKey),
           let decoded = try? JSONDecoder().decode(ThreadListPreferences.self, from: data) {
            preferences = decoded
        } else {
            preferences = ThreadListPreferences()
        }
    }

    public var shelves: ThreadListShelfPreferences {
        var shelves = ThreadListShelfPreferences(
            workingShelfEnabled: preferences.workingShelfEnabled != false,
            workingShelfExpanded: preferences.threadListWorkingShelfExpanded == true,
            snoozedShelfExpanded: preferences.threadListSnoozedShelfExpanded == true,
            settledShelfExpanded: preferences.threadListSettledShelfExpanded == true
        )
        shelves.sort = sort
        return shelves
    }

    public var environmentId: String? {
        get { preferences.threadListFilters?.environmentId }
        set { updateFilters { $0.environmentId = newValue } }
    }

    public var projectKey: String? {
        get { preferences.threadListFilters?.projectKey }
        set { updateFilters { $0.projectKey = newValue } }
    }

    public var sort: ThreadListSort {
        get { preferences.threadListSort ?? .lastActivity }
        set {
            guard newValue != sort else { return }
            preferences.threadListSort = newValue
            save()
        }
    }

    var byProject: Bool {
        get { preferences.threadListByProject == true }
        set {
            guard newValue != byProject else { return }
            preferences.threadListByProject = newValue
            save()
        }
    }

    var closedProjects: Set<String>? {
        get { preferences.threadListClosedProjects }
        set {
            guard newValue != closedProjects else { return }
            preferences.threadListClosedProjects = newValue
            save()
        }
    }

    public func toggle(_ shelf: ThreadListShelf) {
        switch shelf {
        case .working:
            preferences.threadListWorkingShelfExpanded = preferences.threadListWorkingShelfExpanded != true
        case .snoozed:
            preferences.threadListSnoozedShelfExpanded = preferences.threadListSnoozedShelfExpanded != true
        case .settled:
            preferences.threadListSettledShelfExpanded = preferences.threadListSettledShelfExpanded != true
        }
        save()
    }

    private func updateFilters(_ change: (inout ThreadListFilters) -> Void) {
        var filters = preferences.threadListFilters ?? ThreadListFilters()
        change(&filters)
        guard filters != preferences.threadListFilters else { return }
        preferences.threadListFilters = filters
        save()
    }

    private func save() {
        guard let data = try? JSONEncoder().encode(preferences) else { return }
        defaults.set(data, forKey: Self.storageKey)
    }
}

/// RN `threadsTabFilter.ts`: All or Terminals, kept for the app session only (never written to disk).
/// The shell reads it to label the dock pill New terminal (U1-11).
@MainActor
@Observable
public final class ThreadsTabFilterStore {
    public enum Selection: Sendable, Equatable {
        case all
        case terminals
    }

    public static let shared = ThreadsTabFilterStore()

    public var selection: Selection = .all

    public init() {}

    public var showsTerminals: Bool { selection == .terminals }
}
