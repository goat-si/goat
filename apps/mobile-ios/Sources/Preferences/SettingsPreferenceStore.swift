import Foundation
import Observation

/// Where the preference document's bytes live.
public protocol SettingsPreferenceStorage: AnyObject {
    func loadData() -> Data?
    func saveData(_ data: Data)
}

/// Production storage: the JSON document under UserDefaults key `goat.preferences`, RN's key (mobile-preferences.ts:35).
public final class UserDefaultsPreferenceStorage: SettingsPreferenceStorage {
    public static let key = "goat.preferences"
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    public func loadData() -> Data? {
        guard let value = defaults.object(forKey: Self.key) else { return nil }
        if let data = value as? Data { return data }
        if let string = value as? String { return Data(string.utf8) }
        // A value of another type exists. Keep it protected from a cutover overwrite.
        return Data()
    }

    public func saveData(_ data: Data) {
        defaults.set(data, forKey: Self.key)
    }
}

/// In-memory storage for tests and previews.
public final class MemoryPreferenceStorage: SettingsPreferenceStorage {
    public var data: Data?

    public init(data: Data? = nil) {
        self.data = data
    }

    public func loadData() -> Data? { data }
    public func saveData(_ data: Data) { self.data = data }
}

/// The device's preferences. Settings writes them; the app shell injects this object so other features read it.
/// Each change is saved immediately, like RN's `updateMobilePreferencesAtom` (no Save button anywhere).
@Observable
@MainActor
public final class SettingsPreferences {
    public private(set) var document: SettingsPreferenceDocument
    @ObservationIgnored private var storedObject: [String: Any]
    @ObservationIgnored private let storage: any SettingsPreferenceStorage

    /// The app's one preference document (UserDefaults key goat.preferences). The root view reads appearance from it
    /// and Settings writes it, so a change applies at once like RN's preferences atom.
    public static let app = SettingsPreferences(storage: UserDefaultsPreferenceStorage())

    public init(storage: any SettingsPreferenceStorage) {
        self.storage = storage
        let object = Self.decodeObject(storage.loadData())
        self.storedObject = object
        self.document = SettingsPreferenceDocument(jsonObject: object)
    }

    /// Applies `change` and saves the merged document. Keys this type does not know are kept.
    public func update(_ change: (inout SettingsPreferenceDocument) -> Void) {
        var next = document
        change(&next)
        let object = next.merged(into: storedObject)
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return }
        storage.saveData(data)
        storedObject = object
        document = next
    }

    /// A missing or unreadable document loads as empty (RN falls back to defaults the same way).
    private static func decodeObject(_ data: Data?) -> [String: Any] {
        guard let data, let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [:] }
        return object
    }

    /// Copies every top-level key of the JSON object [payload] that the document does not have, never touching a key
    /// it has (checked now, so a setting changed since the RN copy was read is kept), and saves. Used by the RN
    /// preferences cutover. Returns nil when [payload] is not a JSON object or the result cannot be saved.
    func fillMissingTopLevelKeys(fromJSON payload: String) -> (copied: Int, kept: Int)? {
        guard let source = try? JSONSerialization.jsonObject(with: Data(payload.utf8)) as? [String: Any] else { return nil }
        var object = storedObject
        if let current = storage.loadData() {
            guard let fresh = try? JSONSerialization.jsonObject(with: current) as? [String: Any] else { return nil }
            object = fresh
        }
        var copied = 0
        var kept = 0
        for (key, value) in source {
            if object[key] == nil {
                object[key] = value
                copied += 1
            } else {
                kept += 1
            }
        }
        guard copied > 0 else {
            storedObject = object
            document = SettingsPreferenceDocument(jsonObject: object)
            return (0, kept)
        }
        guard JSONSerialization.isValidJSONObject(object),
              let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return nil }
        storage.saveData(data)
        guard storage.loadData() == data else { return nil }
        storedObject = object
        document = SettingsPreferenceDocument(jsonObject: object)
        return (copied, kept)
    }
}
