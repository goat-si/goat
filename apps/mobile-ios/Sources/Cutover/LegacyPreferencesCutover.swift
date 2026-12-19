import Foundation
import CoreFoundation

/// Copies RN's `goat.preferences` into the native document on the first launches after cutover (C4).
///
/// Rules:
/// - Runs only when the secure-store cutover gate is `.completed`; any other state opens nothing.
/// - Source as RN loadUnlocked (mobile-preferences.ts:626-700): the newer of the database row and the
///   `goat.preferences.fallback` Keychain envelope by `updatedAt` (the database wins a tie); the legacy
///   `goat.preferences` Keychain item only when neither exists. When the chosen source is unreadable or fails
///   validation, nothing is written and the next launch retries; an older source is never used in its place.
/// - Fill per top-level key: every RN key the native document does not have is copied; a key native already has is
///   never touched, and nothing inside a value is merged.
/// - Reads and validation run off the main actor; the observed preference update runs on it.
/// - Nothing on the RN side is deleted or changed. Logs carry the source, key counts and an outcome category only.
/// - It never blocks startup: failures are logged and retried while the sentinel is absent.
public struct LegacyPreferencesCutover: Sendable {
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

    let databaseDirectory: URL?
    let readDatabaseRow: @Sendable (String) throws -> RNClientPreferencesDatabase.Row?
    let readSecureString: @Sendable (String) throws -> String?
    let isDone: @Sendable () -> Bool
    let markDone: @Sendable () -> Void

    public init(
        databaseDirectory: URL?,
        readDatabaseRow: @escaping @Sendable (String) throws -> RNClientPreferencesDatabase.Row? = RNClientPreferencesDatabase.readRow,
        readSecureString: @escaping @Sendable (String) throws -> String?,
        isDone: @escaping @Sendable () -> Bool,
        markDone: @escaping @Sendable () -> Void
    ) {
        self.databaseDirectory = databaseDirectory
        self.readDatabaseRow = readDatabaseRow
        self.readSecureString = readSecureString
        self.isDone = isDone
        self.markDone = markDone
    }

    /// Production wiring: RN's Documents/SQLite databases and its `secureStore` Keychain items (read only).
    public static func production(reader: LegacyExpoSecureStoreReader) -> LegacyPreferencesCutover {
        LegacyPreferencesCutover(
            databaseDirectory: RNClientPreferencesDatabase.defaultDirectory(),
            readSecureString: { key in try reader.readStringIfProtectedDataAvailable(forKey: key, namespace: .migratingStorage) },
            isDone: { UserDefaults.standard.bool(forKey: sentinelKey) },
            markDone: { UserDefaults.standard.set(true, forKey: sentinelKey) }
        )
    }

    @discardableResult
    public func run(gateState: CutoverMigrationState, preferences: SettingsPreferences) async -> Outcome {
        guard case .completed = gateState else { return .notAllowed }
        guard !isDone() else { return .alreadyDone }
        let outcome: Outcome
        switch resolveSource() {
        case .retry(let category):
            outcome = .retryLater(category: category)
        case .none:
            outcome = .noRNPreferences
        case .payload(let source, let payload):
            if let filled = await preferences.fillMissingTopLevelKeys(fromJSON: payload) {
                outcome = .filled(source: source, copiedKeys: filled.copied, keptNativeKeys: filled.kept)
            } else {
                outcome = .retryLater(category: "native_write_failed")
            }
        }
        switch outcome {
        case .filled(let source, let copied, let kept):
            markDone()
            GoatCoreLog.info("Preferences cutover: outcome=filled source=\(source.rawValue) copiedKeys=\(copied) keptNativeKeys=\(kept)")
        case .noRNPreferences:
            markDone()
            GoatCoreLog.info("Preferences cutover: outcome=no_rn_preferences")
        case .retryLater(let category):
            GoatCoreLog.warning("Preferences cutover: outcome=retry_later category=\(category)")
        case .notAllowed, .alreadyDone:
            break
        }
        return outcome
    }

    private enum Resolution {
        case retry(String)
        case none
        case payload(Source, String)
    }

    private func resolveSource() -> Resolution {
        let row: RNClientPreferencesDatabase.Row?
        do {
            row = try databaseDirectory
                .flatMap { RNClientPreferencesDatabase.databaseToRead(in: $0) }
                .flatMap { try readDatabaseRow($0) }
        } catch {
            return .retry("database_unreadable")
        }
        let fallbackRaw: String?
        do {
            fallbackRaw = try readSecureString(Self.fallbackKey)
        } catch {
            return .retry("fallback_unreadable")
        }

        let source: Source
        let payload: String
        if let fallbackRaw {
            // An envelope that cannot be parsed has no updatedAt, so it cannot be ordered against the database row.
            guard let envelope = Self.parseFallbackEnvelope(fallbackRaw) else { return .retry("fallback_invalid") }
            if let row, row.updatedAt >= envelope.updatedAt {
                (source, payload) = (.database, row.payload)
            } else {
                (source, payload) = (.fallback, envelope.payload)
            }
        } else if let row {
            (source, payload) = (.database, row.payload)
        } else {
            let legacy: String?
            do {
                legacy = try readSecureString(Self.legacyKey)
            } catch {
                return .retry("legacy_unreadable")
            }
            guard let legacy else { return .none }
            (source, payload) = (.legacy, legacy)
        }
        guard Self.isValidPayload(payload) else { return .retry("\(source.rawValue)_invalid") }
        return .payload(source, payload)
    }

    /// RN parseFallback: `{ payload: string, updatedAt: number }`.
    static func parseFallbackEnvelope(_ raw: String) -> (payload: String, updatedAt: Int64)? {
        guard raw.utf8.count <= maxPayloadBytes * 2,
              let object = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: Any],
              let payload = object["payload"] as? String,
              let number = object["updatedAt"] as? NSNumber,
              CFGetTypeID(number) != CFBooleanGetTypeID(),
              let updatedAt = Int64(exactly: number.doubleValue), updatedAt >= 0 else { return nil }
        return (payload, updatedAt)
    }

    /// A JSON object of at most 1 MB.
    static func isValidPayload(_ payload: String) -> Bool {
        guard payload.utf8.count <= maxPayloadBytes,
              (try? JSONSerialization.jsonObject(with: Data(payload.utf8))) is [String: Any] else { return false }
        return true
    }
}
