import Foundation
import Security

/// Race-safe, non-destructive Keychain accessibility upgrade helper (P1-7).
///
/// Guarantees:
/// 1. All reads seamlessly accept existing local items regardless of prior accessibility attribute
///    (`.whenUnlocked`, `.afterFirstUnlock`, `.whenUnlockedThisDeviceOnly`, `.afterFirstUnlockThisDeviceOnly`).
/// 2. Upgrades non-`ThisDeviceOnly` items in-place via accessibility-only `SecItemUpdate`
///    (`backend.updateAccessibility`, NEVER writing `kSecValueData` and NEVER calling `SecItemAdd`),
///    so concurrent credential rotations are preserved and concurrent deletions are never resurrected.
/// 3. Strictly preserves unlocked-only protection: `.whenUnlocked` upgrades to
///    `.whenUnlockedThisDeviceOnly` (never downgraded to `.afterFirstUnlockThisDeviceOnly`), and
///    subsequent upserts preserve the strongest existing accessibility under serialization.
/// 4. Operates strictly on local non-synchronizable items (`kSecAttrSynchronizable = false`),
///    avoiding `errSecParam` sync+ThisDeviceOnly conflicts and sign-out resurrection.
public final class KeychainAccessibilityMigrator: @unchecked Sendable {
    /// Process-wide lock shared across ALL `KeychainAccessibilityMigrator` instances (multiple
    /// `NativePairedMachineStore`, `MobileCloudVault`, and `LegacyExpoSecureStoreReader` instances)
    /// paired with conditional `kSecAttrAccessible` CAS updates for cross-process safety.
    private static let processLock = NSLock()
    private static let maxConflictRetries = 3

    public init() {}

    /// Reads an item with its current accessibility attribute and, if non-`ThisDeviceOnly`,
    /// performs a non-destructive conditional accessibility-only in-place upgrade without ever
    /// losing the key or weakening a concurrently strengthened accessibility. Re-reads after an
    /// upgrade so concurrent rotations or deletions are reflected rather than returning stale data.
    public func readAndUpgradeIfNeeded(
        backend: any KeychainStorageBackend,
        query: LegacyKeychainLookupQuery
    ) -> KeychainLookupOutcome {
        Self.processLock.withLock {
            switch backend.copyMatchingWithAttributes(query) {
            case .found(let record):
                if let current = record.accessibility, !current.isThisDeviceOnly {
                    let status = Self.upgradeExistingLocked(
                        backend: backend,
                        query: query,
                        minimumAccessibility: current.upgradedToThisDeviceOnly
                    )
                    if status == errSecItemNotFound {
                        return .notFound
                    }
                    if status != errSecSuccess {
                        GoatCoreLog.warning(
                            "Keychain accessibility upgrade deferred for service=\(query.service) OSStatus=\(status)"
                        )
                        return .found(record.data)
                    }
                    // Re-read post-upgrade so concurrent rotations or deletions are observed.
                    switch backend.copyMatchingWithAttributes(query) {
                    case .found(let fresh):
                        return .found(fresh.data)
                    case .notFound:
                        return .notFound
                    case .interactionNotAllowed, .osError:
                        return .found(record.data)
                    }
                }
                return .found(record.data)
            case .notFound:
                return .notFound
            case .interactionNotAllowed:
                return .interactionNotAllowed
            case .osError(let status):
                return .osError(status)
            }
        }
    }

    /// Upserts an item while preserving the strongest existing accessibility across both
    /// in-process instances (`processLock`) and cross-process writers (conditional CAS on
    /// `kSecAttrAccessible` with bounded re-read retry, and data-only updates for existing
    /// `*ThisDeviceOnly` items). Never resurrects an item deleted concurrently after being observed.
    public func upsertPreservingStrongestAccessibility(
        backend: any KeychainStorageBackend,
        item: NativeKeychainWriteItem
    ) -> OSStatus {
        Self.processLock.withLock {
            let logicalKey = String(decoding: item.accountData, as: UTF8.self)
            let query = LegacyKeychainLookupQuery(
                service: item.service,
                logicalKey: logicalKey,
                accessGroup: item.accessGroup
            )
            let targetMin = item.accessibility.upgradedToThisDeviceOnly
            var observedExisting = false

            for _ in 0..<Self.maxConflictRetries {
                switch backend.copyMatchingWithAttributes(query) {
                case .found(let existing):
                    observedExisting = true
                    guard let existingAcc = existing.accessibility else {
                        if backend.supportsAccessibilityAttributes {
                            // Fail closed on production/attribute-aware backends if accessibility
                            // is missing/unrecognized rather than overwriting a stricter class.
                            return errSecParam
                        }
                        // Minimal test mocks that only implement `copyMatching` report nil.
                        return backend.upsert(NativeKeychainWriteItem(
                            service: item.service,
                            logicalKey: logicalKey,
                            valueData: item.valueData,
                            accessGroup: item.accessGroup,
                            accessibility: targetMin
                        ))
                    }
                    let effective = KeychainAccessibility.stronger(existing: existingAcc, target: targetMin)
                    let status: OSStatus
                    if existingAcc.isThisDeviceOnly && effective == existingAcc {
                        // Already `*ThisDeviceOnly` and at least as strong as `targetMin`: update
                        // ONLY `kSecValueData` so a concurrent cross-process strengthening is never
                        // overwritten by a stale `kSecAttrAccessible`.
                        status = backend.updateDataConditional(
                            query,
                            expectedAccessibility: nil,
                            valueData: item.valueData,
                            newAccessibility: nil
                        )
                    } else {
                        // Conditional CAS on `existingAcc`: fails with `errSecItemNotFound` if
                        // another process changed accessibility concurrently, triggering re-read.
                        status = backend.updateDataConditional(
                            query,
                            expectedAccessibility: existingAcc,
                            valueData: item.valueData,
                            newAccessibility: effective
                        )
                    }
                    if status != errSecItemNotFound {
                        return status
                    }
                case .notFound:
                    // If the item existed earlier in this call and vanished, a concurrent delete
                    // won — never resurrect the deleted credential with `addIfAbsent`.
                    if observedExisting {
                        return errSecItemNotFound
                    }
                    let status = backend.addIfAbsent(NativeKeychainWriteItem(
                        service: item.service,
                        logicalKey: logicalKey,
                        valueData: item.valueData,
                        accessGroup: item.accessGroup,
                        accessibility: targetMin
                    ))
                    if status != errSecDuplicateItem {
                        return status
                    }
                case .interactionNotAllowed:
                    return errSecInteractionNotAllowed
                case .osError(let status):
                    return status
                }
            }
            return errSecInteractionRequired
        }
    }

    /// Serializes deletion under `processLock` so in-process deletes coordinate cleanly with
    /// concurrent reads, upgrades, and upserts.
    @discardableResult
    public func delete(
        backend: any KeychainStorageBackend,
        query: LegacyKeychainLookupQuery
    ) -> OSStatus {
        Self.processLock.withLock {
            backend.delete(query)
        }
    }

    /// Upgrades an already-present native item's accessibility in-place if needed (conditional
    /// accessibility-only `SecItemUpdate`, zero `kSecValueData`, zero `SecItemAdd`).
    @discardableResult
    public func upgradeExistingIfNeeded(
        backend: any KeychainStorageBackend,
        query: LegacyKeychainLookupQuery,
        minimumAccessibility: KeychainAccessibility
    ) -> OSStatus {
        Self.processLock.withLock {
            Self.upgradeExistingLocked(
                backend: backend,
                query: query,
                minimumAccessibility: minimumAccessibility
            )
        }
    }

    private static func upgradeExistingLocked(
        backend: any KeychainStorageBackend,
        query: LegacyKeychainLookupQuery,
        minimumAccessibility: KeychainAccessibility
    ) -> OSStatus {
        for _ in 0..<Self.maxConflictRetries {
            switch backend.copyMatchingWithAttributes(query) {
            case .found(let record):
                guard let current = record.accessibility else {
                    return backend.supportsAccessibilityAttributes ? errSecParam : errSecSuccess
                }
                let target = KeychainAccessibility.stronger(
                    existing: current,
                    target: minimumAccessibility
                )
                guard current != target else { return errSecSuccess }
                let status = backend.updateAccessibility(
                    query,
                    expectedAccessibility: current,
                    to: target
                )
                if status != errSecItemNotFound {
                    return status
                }
            case .notFound:
                return errSecItemNotFound
            case .interactionNotAllowed:
                return errSecInteractionNotAllowed
            case .osError(let status):
                return status
            }
        }
        return errSecInteractionRequired
    }
}
