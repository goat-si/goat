import Foundation
import Observation
import SwiftUI
#if canImport(UIKit) && !os(watchOS)
import UIKit
#endif

/// Serializable, per-scene navigation & pane restoration snapshot for iPad multi-window (`U-P0-6`).
/// Stored independently per UIWindowScene via `@SceneStorage` and/or `AdaptiveSceneStateStore` so
/// side-by-side iPad windows never share or overwrite each other's tab, thread, or sidebar state.
public struct AdaptiveSceneSnapshot: Codable, Equatable, Sendable {
    public static let sceneStorageKey = "goat.ipad.adaptiveSceneSnapshot.v1"
    public static let sceneIDStorageKey = "goat.ipad.adaptiveSceneID.v1"
    public static let padShellStorageKey = "goat.ipad.padShellSceneSnapshot.v1"
    public static let padShellSceneIDStorageKey = "goat.ipad.padShellSceneID.v1"
    public static let userActivityType = "ai.trygoat.mobile.workspace.scene"
    private static let userActivityPayloadKey = "goatSceneSnapshotJSON"

    public var sceneID: String
    public var selectedTabRawValue: String
    public var isSettingsOpen: Bool
    public var selectedThreadID: String?
    public var selectedEnvironmentID: String?
    public var settingsRouteRawValue: String?
    public var sidebarPreferredVisible: Bool
    public var inspectorPreferredVisible: Bool
    public var inspectorFraction: Double
    public var savedAtMs: Int64

    public init(
        sceneID: String,
        selectedTab: WorkspaceTab = .threads,
        isSettingsOpen: Bool = false,
        selectedThreadID: String? = nil,
        selectedEnvironmentID: String? = nil,
        settingsRouteRawValue: String? = nil,
        sidebarPreferredVisible: Bool = true,
        inspectorPreferredVisible: Bool = false,
        inspectorFraction: Double = Double(AdaptiveSplitMetrics.defaultInspectorFraction),
        savedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) {
        self.sceneID = sceneID
        self.selectedTabRawValue = selectedTab.rawValue
        self.isSettingsOpen = isSettingsOpen
        self.selectedThreadID = selectedThreadID
        self.selectedEnvironmentID = selectedEnvironmentID
        self.settingsRouteRawValue = settingsRouteRawValue
        self.sidebarPreferredVisible = sidebarPreferredVisible
        self.inspectorPreferredVisible = inspectorPreferredVisible
        self.inspectorFraction = Self.clampedInspectorFraction(inspectorFraction)
        self.savedAtMs = savedAtMs
    }

    public var selectedTab: WorkspaceTab {
        WorkspaceTab(rawValue: selectedTabRawValue) ?? .threads
    }

    public static func clampedInspectorFraction(_ value: Double) -> Double {
        guard value.isFinite else { return Double(AdaptiveSplitMetrics.defaultInspectorFraction) }
        return min(0.6, max(0.25, value))
    }

    public func encodedJSON() -> String? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        guard let data = try? encoder.encode(self) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    public static func decoded(from json: String) -> AdaptiveSceneSnapshot? {
        let trimmed = json.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let data = trimmed.data(using: .utf8) else { return nil }
        guard var decoded = try? JSONDecoder().decode(AdaptiveSceneSnapshot.self, from: data) else { return nil }
        decoded.inspectorFraction = clampedInspectorFraction(decoded.inspectorFraction)
        return decoded
    }

    public func makeUserActivity() -> NSUserActivity {
        let activity = NSUserActivity(activityType: Self.userActivityType)
        activity.title = selectedThreadID ?? selectedTab.title
        activity.isEligibleForHandoff = false
        if let json = encodedJSON() {
            activity.userInfo = [Self.userActivityPayloadKey: json]
        }
        return activity
    }

    public static func from(userActivity: NSUserActivity) -> AdaptiveSceneSnapshot? {
        guard userActivity.activityType == Self.userActivityType,
              let json = userActivity.userInfo?[Self.userActivityPayloadKey] as? String
        else { return nil }
        return decoded(from: json)
    }

    @MainActor
    public static func capture(
        sceneID: String,
        from state: AdaptiveWorkspaceState,
        selectedEnvironmentID: String? = nil,
        savedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> AdaptiveSceneSnapshot {
        AdaptiveSceneSnapshot(
            sceneID: sceneID,
            selectedTab: state.selectedTab,
            isSettingsOpen: state.isSettingsOpen,
            selectedThreadID: state.selectedThreadID,
            selectedEnvironmentID: selectedEnvironmentID,
            sidebarPreferredVisible: state.preferences.sidebarPreferredVisible,
            inspectorPreferredVisible: state.inspectorRequested && state.preferences.inspectorPreferredVisible,
            inspectorFraction: Double(state.preferences.inspectorFraction),
            savedAtMs: savedAtMs
        )
    }

    @MainActor
    public func apply(to state: AdaptiveWorkspaceState) {
        state.selectedTab = selectedTab
        state.isSettingsOpen = isSettingsOpen
        state.selectedThreadID = selectedThreadID
        state.preferences = AdaptivePanePreferences(
            sidebarPreferredVisible: sidebarPreferredVisible,
            inspectorPreferredVisible: inspectorPreferredVisible,
            inspectorFraction: CGFloat(Self.clampedInspectorFraction(inspectorFraction))
        )
        state.inspectorRequested = inspectorPreferredVisible && selectedThreadID != nil
    }
}

/// Durable storage abstraction backing `AdaptiveSceneStateStore`.
@MainActor
public protocol AdaptiveSceneStatePersisting: AnyObject {
    func load(sceneID: String) -> AdaptiveSceneSnapshot?
    func save(_ snapshot: AdaptiveSceneSnapshot)
    func remove(sceneID: String)
    func allSceneIDs() -> [String]
}

/// `UserDefaults`-backed per-scene snapshot store for iPad multi-window restoration.
@MainActor
public final class UserDefaultsAdaptiveScenePersistence: AdaptiveSceneStatePersisting {
    private let defaults: UserDefaults
    private let keyPrefix: String
    private let indexKey: String

    public init(defaults: UserDefaults = .standard, keyPrefix: String = "goat.ipad.sceneState.") {
        self.defaults = defaults
        self.keyPrefix = keyPrefix
        self.indexKey = "\(keyPrefix)index"
    }

    public func load(sceneID: String) -> AdaptiveSceneSnapshot? {
        guard let raw = defaults.string(forKey: keyPrefix + sceneID) else { return nil }
        return AdaptiveSceneSnapshot.decoded(from: raw)
    }

    public func save(_ snapshot: AdaptiveSceneSnapshot) {
        guard let json = snapshot.encodedJSON() else { return }
        defaults.set(json, forKey: keyPrefix + snapshot.sceneID)
        var ids = Set(defaults.stringArray(forKey: indexKey) ?? [])
        ids.insert(snapshot.sceneID)
        defaults.set(Array(ids).sorted(), forKey: indexKey)
    }

    public func remove(sceneID: String) {
        defaults.removeObject(forKey: keyPrefix + sceneID)
        var ids = Set(defaults.stringArray(forKey: indexKey) ?? [])
        ids.remove(sceneID)
        defaults.set(Array(ids).sorted(), forKey: indexKey)
    }

    public func allSceneIDs() -> [String] {
        (defaults.stringArray(forKey: indexKey) ?? []).sorted()
    }
}

/// Deterministic in-memory scene persistence for unit tests and previews.
@MainActor
public final class InMemoryAdaptiveScenePersistence: AdaptiveSceneStatePersisting {
    private var snapshots: [String: AdaptiveSceneSnapshot] = [:]

    public init(initial: [AdaptiveSceneSnapshot] = []) {
        for snap in initial { snapshots[snap.sceneID] = snap }
    }

    public func load(sceneID: String) -> AdaptiveSceneSnapshot? { snapshots[sceneID] }
    public func save(_ snapshot: AdaptiveSceneSnapshot) { snapshots[snapshot.sceneID] = snapshot }
    public func remove(sceneID: String) { snapshots.removeValue(forKey: sceneID) }
    public func allSceneIDs() -> [String] { snapshots.keys.sorted() }
}

/// Manages independent per-scene `AdaptiveWorkspaceState` instances so multiple iPad windows never
/// share selection, tab, settings, sidebar, or inspector state (`U-P0-6`).
@MainActor
@Observable
public final class AdaptiveSceneStateStore {
    public static let shared = AdaptiveSceneStateStore(persistence: UserDefaultsAdaptiveScenePersistence())

    private var statesBySceneID: [String: AdaptiveWorkspaceState] = [:]
    private var environmentBySceneID: [String: String] = [:]
    @ObservationIgnored private let persistence: any AdaptiveSceneStatePersisting

    public init(persistence: any AdaptiveSceneStatePersisting = InMemoryAdaptiveScenePersistence()) {
        self.persistence = persistence
    }

    public var activeSceneIDs: [String] {
        statesBySceneID.keys.sorted()
    }

    /// Returns the isolated `AdaptiveWorkspaceState` for `sceneID`, restoring any persisted snapshot on first access.
    public func state(for sceneID: String) -> AdaptiveWorkspaceState {
        let key = Self.normalizedSceneID(sceneID)
        if let existing = statesBySceneID[key] {
            return existing
        }
        let state = AdaptiveWorkspaceState()
        if let saved = persistence.load(sceneID: key) {
            saved.apply(to: state)
            if let envID = saved.selectedEnvironmentID {
                environmentBySceneID[key] = envID
            }
        }
        statesBySceneID[key] = state
        return state
    }

    public func selectedEnvironmentID(for sceneID: String) -> String? {
        environmentBySceneID[Self.normalizedSceneID(sceneID)]
    }

    public func setSelectedEnvironmentID(_ envID: String?, for sceneID: String) {
        let key = Self.normalizedSceneID(sceneID)
        if let envID, !envID.isEmpty {
            environmentBySceneID[key] = envID
        } else {
            environmentBySceneID.removeValue(forKey: key)
        }
    }

    /// Persists an explicit `snapshot` (for caller-owned `AdaptiveWorkspaceState` instances)
    /// without clobbering other scenes.
    public func save(snapshot: AdaptiveSceneSnapshot) {
        let key = Self.normalizedSceneID(snapshot.sceneID)
        var normalized = snapshot
        normalized.sceneID = key
        if let envID = normalized.selectedEnvironmentID, !envID.isEmpty {
            environmentBySceneID[key] = envID
        }
        if let existing = statesBySceneID[key] {
            normalized.apply(to: existing)
        }
        persistence.save(normalized)
    }

    /// Persists the current state of `sceneID` without affecting any other scene.
    @discardableResult
    public func save(sceneID: String, selectedEnvironmentID: String? = nil) -> AdaptiveSceneSnapshot {
        let key = Self.normalizedSceneID(sceneID)
        if let selectedEnvironmentID {
            setSelectedEnvironmentID(selectedEnvironmentID, for: key)
        }
        let workspace = state(for: key)
        let snapshot = AdaptiveSceneSnapshot.capture(
            sceneID: key,
            from: workspace,
            selectedEnvironmentID: environmentBySceneID[key]
        )
        persistence.save(snapshot)
        return snapshot
    }

    /// Seeds a new scene snapshot (for example, from "Open in New Window") without mutating existing scenes.
    @discardableResult
    public func makeNewWindowSnapshot(
        from sourceSceneID: String,
        targetThreadID: String? = nil,
        targetEnvironmentID: String? = nil,
        newSceneID: String = UUID().uuidString
    ) -> AdaptiveSceneSnapshot {
        let sourceKey = Self.normalizedSceneID(sourceSceneID)
        let targetKey = Self.normalizedSceneID(newSceneID)
        let source = state(for: sourceKey)
        let resolvedThread = targetThreadID ?? source.selectedThreadID
        let resolvedEnv = targetEnvironmentID ?? environmentBySceneID[sourceKey]
        let snapshot = AdaptiveSceneSnapshot(
            sceneID: targetKey,
            selectedTab: resolvedThread != nil ? .threads : source.selectedTab,
            isSettingsOpen: resolvedThread != nil ? false : source.isSettingsOpen,
            selectedThreadID: resolvedThread,
            selectedEnvironmentID: resolvedEnv,
            sidebarPreferredVisible: source.preferences.sidebarPreferredVisible,
            inspectorPreferredVisible: false,
            inspectorFraction: Double(source.preferences.inspectorFraction)
        )
        persistence.save(snapshot)
        return snapshot
    }

    /// Tears down a closed scene's in-memory and persisted state.
    public func remove(sceneID: String) {
        let key = Self.normalizedSceneID(sceneID)
        statesBySceneID.removeValue(forKey: key)
        environmentBySceneID.removeValue(forKey: key)
        persistence.remove(sceneID: key)
    }

    private static func normalizedSceneID(_ raw: String) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? "scene-default" : trimmed
    }
}

/// Pure capture/restoration coordinator bridging `WorkspacePadShell` + `GoatNavigator` to `AdaptiveSceneSnapshot`.
@MainActor
public enum PadSceneRestorationCoordinator {
    public static func capture(
        sceneID: String,
        viewModel: WorkspaceViewModel,
        columnVisibility: NavigationSplitViewVisibility,
        savedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) -> AdaptiveSceneSnapshot {
        var threadID: String?
        var envID: String? = viewModel.activeMachine?.id
        var settingsRouteRaw: String?

        for route in viewModel.navigator.path.reversed() {
            switch route {
            case .thread(.existing(let ref)) where threadID == nil:
                threadID = ref.threadId
                if !ref.environmentId.isEmpty { envID = ref.environmentId }
            case .settingsPage(let name, _) where settingsRouteRaw == nil:
                settingsRouteRaw = name.rawValue
            default:
                break
            }
            if threadID != nil || settingsRouteRaw != nil { break }
        }

        return AdaptiveSceneSnapshot(
            sceneID: sceneID,
            selectedTab: viewModel.navigator.selectedTab,
            isSettingsOpen: viewModel.navigator.isSettingsOpen,
            selectedThreadID: threadID,
            selectedEnvironmentID: envID,
            settingsRouteRawValue: settingsRouteRaw,
            sidebarPreferredVisible: columnVisibility != .detailOnly,
            inspectorPreferredVisible: false,
            savedAtMs: savedAtMs
        )
    }

    /// Restores saved `columnVisibility` and, when the navigator is still at its untouched initial root,
    /// restores the saved tab/settings slot and thread/settings destination without overriding deep links.
    @discardableResult
    public static func restore(
        snapshot: AdaptiveSceneSnapshot,
        into viewModel: WorkspaceViewModel
    ) -> NavigationSplitViewVisibility {
        let restoredVisibility: NavigationSplitViewVisibility = snapshot.sidebarPreferredVisible
            ? WorkspaceSidebarChoice.visible
            : .detailOnly
        guard viewModel.navigator.path.isEmpty, viewModel.navigator.presentations.isEmpty else {
            return restoredVisibility
        }
        applyNavigation(snapshot: snapshot, into: viewModel)
        return restoredVisibility
    }

    /// Applies an explicit multi-window `NSUserActivity` handoff snapshot into a newly activated iPad scene.
    @discardableResult
    public static func applyHandoff(
        snapshot: AdaptiveSceneSnapshot,
        into viewModel: WorkspaceViewModel
    ) -> NavigationSplitViewVisibility {
        let restoredVisibility: NavigationSplitViewVisibility = snapshot.sidebarPreferredVisible
            ? WorkspaceSidebarChoice.visible
            : .detailOnly
        viewModel.navigator.path = []
        applyNavigation(snapshot: snapshot, into: viewModel)
        return restoredVisibility
    }

    private static func applyNavigation(
        snapshot: AdaptiveSceneSnapshot,
        into viewModel: WorkspaceViewModel
    ) {
        if snapshot.isSettingsOpen {
            _ = viewModel.navigator.selectSettingsTab()
            if let raw = snapshot.settingsRouteRawValue,
               let routeName = GoatRouteName(rawValue: raw),
               let route = GoatRoute.settingsPageRoute(routeName),
               viewModel.navigator.canOpen(route.name) {
                viewModel.navigator.openSettings(route)
            }
        } else {
            _ = viewModel.navigator.selectTab(snapshot.selectedTab)
            if let threadID = snapshot.selectedThreadID, !threadID.isEmpty,
               let envID = snapshot.selectedEnvironmentID, !envID.isEmpty,
               viewModel.navigator.canOpen(.thread) {
                _ = viewModel.navigator.navigate(.thread(.existing(GoatThreadRef(environmentId: envID, threadId: threadID))))
            }
        }
    }

    public static func makeNewWindowSnapshot(
        from viewModel: WorkspaceViewModel,
        columnVisibility: NavigationSplitViewVisibility,
        newSceneID: String = UUID().uuidString
    ) -> AdaptiveSceneSnapshot {
        capture(sceneID: newSceneID, viewModel: viewModel, columnVisibility: columnVisibility)
    }
}

/// Platform multi-window activation bridge for iPadOS (`UIApplicationSupportsMultipleScenes = true`).
@MainActor
public enum GoatMultiWindowLauncher {
    public static var supportsMultipleScenes: Bool {
        #if canImport(UIKit) && !os(watchOS)
        UIApplication.shared.supportsMultipleScenes
        #else
        false
        #endif
    }

    /// Requests iPadOS scene session activation carrying `snapshot` via `NSUserActivity`.
    /// Returns `true` when the activation request was dispatched (`supportsMultipleScenes == true`).
    /// Invokes `onError` asynchronously if UIKit refuses or fails to activate the new scene.
    @discardableResult
    public static func openNewWindow(
        snapshot: AdaptiveSceneSnapshot,
        onError: (@MainActor (any Error) -> Void)? = nil
    ) -> Bool {
        #if canImport(UIKit) && !os(watchOS)
        guard UIApplication.shared.supportsMultipleScenes else {
            return false
        }
        let activity = snapshot.makeUserActivity()
        let request = UISceneSessionActivationRequest(userActivity: activity)
        UIApplication.shared.activateSceneSession(for: request) { @Sendable error in
            Task { @MainActor in onError?(error) }
        }
        return true
        #else
        _ = (snapshot, onError)
        return false
        #endif
    }
}
