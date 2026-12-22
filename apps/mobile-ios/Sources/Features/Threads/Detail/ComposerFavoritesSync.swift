import Foundation
import Observation
import SwiftUI

/// The computer whose stars a model picker shows and changes. Without one, stars stay on the phone.
public struct ComposerFavoritesSource: Sendable {
    let load: @Sendable () async throws -> (favorites: [HostModelFavorite], canWrite: Bool)
    let update: @Sendable ([HostModelFavoriteChange]) async throws -> [HostModelFavorite]
    let defaults: @Sendable () -> UserDefaults

    init(
        load: @escaping @Sendable () async throws -> (favorites: [HostModelFavorite], canWrite: Bool),
        update: @escaping @Sendable ([HostModelFavoriteChange]) async throws -> [HostModelFavorite],
        defaults: @escaping @Sendable () -> UserDefaults = { .standard }
    ) {
        self.load = load
        self.update = update
        self.defaults = defaults
    }

    /// The stars of a paired computer.
    public init(client: any GoatCoreClientProtocol, environmentID: String) {
        self.init(client: client) { _ in environmentID }
    }

    /// The stars of the computer this phone reaches the thread through.
    @MainActor
    public static func thread(_ viewModel: ThreadDetailViewModel) -> Self {
        let threadID = viewModel.threadID, machineID = viewModel.machineID
        return Self(client: viewModel.client) { live in
            try live.resolveReadPageTarget(threadID: threadID, machineID: machineID).transportEnvironmentID
        }
    }

    private init(
        client: any GoatCoreClientProtocol, environmentID: @escaping @Sendable (LiveGoatCoreClient) throws -> String
    ) {
        self.init(
            load: {
                let live = try await mobileLiveClient(client)
                let snapshot = try await live.loadHostModelFavorites(environmentID: environmentID(live))
                return (snapshot.favorites, snapshot.canWrite)
            },
            update: { changes in
                let live = try await mobileLiveClient(client)
                return try await live.updateHostModelFavorites(environmentID: environmentID(live), changes: changes)
            }
        )
    }
}

/// Stars of one open model picker, kept on the computer (RN thread-settings-session.tsx:197-226).
@Observable
@MainActor
final class ComposerFavoritesSync {
    /// Nil until the computer answered.
    private(set) var favorites: Set<HostModelFavorite>?
    /// Models starred on this phone before stars were kept on the computer, and not saved there yet.
    private(set) var phoneOnly: Set<String> = []
    /// No computer keeps stars for this client (previews), so the picker keeps its own.
    private(set) var keepsOwnStars = false
    var errorMessage: String?
    private var pending: [HostModelFavorite: Bool] = [:]
    @ObservationIgnored private let source: ComposerFavoritesSource

    init(source: ComposerFavoritesSource) { self.source = source }

    /// Model ids the picker lists as starred, nil until known.
    var modelIDs: Set<String>? {
        guard var starred = favorites else { return nil }
        for (key, isStarred) in pending {
            if isStarred { starred.insert(key) } else { starred.remove(key) }
        }
        return Set(starred.map(\.model)).union(phoneOnly)
    }

    /// Two providers may offer the same model id; the computer stars one of them. Nil when the computer does not say.
    func isFavorite(_ model: ComposerModelOption) -> Bool? {
        guard !keepsOwnStars, let key = Self.key(model) else { return nil }
        if let waiting = pending[key] { return waiting }
        return favorites.map { $0.contains(key) || phoneOnly.contains(model.id) }
    }

    func load(models: [ComposerModelOption]) async {
        let defaults = source.defaults()
        let unsaved = Self.phoneOnlyStars(in: defaults)
        do {
            let answer = try await source.load()
            phoneOnly = unsaved
            favorites = Set(answer.favorites)
            keepPhoneOnly(in: defaults)
            if answer.canWrite { await savePhoneOnly(models: models, defaults: defaults) }
        } catch GoatCoreError.coreBindingNotAttached {
            keepsOwnStars = true
        } catch {
            GoatCoreLog.warning("Model stars not loaded: \(error.localizedDescription)")
        }
    }

    /// Returns false when the picker has to keep the star itself.
    func toggle(_ model: ComposerModelOption, isStarred: Bool) -> Task<Void, Never>? {
        guard !keepsOwnStars, let key = Self.key(model) else { return nil }
        let next = !isStarred
        if pending[key] != nil { return Task {} }
        pending[key] = next
        errorMessage = nil
        return Task {
            defer { pending[key] = nil }
            // Read before saving: the first load may have failed, and saving rewrites the phone's list.
            let defaults = source.defaults()
            let unsaved = Self.phoneOnlyStars(in: defaults)
            do {
                let change = HostModelFavoriteChange(provider: key.provider, model: key.model, favorite: next)
                favorites = Set(try await source.update([change]))
                phoneOnly.formUnion(unsaved)
                phoneOnly.remove(model.id)
                keepPhoneOnly(in: defaults)
            } catch {
                errorMessage = GoatCoreError.userFacingMessage(for: error)
            }
        }
    }

    private func savePhoneOnly(models: [ComposerModelOption], defaults: UserDefaults) async {
        let stars = phoneOnly.compactMap { id in models.first { $0.id == id && Self.key($0) != nil } }
        let changes = stars.compactMap(Self.key).map { HostModelFavoriteChange(provider: $0.provider, model: $0.model, favorite: true) }
        guard !changes.isEmpty else { return }
        do {
            favorites = Set(try await source.update(changes))
            phoneOnly.subtract(stars.map(\.id))
            keepPhoneOnly(in: defaults)
        } catch {
            // They stay starred here and are offered again the next time the picker opens.
            GoatCoreLog.warning("Phone stars not saved: \(error.localizedDescription)")
        }
    }

    private static func key(_ model: ComposerModelOption) -> HostModelFavorite? {
        guard let provider = model.providerInstanceID, HostModelFavorite.isValidProviderInstanceID(provider),
              HostModelFavorite.isValidModelID(model.id) else { return nil }
        return HostModelFavorite(provider: provider, model: model.id)
    }

    /// Stars the picker saved that no computer is known to have.
    static func phoneOnlyStars(in defaults: UserDefaults) -> Set<String> {
        let known = defaults.data(forKey: HostModelFavoritesStore.storageKey)
            .flatMap { try? JSONDecoder().decode([String: [HostModelFavorite]].self, from: $0) } ?? [:]
        return storedStars(in: defaults).subtracting(known.values.joined().map(\.model))
    }

    private static func storedStars(in defaults: UserDefaults) -> Set<String> {
        Set((defaults.string(forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey) ?? "").split(separator: "\n").map(String.init))
    }

    /// Saving a computer's stars rewrites the phone's list from the computers alone, so what only the phone has is put back.
    private func keepPhoneOnly(in defaults: UserDefaults) {
        guard !phoneOnly.isEmpty else { return }
        let all = Self.storedStars(in: defaults).union(phoneOnly)
        defaults.set(all.sorted().joined(separator: "\n"), forKey: HostModelFavoritesStore.composerFavoriteModelIDsKey)
    }
}

extension EnvironmentValues {
    /// The open picker's stars, nil where they stay on the phone.
    @Entry var composerFavoritesSync: ComposerFavoritesSync?
}
