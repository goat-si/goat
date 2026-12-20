import Foundation
import Observation

/// The Settings scope menu's selection (RN settings-environment-filter.tsx). It lives while Settings is open and is
/// cleared when Settings closes; it is never saved.
public struct SettingsScopeSelection: Equatable, Sendable {
    /// nil means every connected environment.
    public private(set) var selectedIDs: Set<String>?
    public private(set) var selectedProjectKey: String?

    public init() {}

    public static let menuTitle = "Settings scope"
    public static let accessibilityLabel = "Filter settings environments and projects"
    public static let allEnvironmentsActionTitle = "All connected environments"
    public static let allProjectsTitle = "All projects"

    /// RN toggleSettingsEnvironment (settings-environment-filter.logic.ts:7-19): only a connected environment can be
    /// toggled; from "all" the selection starts as every known environment (offline ones stay selected for when they
    /// reconnect); once every known environment is selected again it returns to "all".
    public mutating func toggleEnvironment(_ id: String, connected: [String], known: [String]) {
        guard connected.contains(id) else { return }
        var next = selectedIDs ?? Set(known)
        if next.contains(id) { next.remove(id) } else { next.insert(id) }
        selectedIDs = known.allSatisfy(next.contains) ? nil : next
    }

    public mutating func selectAllEnvironments() {
        selectedIDs = nil
    }

    public mutating func selectProject(_ key: String?) {
        selectedProjectKey = key
    }

    /// Settings closed (RN SettingsEnvironmentFilterProvider resets when `open` is false).
    public mutating func reset() {
        self = SettingsScopeSelection()
    }

    public func includes(_ id: String) -> Bool {
        selectedIDs?.contains(id) ?? true
    }

    public func isEnvironmentChecked(_ id: String) -> Bool {
        includes(id)
    }

    /// SettingsEnvironmentFilterHeader.tsx: filled icon while anything is narrowed.
    public var menuSymbol: String {
        selectedIDs == nil && selectedProjectKey == nil
            ? "line.3.horizontal.decrease"
            : "line.3.horizontal.decrease.circle.fill"
    }

    /// SettingsEnvironmentFilterHeader.tsx:34-39: counts the selected connected environments.
    public func environmentSummary(connected: [String]) -> String {
        guard selectedIDs != nil else { return "All environments" }
        let count = connected.filter(includes).count
        return count == 1 ? "1 environment" : "\(count) environments"
    }

    public func projectLabel(groups: [SettingsProjectGroup]) -> String {
        guard let selectedProjectKey else { return Self.allProjectsTitle }
        return groups.first { $0.key == selectedProjectKey }?.label ?? "Unavailable project"
    }

    /// Menu row label for a project group (SettingsEnvironmentFilterHeader.tsx:229).
    public static func projectMenuLabel(_ group: SettingsProjectGroup) -> String {
        group.archived ? "\(group.label) · Archived" : group.label
    }
}

/// The one Settings scope for the hub and every Settings page (RN keeps the environment filter in one provider for the
/// whole Settings stack, settings-environment-filter.tsx). The app shares `app`; tests make their own.
@Observable @MainActor
public final class SettingsScopeStore {
    public var selection = SettingsScopeSelection()
    nonisolated public static let app = SettingsScopeStore()
    nonisolated public init() {}
}
