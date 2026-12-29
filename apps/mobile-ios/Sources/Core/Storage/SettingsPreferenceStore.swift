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

/// Isolated value-type wrapper for plist-primitive JSON objects decoded off the main thread.
private struct SendableDecodedPreferencePayload: @unchecked Sendable {
    let object: [String: Any]
    let document: SettingsPreferenceDocument
}

/// The device's preferences. Settings writes them; the app shell injects this object so other features read it.
/// Each change is saved immediately, like RN's `updateMobilePreferencesAtom` (no Save button anywhere).
@Observable
@MainActor
public final class SettingsPreferences {
    public private(set) var document: SettingsPreferenceDocument
    public private(set) var isHydrated: Bool
    @ObservationIgnored private var storedObject: [String: Any]
    @ObservationIgnored private let storage: any SettingsPreferenceStorage
    @ObservationIgnored private var hydrationTask: Task<Void, Never>?

    /// The app's one preference document (UserDefaults key goat.preferences). The root view reads appearance from it
    /// and Settings writes it, so a change applies at once like RN's preferences atom.
    /// Defers JSON decode off Frame 0 (Cat 1 P0) and updates reactively via `@Observable` once hydrated.
    public static let app = SettingsPreferences(storage: UserDefaultsPreferenceStorage(), deferInitialDecode: true)

    public init(storage: any SettingsPreferenceStorage, deferInitialDecode: Bool = false) {
        self.storage = storage
        if deferInitialDecode {
            self.storedObject = [:]
            self.document = SettingsPreferenceDocument()
            self.isHydrated = false
            self.hydrationTask = Task { @MainActor [weak self] in
                // Yield past Frame 0 layout before reading storage and decoding JSON off the main thread.
                await Task.yield()
                guard let self, !self.isHydrated else { return }
                let rawData = self.storage.loadData()
                let decoded = await Task.detached(priority: .userInitiated) {
                    let object = Self.decodeObject(rawData)
                    let doc = SettingsPreferenceDocument(jsonObject: object)
                    return SendableDecodedPreferencePayload(object: object, document: doc)
                }.value
                guard !self.isHydrated else { return }
                self.storedObject = decoded.object
                self.document = decoded.document
                self.isHydrated = true
            }
        } else {
            let object = Self.decodeObject(storage.loadData())
            self.storedObject = object
            self.document = SettingsPreferenceDocument(jsonObject: object)
            self.isHydrated = true
        }
    }

    /// Awaits completion of deferred initial hydration (no-op when already hydrated).
    public func waitUntilHydrated() async {
        if let task = hydrationTask {
            await task.value
        }
    }

    /// Hydrates synchronously before a write if the deferred background decode has not finished yet,
    /// ensuring an early `update(_:)` or cutover fill never clobbers persisted keys.
    private func ensureHydratedSynchronouslyIfNeeded() {
        guard !isHydrated else { return }
        hydrationTask?.cancel()
        hydrationTask = nil
        let object = Self.decodeObject(storage.loadData())
        storedObject = object
        document = SettingsPreferenceDocument(jsonObject: object)
        isHydrated = true
    }

    /// Reads the storage again after something else put it back (the end of Demo Mode).
    func reloadFromStorage() {
        hydrationTask?.cancel()
        hydrationTask = nil
        let object = Self.decodeObject(storage.loadData())
        storedObject = object
        document = SettingsPreferenceDocument(jsonObject: object)
        isHydrated = true
    }

    /// Applies `change` and saves the merged document. Keys this type does not know are kept.
    public func update(_ change: (inout SettingsPreferenceDocument) -> Void) {
        ensureHydratedSynchronouslyIfNeeded()
        var next = document
        change(&next)
        let object = next.merged(into: storedObject)
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return }
        storage.saveData(data)
        storedObject = object
        document = next
    }

    /// A missing or unreadable document loads as empty (RN falls back to defaults the same way).
    private nonisolated static func decodeObject(_ data: Data?) -> [String: Any] {
        guard let data, let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [:] }
        return object
    }

    /// Copies every top-level key of the JSON object [payload] that the document does not have, never touching a key
    /// it has (checked now, so a setting changed since the RN copy was read is kept), and saves. Used by the RN
    /// preferences cutover. Returns nil when [payload] is not a JSON object or the result cannot be saved.
    func fillMissingTopLevelKeys(fromJSON payload: String) -> (copied: Int, kept: Int)? {
        ensureHydratedSynchronouslyIfNeeded()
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

/// The two RN writers of the device's GOAT Bot selection. SettingsPreferences is the only writer of goat.preferences,
/// so the live client's reads (GoatBotDeviceSelection.read) always see the saved choice.
extension SettingsPreferences {
    /// RN useMobileGoatBotSession.ts:805 savePreferences({ goatBotRef }): the bot confirmed on its computer. A pick on
    /// that same computer then keeps the bot (RN mobileGoatBotSelection).
    public func saveGoatBot(_ ref: SettingsGoatBotRef) {
        update { $0.goatBotRef = ref }
    }

    /// RN switchBotComputer (useMobileGoatBotHomeSettings.ts:97-101): on hosts without Home claims, this device's bot
    /// answers on [environmentID] from now on. Claims move with changeBotSettingsHome instead.
    public func switchGoatBotComputer(to environmentID: String, homeSupported: Bool) {
        guard !homeSupported, !environmentID.isEmpty else { return }
        update { $0.goatBotEnvironmentId = environmentID }
    }
}
