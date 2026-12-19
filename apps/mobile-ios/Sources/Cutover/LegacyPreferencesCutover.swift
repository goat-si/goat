import Foundation

/// Copies RN's `goat.preferences` into the native document on the first launches after cutover (C4).
///
/// Rules:
/// - Runs only when the secure-store cutover gate is `.completed`; any other state opens nothing.
/// - Source as RN loadUnlocked (mobile-preferences.ts:626-700): the newer of the database row and the
///   `goat.preferences.fallback` Keychain envelope by `updatedAt`; the legacy `goat.preferences` Keychain item only
///   when neither exists. When the chosen source is unreadable or fails validation, nothing is written and the next
///   launch retries; an older source is never used in its place.
/// - Fill per top-level key: every RN key the native document does not have is copied; a key native already has is
///   never touched, and nothing inside a value is merged.
/// - Nothing on the RN side is deleted or changed. Logs carry the source, key counts and an outcome category only.
/// - It never blocks startup: failures are logged and retried while the sentinel is absent.
@MainActor
public struct LegacyPreferencesCutover {
    public static let sentinelKey = "goat.native.preferences-cutover.v1"
    public static let fallbackKey = "goat.preferences.fallback"
    public static let legacyKey = "goat.preferences"
    public static let maxPayloadBytes = 1_048_576

    public enum Source: String, Sendable { case database, fallback, legacy }

    public enum Outcome: Equatable, Sendable {
        case notAllowed
        case alreadyDone
        case noRNPreferences
        case filled(source: Source, copiedKeys: Int, keptNativeKeys: Int)
        case retryLater(category: String)
    }

    let databasePath: String?
    let readSecureString: (String) throws -> String?
    let sentinel: UserDefaults

    public init(databasePath: String?, readSecureString: @escaping (String) throws -> String?, sentinel: UserDefaults) {
        self.databasePath = databasePath
        self.readSecureString = readSecureString
        self.sentinel = sentinel
    }

    /// Production wiring: RN's Documents/SQLite/goat-client.db and its `secureStore` Keychain items (read only).
    public static func production(reader: LegacyExpoSecureStoreReader) -> LegacyPreferencesCutover {
        LegacyPreferencesCutover(
            databasePath: RNClientPreferencesDatabase.defaultPath(),
            readSecureString: { key in try reader.readStringIfProtectedDataAvailable(forKey: key, namespace: .migratingStorage) },
            sentinel: .standard
        )
    }

    @discardableResult
    public func run(gateState: CutoverMigrationState, preferences: SettingsPreferences) -> Outcome {
        guard case .completed = gateState else { return .notAllowed }
        guard !sentinel.bool(forKey: Self.sentinelKey) else { return .alreadyDone }
        let outcome = resolveAndFill(preferences: preferences)
        switch outcome {
        case .filled(let source, let copied, let kept):
            sentinel.set(true, forKey: Self.sentinelKey)
            GoatCoreLog.info("Preferences cutover: outcome=filled source=\(source.rawValue) copiedKeys=\(copied) keptNativeKeys=\(kept)")
        case .noRNPreferences:
            sentinel.set(true, forKey: Self.sentinelKey)
            GoatCoreLog.info("Preferences cutover: outcome=no_rn_preferences")
        case .retryLater(let category):
            GoatCoreLog.warning("Preferences cutover: outcome=retry_later category=\(category)")
        case .notAllowed, .alreadyDone:
            break
        }
        return outcome
    }

    private struct Candidate {
        let source: Source
        let payload: String?
        let updatedAt: Int64?
    }

    private func resolveAndFill(preferences: SettingsPreferences) -> Outcome {
        let row: RNClientPreferencesDatabase.Row?
        do {
            row = try databasePath.flatMap { try RNClientPreferencesDatabase.readRow(path: $0) }
        } catch {
            return .retryLater(category: "database_unreadable")
        }
        let fallbackRaw: String?
        do {
            fallbackRaw = try readSecureString(Self.fallbackKey)
        } catch {
            return .retryLater(category: "fallback_unreadable")
        }

        let chosen: Candidate
        if let fallbackRaw {
            // An envelope that cannot be parsed has no updatedAt, so it cannot be ordered against the database row.
            guard let envelope = Self.parseFallbackEnvelope(fallbackRaw) else {
                return .retryLater(category: "fallback_invalid")
            }
            if let row, row.updatedAt >= envelope.updatedAt {
                chosen = Candidate(source: .database, payload: row.payload, updatedAt: row.updatedAt)
            } else {
                chosen = Candidate(source: .fallback, payload: envelope.payload, updatedAt: envelope.updatedAt)
            }
        } else if let row {
            chosen = Candidate(source: .database, payload: row.payload, updatedAt: row.updatedAt)
        } else {
            let legacy: String?
            do {
                legacy = try readSecureString(Self.legacyKey)
            } catch {
                return .retryLater(category: "legacy_unreadable")
            }
            guard let legacy else { return .noRNPreferences }
            chosen = Candidate(source: .legacy, payload: legacy, updatedAt: nil)
        }

        guard let object = Self.validatedObject(chosen.payload) else {
            return .retryLater(category: "\(chosen.source.rawValue)_invalid")
        }
        guard let filled = preferences.fillMissingTopLevelKeys(from: object) else {
            return .retryLater(category: "native_write_failed")
        }
        return .filled(source: chosen.source, copiedKeys: filled.copied, keptNativeKeys: filled.kept)
    }

    /// RN parseFallback: `{ payload: string, updatedAt: number }`.
    static func parseFallbackEnvelope(_ raw: String) -> (payload: String, updatedAt: Int64)? {
        guard raw.utf8.count <= maxPayloadBytes * 2,
              let object = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any],
              let payload = object["payload"] as? String,
              let updatedAt = (object["updatedAt"] as? NSNumber)?.int64Value else { return nil }
        return (payload, updatedAt)
    }

    /// A JSON object of at most 1 MB.
    static func validatedObject(_ payload: String?) -> [String: Any]? {
        guard let payload, payload.utf8.count <= maxPayloadBytes,
              let object = try? JSONSerialization.jsonObject(with: Data(payload.utf8)) as? [String: Any] else { return nil }
        return object
    }
}
