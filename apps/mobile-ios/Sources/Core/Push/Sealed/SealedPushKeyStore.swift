import Foundation
import Security

protocol SealedPushKeyStoring: Sendable {
    /// Nil when the keys cannot be read, as before the first unlock after a restart.
    func all() -> [SealedPushKey]?
    func key(_ kid: String) -> SealedPushKey?
    func save(_ key: SealedPushKey) -> Bool
    func remove(_ kid: String)
}

/// Keys in the keychain group the app shares with its extension: readable while the phone is locked, on this device
/// only, never in a backup.
struct SealedPushKeychain: SealedPushKeyStoring {
    let accessGroup: String

    private var query: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "si.goat.push-seal.v1",
            kSecAttrAccessGroup as String: accessGroup,
        ]
    }

    func all() -> [SealedPushKey]? {
        var q = query
        q[kSecMatchLimit as String] = kSecMatchLimitAll
        q[kSecReturnData as String] = true
        q[kSecReturnAttributes as String] = true
        var found: CFTypeRef?
        switch SecItemCopyMatching(q as CFDictionary, &found) {
        case errSecSuccess:
            let items = found as? [[String: Any]] ?? []
            return items.compactMap { ($0[kSecValueData as String] as? Data).flatMap(Self.decode) }
        case errSecItemNotFound: return []
        default: return nil
        }
    }

    func key(_ kid: String) -> SealedPushKey? {
        var q = query
        q[kSecAttrAccount as String] = kid
        q[kSecReturnData as String] = true
        var found: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &found) == errSecSuccess, let data = found as? Data,
              let key = Self.decode(data), key.kid == kid else { return nil }
        return key
    }

    func save(_ key: SealedPushKey) -> Bool {
        guard let data = try? JSONEncoder().encode(key) else { return false }
        var q = query
        q[kSecAttrAccount as String] = key.kid
        SecItemDelete(q as CFDictionary)
        q[kSecValueData as String] = data
        q[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        q[kSecAttrSynchronizable as String] = false
        return SecItemAdd(q as CFDictionary, nil) == errSecSuccess
    }

    func remove(_ kid: String) {
        var q = query
        q[kSecAttrAccount as String] = kid
        SecItemDelete(q as CFDictionary)
    }

    private static func decode(_ data: Data) -> SealedPushKey? { try? JSONDecoder().decode(SealedPushKey.self, from: data) }
}

/// Where the app and its extension keep what they share.
struct SealedPushStorage: Sendable {
    let keys: any SealedPushKeyStoring
    let ledgers: SealedPushLedgerStore
    /// App Group defaults, holding the lock-screen setting for the extension.
    let defaultsSuite: String

    /// Nil without the App Group.
    init?(appGroup: String, keychainGroup: String) {
        guard let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup) else { return nil }
        self.init(keys: SealedPushKeychain(accessGroup: keychainGroup),
                  ledgers: SealedPushLedgerStore(directory: container.appendingPathComponent("PushSeal", isDirectory: true)),
                  defaultsSuite: appGroup)
    }

    init(keys: any SealedPushKeyStoring, ledgers: SealedPushLedgerStore, defaultsSuite: String) {
        self.keys = keys
        self.ledgers = ledgers
        self.defaultsSuite = defaultsSuite
    }

    /// The extension's own, from its Info.plist.
    static func ofBundle(_ info: [String: Any]?) -> SealedPushStorage? {
        guard let group = info?["GOATAppGroupIdentifier"] as? String, let keychain = info?["GOATKeychainAccessGroup"] as? String else { return nil }
        return SealedPushStorage(appGroup: group, keychainGroup: keychain)
    }

    private static let privacyKey = "goat.push-seal.privacy"

    /// How much an alert may show. Unknown or unset shows the least.
    var privacy: SealedPushPrivacy {
        get { UserDefaults(suiteName: defaultsSuite)?.string(forKey: Self.privacyKey).flatMap(SealedPushPrivacy.init(rawValue:)) ?? .generic }
        nonmutating set { UserDefaults(suiteName: defaultsSuite)?.set(newValue.rawValue, forKey: Self.privacyKey) }
    }
}

enum SealedPushPrivacy: String, Sendable {
    case generic, title, full
}
