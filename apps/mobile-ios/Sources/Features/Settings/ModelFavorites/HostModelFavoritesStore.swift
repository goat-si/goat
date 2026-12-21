import Foundation

/// Validation errors for `#6344` host-synced model favorites (`crates/goat2-contracts/src/settings.rs`).
public enum HostModelFavoriteValidationError: Error, Equatable, Sendable, LocalizedError {
    case invalidProviderInstanceID
    case invalidModelID
    case tooManyChanges
    case exceedsFavoriteLimit

    public var errorDescription: String? {
        switch self {
        case .invalidProviderInstanceID:
            "Invalid provider instance identifier."
        case .invalidModelID:
            "Invalid model identifier."
        case .tooManyChanges:
            "Too many favorite model changes in a single request."
        case .exceedsFavoriteLimit:
            "You can star at most \(HostModelFavorite.maxCount) favorite models."
        }
    }
}

/// One starred model synced with `HostSettings.modelFavorites` (PR `#6344` / `goat-si/goat#6330`).
public struct HostModelFavorite: Codable, Equatable, Hashable, Sendable, Identifiable {
    /// Maximum starred models and maximum changes per `update_settings.setModelFavorites` call.
    public static let maxCount = 256
    public static let maxProviderChars = 64
    public static let maxModelChars = 256

    public var provider: String
    public var model: String
    public var id: String { "\(provider)::\(model)" }

    public init(provider: String, model: String) {
        self.provider = provider
        self.model = model
    }

    /// Mirrors Rust `provider_order::is_instance_id`: ASCII letter followed by ASCII letters, digits, `_`, or `-`, <= 64 chars.
    public static func isValidProviderInstanceID(_ id: String) -> Bool {
        let scalars = Array(id.unicodeScalars)
        guard !scalars.isEmpty, scalars.count <= maxProviderChars else { return false }
        let first = scalars[0].value
        let isFirstLetter = (first >= 0x41 && first <= 0x5A) || (first >= 0x61 && first <= 0x7A)
        guard isFirstLetter else { return false }
        return scalars.dropFirst().allSatisfy { scalar in
            let v = scalar.value
            return (v >= 0x41 && v <= 0x5A)
                || (v >= 0x61 && v <= 0x7A)
                || (v >= 0x30 && v <= 0x39)
                || v == 0x5F
                || v == 0x2D
        }
    }

    /// Mirrors Rust `model_favorites::is_valid`: trimmed, non-empty, <= 256 Unicode scalar chars, zero control characters.
    public static func isValidModelID(_ id: String) -> Bool {
        guard !id.isEmpty,
              id.trimmingCharacters(in: .whitespacesAndNewlines) == id,
              id.unicodeScalars.count <= maxModelChars else {
            return false
        }
        return !id.unicodeScalars.contains { scalar in
            scalar.value <= 0x1F || (scalar.value >= 0x7F && scalar.value <= 0x9F)
        }
    }

    public static func validateChange(_ change: HostModelFavoriteChange) throws {
        guard isValidProviderInstanceID(change.provider) else {
            throw HostModelFavoriteValidationError.invalidProviderInstanceID
        }
        guard isValidModelID(change.model) else {
            throw HostModelFavoriteValidationError.invalidModelID
        }
    }

    /// Applies ordered star/unstar changes matching Rust `crates/goat2-contracts/src/settings.rs`:
    /// - Star appends at end unless already present (repeat star keeps existing position).
    /// - Unstar removes the matching entry.
    /// - Refuses any change list > 256 or any final list > 256 favorites without mutating.
    public static func applyChanges(
        _ changes: [HostModelFavoriteChange],
        to current: [HostModelFavorite]
    ) throws -> [HostModelFavorite] {
        guard changes.count <= maxCount else {
            throw HostModelFavoriteValidationError.tooManyChanges
        }
        for change in changes {
            try validateChange(change)
        }
        var next = current
        for change in changes {
            let entry = HostModelFavorite(provider: change.provider, model: change.model)
            if change.favorite {
                if !next.contains(entry) {
                    next.append(entry)
                }
            } else {
                next.removeAll { $0 == entry }
            }
        }
        guard next.count <= maxCount else {
            throw HostModelFavoriteValidationError.exceedsFavoriteLimit
        }
        return next
    }

    /// Parses valid `HostSettings.modelFavorites` array entries from a raw JSON array, skipping
    /// non-object or malformed elements to match Rust `model_favorites::deserialize_file`.
    public static func parseList(_ raw: Any?) -> [HostModelFavorite]? {
        guard let array = raw as? [Any] else { return nil }
        var seen: Set<HostModelFavorite> = []
        var result: [HostModelFavorite] = []
        for item in array {
            guard let obj = item as? [String: Any],
                  let provider = obj["provider"] as? String,
                  let model = obj["model"] as? String,
                  isValidProviderInstanceID(provider),
                  isValidModelID(model) else {
                continue
            }
            let fav = HostModelFavorite(provider: provider, model: model)
            if seen.insert(fav).inserted {
                result.append(fav)
                if result.count >= maxCount { break }
            }
        }
        return result
    }
}

/// One star (`favorite: true`) or unstar (`false`) mutation in `update_settings.setModelFavorites`.
public struct HostModelFavoriteChange: Codable, Equatable, Hashable, Sendable {
    public var provider: String
    public var model: String
    public var favorite: Bool

    public init(provider: String, model: String, favorite: Bool) {
        self.provider = provider
        self.model = model
        self.favorite = favorite
    }

    public func wireDictionary() -> [String: Any] {
        [
            "provider": provider,
            "model": model,
            "favorite": favorite,
        ]
    }
}

/// Displayable model option offered in Settings > Favorite models.
public struct HostModelFavoriteOption: Equatable, Hashable, Sendable, Identifiable {
    public var provider: String
    public var providerLabel: String
    public var model: String
    public var displayName: String
    public var id: String { "\(provider)::\(model)" }

    public init(provider: String, providerLabel: String, model: String, displayName: String) {
        self.provider = provider
        self.providerLabel = providerLabel
        self.model = model
        self.displayName = displayName
    }
}

/// Snapshot loaded for a connected environment's model favorites.
public struct HostModelFavoritesSnapshot: Equatable, Sendable {
    public var environmentID: String
    public var environmentLabel: String
    public var canWrite: Bool
    public var favorites: [HostModelFavorite]
    public var availableModels: [HostModelFavoriteOption]

    public init(
        environmentID: String,
        environmentLabel: String,
        canWrite: Bool,
        favorites: [HostModelFavorite],
        availableModels: [HostModelFavoriteOption]
    ) {
        self.environmentID = environmentID
        self.environmentLabel = environmentLabel
        self.canWrite = canWrite
        self.favorites = favorites
        self.availableModels = availableModels
    }
}

/// Persists host-confirmed `(provider, model)` favorites per environment and mirrors the starred
/// model IDs into `UserDefaults` (`goat.composer.favoriteModelIDs`) so `ComposerModelPickerSheet`
/// stays synchronized with Settings and the paired host without crossing module boundaries.
public final class HostModelFavoritesStore: @unchecked Sendable {
    public static let shared = HostModelFavoritesStore()
    public static let storageKey = "goat.settings.hostModelFavorites.v1"
    public static let composerFavoriteModelIDsKey = "goat.composer.favoriteModelIDs"

    private let userDefaults: UserDefaults
    private let lock = NSLock()

    public init(userDefaults: UserDefaults = .standard) {
        self.userDefaults = userDefaults
    }

    public func load(environmentID: String) -> [HostModelFavorite] {
        lock.withLock {
            loadAllLocked()[environmentID] ?? []
        }
    }

    public func save(_ favorites: [HostModelFavorite], for environmentID: String) {
        lock.withLock {
            var all = loadAllLocked()
            all[environmentID] = favorites
            if let data = try? JSONEncoder().encode(all) {
                userDefaults.set(data, forKey: Self.storageKey)
            }
            mirrorUnionToComposerLocked(all)
        }
    }

    private func loadAllLocked() -> [String: [HostModelFavorite]] {
        guard let data = userDefaults.data(forKey: Self.storageKey),
              let decoded = try? JSONDecoder().decode([String: [HostModelFavorite]].self, from: data) else {
            return [:]
        }
        return decoded
    }

    /// Mirrors the union across all paired environments into `goat.composer.favoriteModelIDs`
    /// so saving favorites for Environment B never erases Environment A's starred models.
    private func mirrorUnionToComposerLocked(_ all: [String: [HostModelFavorite]]) {
        let modelIDs = Set(all.values.flatMap { $0 }.map(\.model)).sorted()
        userDefaults.set(modelIDs.joined(separator: "\n"), forKey: Self.composerFavoriteModelIDsKey)
    }
}
