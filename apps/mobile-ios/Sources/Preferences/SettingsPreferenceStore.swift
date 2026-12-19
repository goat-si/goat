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
        defaults.data(forKey: Self.key)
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
}
