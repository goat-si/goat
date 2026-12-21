import Foundation
import Observation

@MainActor
public protocol SettingsHostModelFavoritesServing: AnyObject {
    func loadFavorites() async throws -> HostModelFavoritesSnapshot
    func updateFavorites(environmentID: String, changes: [HostModelFavoriteChange]) async throws -> [HostModelFavorite]
}

/// Live `SettingsHostModelFavoritesServing` backed by `LiveGoatCoreClient.update_settings`
/// (`setModelFavorites`) and `HostModelFavoritesStore`. Fails closed on unconfigured clients.
@MainActor
public final class LiveSettingsHostModelFavoritesService: SettingsHostModelFavoritesServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let scope: @MainActor () -> SettingsScopeSelection
    private let preferences: SettingsPreferences?
    private let store: HostModelFavoritesStore
    private var previewFavoritesByEnv: [String: [HostModelFavorite]] = [:]

    public init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord],
        scope: @escaping @MainActor () -> SettingsScopeSelection = { SettingsScopeSelection() },
        preferences: SettingsPreferences? = nil,
        store: HostModelFavoritesStore = .shared
    ) {
        self.client = client
        self.machines = machines
        self.scope = scope
        self.preferences = preferences
        self.store = store
    }

    private func targetMachine() -> SettingsMachineRecord? {
        let selection = scope()
        let eligible = machines().filter { ($0.status == .online || $0.status == .degraded) && selection.includes($0.id) }
        if let preferredID = preferences?.document.goatBotEnvironmentId,
           let preferred = eligible.first(where: { $0.id == preferredID }) {
            return preferred
        }
        return eligible.first
    }

    public func loadFavorites() async throws -> HostModelFavoritesSnapshot {
        guard let target = targetMachine() else {
            throw GoatCoreError.rpcFailure(message: "No connected computer is available.")
        }
        if client is PreviewGoatCoreClient {
            let options: [HostModelFavoriteOption] = [
                HostModelFavoriteOption(provider: "codex", providerLabel: "Codex", model: "gpt-5.4", displayName: "GPT-5.4"),
                HostModelFavoriteOption(provider: "claudeAgent", providerLabel: "Claude", model: "claude-sonnet-4-6", displayName: "Claude Sonnet 4.6"),
                HostModelFavoriteOption(provider: "antigravity", providerLabel: "Antigravity", model: "gemini-3-pro", displayName: "Gemini 3 Pro"),
            ]
            let current = previewFavoritesByEnv[target.id] ?? [
                HostModelFavorite(provider: "codex", model: "gpt-5.4"),
            ]
            previewFavoritesByEnv[target.id] = current
            return HostModelFavoritesSnapshot(
                environmentID: target.id,
                environmentLabel: target.label,
                canWrite: true,
                favorites: current,
                availableModels: options
            )
        }
        let live = try await mobileLiveClient(client)
        return try await live.loadHostModelFavorites(environmentID: target.id, store: store)
    }

    public func updateFavorites(environmentID: String, changes: [HostModelFavoriteChange]) async throws -> [HostModelFavorite] {
        guard !environmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw GoatCoreError.rpcFailure(message: "No connected computer is available.")
        }
        if client is PreviewGoatCoreClient {
            let existing = previewFavoritesByEnv[environmentID] ?? []
            let next = try HostModelFavorite.applyChanges(changes, to: existing)
            previewFavoritesByEnv[environmentID] = next
            store.save(next, for: environmentID)
            return next
        }
        let live = try await mobileLiveClient(client)
        return try await live.updateHostModelFavorites(environmentID: environmentID, changes: changes, store: store)
    }
}

public enum SettingsModelFavoritesCopy {
    public static func sectionTitle(locale: Locale? = nil) -> String {
        SettingsL10n.string("settings_model_favorites_title", en: "Favorite models", ko: "즐겨찾는 모델", locale: locale)
    }

    public static func footer(locale: Locale? = nil) -> String {
        SettingsL10n.string(
            "settings_model_favorites_footer",
            en: "Synced with your paired computer so favorite models stay consistent across web, desktop, and mobile.",
            ko: "페어링된 컴퓨터와 동기화되어 웹, 데스크톱, 모바일에서 즐겨찾는 모델이 동일하게 유지됩니다.",
            locale: locale
        )
    }

    public static func emptyText(locale: Locale? = nil) -> String {
        SettingsL10n.string(
            "settings_model_favorites_empty",
            en: "No favorite models saved on this computer yet.",
            ko: "이 컴퓨터에 저장된 즐겨찾는 모델이 아직 없습니다.",
            locale: locale
        )
    }

    public static func readOnlyNotice(locale: Locale? = nil) -> String {
        SettingsL10n.pair(
            en: "This phone can view favorite models on this computer but cannot change them.",
            ko: "이 휴대폰에서는 즐겨찾는 모델을 볼 수 있지만 변경할 수 없습니다.",
            locale: locale
        )
    }
}

@Observable
@MainActor
public final class SettingsModelFavoritesViewModel {
    public private(set) var snapshot: HostModelFavoritesSnapshot?
    public private(set) var isLoading = false
    public private(set) var isSaving = false
    public private(set) var errorMessage: String?

    @ObservationIgnored private let service: any SettingsHostModelFavoritesServing
    @ObservationIgnored private var loadGeneration: UInt64 = 0
    @ObservationIgnored private var pendingReloadAfterSave = false

    public init(service: any SettingsHostModelFavoritesServing) {
        self.service = service
    }

    public var favorites: [HostModelFavorite] { snapshot?.favorites ?? [] }
    public var canWrite: Bool { snapshot?.canWrite ?? false }

    public var displayOptions: [HostModelFavoriteOption] {
        guard let snapshot else { return [] }
        var seen: Set<String> = []
        var options: [HostModelFavoriteOption] = []
        for option in snapshot.availableModels where seen.insert(option.id).inserted {
            options.append(option)
        }
        // Include any host-saved favorites even if the provider catalog hasn't listed them yet.
        for fav in snapshot.favorites where seen.insert(fav.id).inserted {
            options.append(HostModelFavoriteOption(
                provider: fav.provider,
                providerLabel: fav.provider,
                model: fav.model,
                displayName: fav.model
            ))
        }
        return options
    }

    public func isFavorite(provider: String, model: String) -> Bool {
        favorites.contains(HostModelFavorite(provider: provider, model: model))
    }

    public func load() async {
        if isSaving {
            pendingReloadAfterSave = true
            return
        }
        guard !isLoading else { return }
        isLoading = true
        loadGeneration &+= 1
        let gen = loadGeneration
        defer { isLoading = false }
        do {
            let loaded = try await service.loadFavorites()
            guard !isSaving, loadGeneration == gen else { return }
            snapshot = loaded
            errorMessage = nil
        } catch {
            guard !isSaving, loadGeneration == gen else { return }
            snapshot = nil
        }
    }

    public func toggleFavorite(provider: String, model: String) async {
        guard var current = snapshot, current.canWrite, !isSaving else { return }
        let targetEnvID = current.environmentID
        loadGeneration &+= 1
        let expectedGen = loadGeneration
        let nextFavorite = !isFavorite(provider: provider, model: model)
        let change = HostModelFavoriteChange(provider: provider, model: model, favorite: nextFavorite)
        let previous = current.favorites
        do {
            let optimistic = try HostModelFavorite.applyChanges([change], to: previous)
            current.favorites = optimistic
            snapshot = current
        } catch {
            errorMessage = error.localizedDescription
            return
        }
        isSaving = true
        errorMessage = nil
        do {
            let confirmed = try await service.updateFavorites(environmentID: targetEnvID, changes: [change])
            if snapshot?.environmentID == targetEnvID, loadGeneration == expectedGen {
                snapshot?.favorites = confirmed
                errorMessage = nil
            }
        } catch let GoatCoreError.rpcFailure(message) where !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            if snapshot?.environmentID == targetEnvID, loadGeneration == expectedGen {
                snapshot?.favorites = previous
                errorMessage = message
            }
        } catch {
            if snapshot?.environmentID == targetEnvID, loadGeneration == expectedGen {
                snapshot?.favorites = previous
                errorMessage = GoatL10n.string(.settingsHostSettingNotSaved)
            }
        }
        isSaving = false
        if pendingReloadAfterSave {
            pendingReloadAfterSave = false
            await load()
        }
    }
}
