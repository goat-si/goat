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

    /// Serializes Keychain read-check-update operations across instances in this process so
    /// concurrent saves/upgrades never downgrade an existing item's accessibility.
    private static let writeLock = NSLock()

    enum AccessibilitySaveAction: Equatable {
        /// Existing item already uses a `*ThisDeviceOnly` accessibility; update `kSecValueData`
        /// only without rewriting `kSecAttrAccessible` (preserves stronger cross-process attrs).
        case preserveExistingAttribute
        /// Existing item uses a known backup-able legacy accessibility; upgrade in-place to the
        /// corresponding `*ThisDeviceOnly` equivalent without weakening unlocked-only protection.
        case upgradeTo(String)
        /// Existing item's accessibility is missing or unrecognized; fail closed rather than
        /// risking weakening an unknown/stricter protection class.
        case failClosed
    }

    static func accessibilitySaveAction(forExistingAttr raw: String?) -> AccessibilitySaveAction {
        guard let raw else { return .failClosed }
        if raw == (kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
            || raw == (kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String)
            || raw == (kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly as String) {
            return .preserveExistingAttribute
        }
        if raw == (kSecAttrAccessibleWhenUnlocked as String) {
            return .upgradeTo(kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String)
        }
        if raw == (kSecAttrAccessibleAfterFirstUnlock as String) {
            return .upgradeTo(kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
        }
        return .failClosed
    }

    static func conditionalMatchQuery(base: [String: Any], expectedAttr: String) -> [String: Any] {
        var match = base
        match[kSecAttrAccessible as String] = expectedAttr
        return match
    }

    private var query: [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "si.goat.push-seal.v1",
            kSecAttrAccessGroup as String: accessGroup,
            kSecAttrSynchronizable as String: kCFBooleanFalse as Any,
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
            guard let items = found as? [[String: Any]] else { return nil }
            var decodedKeys: [SealedPushKey] = []
            decodedKeys.reserveCapacity(items.count)
            for item in items {
                guard let data = item[kSecValueData as String] as? Data,
                      let key = Self.decode(data),
                      !key.kid.isEmpty else {
                    // Fail closed on any malformed/corrupt record rather than treating keys as absent.
                    return nil
                }
                if case .upgradeTo = Self.accessibilitySaveAction(
                    forExistingAttr: item[kSecAttrAccessible as String] as? String
                ) {
                    upgradeAccessibilityOnly(kid: key.kid)
                }
                decodedKeys.append(key)
            }
            return decodedKeys
        case errSecItemNotFound: return []
        default: return nil
        }
    }

    func key(_ kid: String) -> SealedPushKey? {
        var q = query
        q[kSecAttrAccount as String] = kid
        q[kSecReturnData as String] = true
        q[kSecReturnAttributes as String] = true
        var found: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &found) == errSecSuccess,
              let dict = found as? [String: Any],
              let data = dict[kSecValueData as String] as? Data,
              let key = Self.decode(data), key.kid == kid else { return nil }
        if case .upgradeTo = Self.accessibilitySaveAction(
            forExistingAttr: dict[kSecAttrAccessible as String] as? String
        ) {
            upgradeAccessibilityOnly(kid: kid)
        }
        return key
    }

    func save(_ key: SealedPushKey) -> Bool {
        guard let data = try? JSONEncoder().encode(key) else { return false }
        return Self.writeLock.withLock {
            saveLocked(kid: key.kid, data: data, remainingAttempts: 3, observedExisting: false)
        }
    }

    private func saveLocked(
        kid: String,
        data: Data,
        remainingAttempts: Int,
        observedExisting: Bool
    ) -> Bool {
        guard remainingAttempts > 0 else { return false }
        var match = query
        match[kSecAttrAccount as String] = kid

        var lookup = match
        lookup[kSecReturnAttributes as String] = true
        lookup[kSecMatchLimit as String] = kSecMatchLimitOne
        var existing: CFTypeRef?
        let lookupStatus = SecItemCopyMatching(lookup as CFDictionary, &existing)

        switch lookupStatus {
        case errSecSuccess:
            guard let attrs = existing as? [String: Any],
                  let rawAttr = attrs[kSecAttrAccessible as String] as? String else { return false }
            switch Self.accessibilitySaveAction(forExistingAttr: rawAttr) {
            case .preserveExistingAttribute:
                // Update data only: never rewrite `kSecAttrAccessible` on an existing `*ThisDeviceOnly`
                // item, preserving `.whenUnlockedThisDeviceOnly` / `.whenPasscodeSetThisDeviceOnly`
                // even across concurrent processes.
                let updateAttrs: [String: Any] = [kSecValueData as String: data]
                let status = SecItemUpdate(match as CFDictionary, updateAttrs as CFDictionary)
                if status == errSecSuccess { return true }
                if status == errSecItemNotFound && remainingAttempts > 1 {
                    return saveLocked(
                        kid: kid, data: data, remainingAttempts: remainingAttempts - 1, observedExisting: true
                    )
                }
                return false
            case .upgradeTo(let target):
                // Conditional CAS on observed `rawAttr`: if another process strengthened or replaced
                // the item between lookup and update, `SecItemUpdate` returns `errSecItemNotFound`
                // and we re-read & retry without ever weakening the newer accessibility.
                let conditionalMatch = Self.conditionalMatchQuery(base: match, expectedAttr: rawAttr)
                let updateAttrs: [String: Any] = [
                    kSecValueData as String: data,
                    kSecAttrAccessible as String: target,
                ]
                let status = SecItemUpdate(conditionalMatch as CFDictionary, updateAttrs as CFDictionary)
                if status == errSecSuccess { return true }
                if status == errSecItemNotFound && remainingAttempts > 1 {
                    return saveLocked(
                        kid: kid, data: data, remainingAttempts: remainingAttempts - 1, observedExisting: true
                    )
                }
                return false
            case .failClosed:
                return false
            }
        case errSecItemNotFound:
            // If this save observed an existing item earlier and it vanished, a concurrent
            // `remove` won — abort rather than resurrecting the deleted key.
            guard !observedExisting else { return false }
            var add = match
            add[kSecValueData as String] = data
            add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
            let addStatus = SecItemAdd(add as CFDictionary, nil)
            if addStatus == errSecSuccess { return true }
            if addStatus == errSecDuplicateItem && remainingAttempts > 1 {
                return saveLocked(
                    kid: kid, data: data, remainingAttempts: remainingAttempts - 1, observedExisting: false
                )
            }
            return false
        default:
            // Fail closed when existing item's accessibility cannot be determined (e.g. locked).
            return false
        }
    }

    /// Re-reads the current accessibility inside `writeLock` and performs an atomic conditional
    /// accessibility-only `SecItemUpdate` (matching `kSecAttrAccessible == rawAttr`, never writing
    /// `kSecValueData`, never inserting). Retries on CAS conflict so a concurrent cross-process
    /// strengthening is never overwritten.
    private func upgradeAccessibilityOnly(kid: String) {
        Self.writeLock.withLock {
            var match = query
            match[kSecAttrAccount as String] = kid
            var lookup = match
            lookup[kSecReturnAttributes as String] = true
            lookup[kSecMatchLimit as String] = kSecMatchLimitOne

            for _ in 0..<3 {
                var existing: CFTypeRef?
                guard SecItemCopyMatching(lookup as CFDictionary, &existing) == errSecSuccess,
                      let attrs = existing as? [String: Any],
                      let rawAttr = attrs[kSecAttrAccessible as String] as? String,
                      case .upgradeTo(let target) = Self.accessibilitySaveAction(forExistingAttr: rawAttr)
                else {
                    return
                }
                let conditionalMatch = Self.conditionalMatchQuery(base: match, expectedAttr: rawAttr)
                let status = SecItemUpdate(
                    conditionalMatch as CFDictionary,
                    [kSecAttrAccessible as String: target] as CFDictionary
                )
                if status != errSecItemNotFound {
                    return
                }
            }
        }
    }

    func remove(_ kid: String) {
        Self.writeLock.withLock {
            var q = query
            q[kSecAttrAccount as String] = kid
            SecItemDelete(q as CFDictionary)
        }
    }

    private static func decode(_ data: Data) -> SealedPushKey? { try? JSONDecoder().decode(SealedPushKey.self, from: data) }
}

/// Where the app and its extension keep what they share.
struct SealedPushStorage: Sendable {
    let keys: any SealedPushKeyStoring
    let ledgers: SealedPushLedgerStore
    let receipts: ApprovalAlertReceiptLedger
    /// App Group defaults, holding the lock-screen setting for the extension.
    let defaultsSuite: String

    /// Nil without the App Group.
    init?(appGroup: String, keychainGroup: String) {
        guard let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup) else { return nil }
        let dir = container.appendingPathComponent("PushSeal", isDirectory: true)
        self.init(keys: SealedPushKeychain(accessGroup: keychainGroup),
                  ledgers: SealedPushLedgerStore(directory: dir),
                  receipts: ApprovalAlertReceiptLedger(directory: dir),
                  defaultsSuite: appGroup)
    }

    init(keys: any SealedPushKeyStoring, ledgers: SealedPushLedgerStore, receipts: ApprovalAlertReceiptLedger = ApprovalAlertReceiptLedger(inMemory: true), defaultsSuite: String) {
        self.keys = keys
        self.ledgers = ledgers
        self.receipts = receipts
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
