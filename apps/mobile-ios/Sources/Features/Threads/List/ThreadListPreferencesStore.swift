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
    /// Settings › Thread behavior owns this toggle; the list only reads it (default on).
    public var workingShelfEnabled: Bool?
    /// RN `threadListLaunchGroupsExpanded`: parent thread IDs whose child-thread fold groups are expanded.
    public var threadListLaunchGroupsExpanded: [String: Bool]?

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
        ThreadListShelfPreferences(
            workingShelfEnabled: preferences.workingShelfEnabled != false,
            workingShelfExpanded: preferences.threadListWorkingShelfExpanded == true,
            snoozedShelfExpanded: preferences.threadListSnoozedShelfExpanded == true,
            settledShelfExpanded: preferences.threadListSettledShelfExpanded == true
        )
    }

    public var environmentId: String? {
        get { preferences.threadListFilters?.environmentId }
        set { updateFilters { $0.environmentId = newValue } }
    }

    public var projectKey: String? {
        get { preferences.threadListFilters?.projectKey }
        set { updateFilters { $0.projectKey = newValue } }
    }

    /// Expanded parent-child launch groups keyed by parent thread ID (`threadListLaunchGroupsExpanded`).
    public var expandedLaunchGroups: [String: Bool] {
        preferences.threadListLaunchGroupsExpanded ?? [:]
    }

    public func isLaunchGroupExpanded(_ parentID: String) -> Bool {
        preferences.threadListLaunchGroupsExpanded?[parentID] == true
    }

    public func setLaunchGroupExpanded(_ parentID: String, expanded: Bool) {
        var map = preferences.threadListLaunchGroupsExpanded ?? [:]
        if expanded {
            guard map[parentID] != true else { return }
            map[parentID] = true
        } else {
            guard map.removeValue(forKey: parentID) != nil else { return }
        }
        preferences.threadListLaunchGroupsExpanded = map.isEmpty ? nil : map
        save()
    }

    public func revealLaunchGroups(_ parentIDs: [String]) {
        guard !parentIDs.isEmpty else { return }
        var map = preferences.threadListLaunchGroupsExpanded ?? [:]
        var changed = false
        for id in parentIDs where map[id] != true {
            map[id] = true
            changed = true
        }
        guard changed else { return }
        preferences.threadListLaunchGroupsExpanded = map
        save()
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
