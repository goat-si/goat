import Foundation
import Observation

/// Activity visibility options persisted under RN `pullRequestActivityVisibility`.
public struct PullRequestActivityVisibility: Sendable, Equatable, Hashable, Codable {
    public var bots: Bool
    public var resolved: Bool

    public init(bots: Bool = false, resolved: Bool = false) {
        self.bots = bots
        self.resolved = resolved
    }
}

/// Persisted PR list filters keyed per environment (RN `pullRequestListFilters`).
public struct PullRequestListFiltersDocument: Sendable, Equatable, Codable {
    public var environmentId: String?
    public var controls: [String: PullRequestListControls]

    public init(environmentId: String? = nil, controls: [String: PullRequestListControls] = [:]) {
        self.environmentId = environmentId
        self.controls = controls
    }

    public func controls(for environmentId: String?) -> PullRequestListControls {
        controls[environmentId ?? ""] ?? .defaultControls
    }

    public mutating func setControls(_ next: PullRequestListControls, for environmentId: String?) {
        controls[environmentId ?? ""] = next
    }
}

/// Storage abstraction for Pull Requests preferences (keeps tests isolated from UserDefaults.standard).
public protocol PullRequestPreferencesStorage: AnyObject {
    func loadData(forKey key: String) -> Data?
    func saveData(_ data: Data, forKey key: String)
    func removeData(forKey key: String)
}

public final class UserDefaultsPullRequestStorage: PullRequestPreferencesStorage {
    private let defaults: UserDefaults
    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }
    public func loadData(forKey key: String) -> Data? { defaults.data(forKey: key) }
    public func saveData(_ data: Data, forKey key: String) { defaults.set(data, forKey: key) }
    public func removeData(forKey key: String) { defaults.removeObject(forKey: key) }
}

public final class MemoryPullRequestStorage: PullRequestPreferencesStorage {
    public var store: [String: Data] = [:]
    public init(store: [String: Data] = [:]) { self.store = store }
    public func loadData(forKey key: String) -> Data? { store[key] }
    public func saveData(_ data: Data, forKey key: String) { store[key] = data }
    public func removeData(forKey key: String) { store.removeValue(forKey: key) }
}

/// Persists RN pull request preferences and bridges Appearance `codeWordBreak` via `SettingsPreferences`.
@Observable
@MainActor
public final class PullRequestPreferencesStore {
    public nonisolated static let maxSavedViews = 50
    public nonisolated static let maxViewNameLength = 80
    public nonisolated static let maxViewFieldLength = 200
    public nonisolated static let maxSelectedLabels = 10

    private static let filtersKey = "goat.pr.pullRequestListFilters"
    private static let savedViewsKey = "goat.pr.pullRequestSavedViews"
    private static let hideTestFilesKey = "goat.pr.pullRequestHideTestFiles"
    private static let mergeMethodKey = "goat.pr.pullRequestMergeMethod"
    private static let activityVisibilityKey = "goat.pr.pullRequestActivityVisibility"
    private static let reviewDraftsKey = "goat.pr.reviewDrafts"

    public private(set) var filtersDocument: PullRequestListFiltersDocument
    public private(set) var savedViews: [PullRequestSavedView]
    public private(set) var savedViewsStatus: PullRequestSavedViewsStatus
    public private(set) var hideTestFiles: Bool
    public private(set) var mergeMethod: PrMergeMethod?
    public private(set) var activityVisibility: PullRequestActivityVisibility

    @ObservationIgnored private var overflowTailViews: [PullRequestSavedView] = []
    @ObservationIgnored private let storage: any PullRequestPreferencesStorage
    @ObservationIgnored public let settingsPreferences: SettingsPreferences

    public init(
        storage: any PullRequestPreferencesStorage = UserDefaultsPullRequestStorage(),
        settingsPreferences: SettingsPreferences = .app
    ) {
        self.storage = storage
        self.settingsPreferences = settingsPreferences
        self.filtersDocument = Self.decodeJSON(PullRequestListFiltersDocument.self, from: storage, key: Self.filtersKey) ?? PullRequestListFiltersDocument()
        if let data = storage.loadData(forKey: Self.savedViewsKey) {
            if let decoded = try? JSONDecoder().decode([PullRequestSavedView].self, from: data) {
                self.savedViews = Array(decoded.prefix(Self.maxSavedViews))
                self.overflowTailViews = decoded.count > Self.maxSavedViews ? Array(decoded.dropFirst(Self.maxSavedViews)) : []
                self.savedViewsStatus = decoded.count > Self.maxSavedViews ? .overflow : .ok
            } else {
                self.savedViews = []
                self.savedViewsStatus = .unreadable
            }
        } else {
            self.savedViews = []
            self.savedViewsStatus = .ok
        }
        self.hideTestFiles = Self.decodeJSON(Bool.self, from: storage, key: Self.hideTestFilesKey) ?? false
        self.mergeMethod = Self.decodeJSON(String.self, from: storage, key: Self.mergeMethodKey).flatMap(PrMergeMethod.init(rawValue:))
        self.activityVisibility = Self.decodeJSON(PullRequestActivityVisibility.self, from: storage, key: Self.activityVisibilityKey) ?? PullRequestActivityVisibility()
    }

    // MARK: - Word wrap

    public var codeWordBreak: Bool { settingsPreferences.document.resolvedCodeWordBreak }
    public func toggleCodeWordBreak() { setCodeWordBreak(!codeWordBreak) }
    public func setCodeWordBreak(_ enabled: Bool) { settingsPreferences.update { $0.codeWordBreak = enabled } }

    // MARK: - Per-environment list filters

    public var selectedEnvironmentId: String? { filtersDocument.environmentId }
    public var activeControls: PullRequestListControls { filtersDocument.controls(for: filtersDocument.environmentId) }

    public func selectEnvironment(_ environmentId: String?) {
        filtersDocument.environmentId = environmentId
        saveJSON(filtersDocument, key: Self.filtersKey)
    }

    public func updateControls(for environmentId: String? = nil, _ mutate: (inout PullRequestListControls) -> Void) {
        let env = environmentId ?? filtersDocument.environmentId
        var next = filtersDocument.controls(for: env)
        mutate(&next)
        filtersDocument.setControls(next, for: env)
        saveJSON(filtersDocument, key: Self.filtersKey)
    }

    public func resetFilters(clearEnvironment: Bool) {
        if clearEnvironment { filtersDocument.environmentId = nil }
        filtersDocument.setControls(.defaultControls, for: filtersDocument.environmentId)
        saveJSON(filtersDocument, key: Self.filtersKey)
    }

    public func toggleLabel(_ label: String) {
        updateControls { controls in
            var selected = controls.filters.selectedLabels
            if let idx = selected.firstIndex(where: { $0.caseInsensitiveCompare(label) == .orderedSame }) {
                selected.remove(at: idx)
            } else if selected.count < Self.maxSelectedLabels {
                selected.append(label)
            }
            controls.filters.labels = selected.map { [$0] }
        }
    }

    public func clearLabels() { updateControls { $0.filters.labels = [] } }
    public func setAuthor(_ author: String?) { updateControls { $0.filters.author = author } }

    // MARK: - Saved views (max 50)

    public var canAddSavedView: Bool {
        savedViewsStatus != .unreadable && savedViews.count < Self.maxSavedViews
    }

    @discardableResult
    public func createSavedView(name: String, environmentId: String?, controls: PullRequestListControls, query: String) -> PullRequestSavedView? {
        guard canAddSavedView else { return nil }
        let trimmed = String(name.trimmingCharacters(in: .whitespacesAndNewlines).prefix(Self.maxViewNameLength))
        guard !trimmed.isEmpty,
              !savedViews.contains(where: { $0.name.caseInsensitiveCompare(trimmed) == .orderedSame }) else { return nil }
        let view = PullRequestSavedView(
            id: UUID().uuidString,
            name: trimmed,
            environmentId: environmentId.map { String($0.prefix(Self.maxViewFieldLength)) },
            controls: controls,
            query: String(query.prefix(Self.maxViewFieldLength))
        )
        savedViews.append(view)
        persistSavedViews()
        return view
    }

    public func updateSavedView(id: String, environmentId: String?, controls: PullRequestListControls, query: String) {
        guard let idx = savedViews.firstIndex(where: { $0.id == id }) else { return }
        savedViews[idx].environmentId = environmentId.map { String($0.prefix(Self.maxViewFieldLength)) }
        savedViews[idx].controls = controls
        savedViews[idx].query = String(query.prefix(Self.maxViewFieldLength))
        persistSavedViews()
    }

    @discardableResult
    public func renameSavedView(id: String, to newName: String) -> Bool {
        let trimmed = String(newName.trimmingCharacters(in: .whitespacesAndNewlines).prefix(Self.maxViewNameLength))
        guard !trimmed.isEmpty,
              !savedViews.contains(where: { $0.id != id && $0.name.caseInsensitiveCompare(trimmed) == .orderedSame }),
              let idx = savedViews.firstIndex(where: { $0.id == id }) else { return false }
        savedViews[idx].name = trimmed
        persistSavedViews()
        return true
    }

    public func deleteSavedView(id: String) {
        savedViews.removeAll { $0.id == id }
        persistSavedViews()
    }

    public func applySavedView(_ view: PullRequestSavedView) {
        filtersDocument.environmentId = view.environmentId
        filtersDocument.setControls(view.controls, for: view.environmentId)
        saveJSON(filtersDocument, key: Self.filtersKey)
    }

    public func clearUnreadableSavedViews() {
        savedViews = []
        overflowTailViews = []
        savedViewsStatus = .ok
        persistSavedViews()
    }

    // MARK: - Other persisted preferences

    public func setHideTestFiles(_ hide: Bool) {
        hideTestFiles = hide
        saveJSON(hide, key: Self.hideTestFilesKey)
    }

    public func setMergeMethod(_ method: PrMergeMethod) {
        mergeMethod = method
        saveJSON(method.rawValue, key: Self.mergeMethodKey)
    }

    public func setActivityVisibility(_ visibility: PullRequestActivityVisibility) {
        activityVisibility = visibility
        saveJSON(visibility, key: Self.activityVisibilityKey)
    }

    public func loadReviewDraftsData() -> Data? { storage.loadData(forKey: Self.reviewDraftsKey) }
    public func saveReviewDraftsData(_ data: Data) { storage.saveData(data, forKey: Self.reviewDraftsKey) }

    private func persistSavedViews() {
        guard savedViewsStatus != .unreadable else { return }
        saveJSON(savedViews + overflowTailViews, key: Self.savedViewsKey)
    }

    private func saveJSON<T: Encodable>(_ value: T, key: String) {
        if let data = try? JSONEncoder().encode(value) { storage.saveData(data, forKey: key) }
    }

    private static func decodeJSON<T: Decodable>(_ type: T.Type, from storage: any PullRequestPreferencesStorage, key: String) -> T? {
        storage.loadData(forKey: key).flatMap { try? JSONDecoder().decode(type, from: $0) }
    }
}
