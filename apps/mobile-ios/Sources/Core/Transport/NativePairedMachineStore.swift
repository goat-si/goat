import Foundation

/// Persisted paired machine descriptor stored in native Keychain (`si.goat.goat2.native.secure-store.v1`)
/// for zero-loss reconnect across app launches.
public struct PersistedPairedMachineRecord: Codable, Sendable, Equatable {
    public let environmentID: String
    public let nodeID: String
    public let displayName: String
    public let remoteNoisePubB64: String
    public let relays: [String]
    public let direct: [String]
    public let hostAddress: String
    public let routeKindRaw: String
    /// Optional Keychain key reference holding this machine's per-machine Noise private key
    /// (e.g. `goat.pen.key.<publicKey>` or `goat.mobile.cloud.noiseKey.v1` from RN cutover).
    /// When `nil`, falls back to the native single-identity key (`goat.secret.phone-identity.v1`).
    public let phoneKeyRef: String?

    public init(
        environmentID: String,
        nodeID: String,
        displayName: String,
        remoteNoisePubB64: String,
        relays: [String],
        direct: [String],
        hostAddress: String,
        routeKindRaw: String,
        phoneKeyRef: String? = nil
    ) {
        self.environmentID = environmentID
        self.nodeID = nodeID
        self.displayName = displayName
        self.remoteNoisePubB64 = remoteNoisePubB64
        self.relays = relays
        self.direct = direct
        self.hostAddress = hostAddress
        self.routeKindRaw = routeKindRaw
        self.phoneKeyRef = phoneKeyRef
    }

    public func toMachineSummary(
        status: MachineConnectionStatus,
        activeThreadCount: Int,
        waitingCount: Int? = nil,
        runningCount: Int? = nil
    ) -> MachineSummary {
        let route = ConnectionRouteKind(rawValue: routeKindRaw) ?? .penRelay
        return MachineSummary(
            id: environmentID,
            name: displayName,
            transportLabel: route.rawValue,
            status: status,
            activeThreadCount: activeThreadCount,
            routeKind: route,
            hostAddress: hostAddress,
            waitingCount: waitingCount,
            runningCount: runningCount
        )
    }
}

/// Persists native phone Noise identity and paired machine catalog using `KeychainStorageBackend`.
///
/// Mirrors `MobileCloudKeychainStorage` for `errSecMissingEntitlement` (`-34018`): when an explicit
/// `accessGroup` returns `-34018`, retries once against the app's default entitled Keychain access
/// group (`accessGroup: nil`). Insert-only hydration (`savePairedMachinesIfAbsent`,
/// `saveActiveMachineIDIfAbsent`), per-machine Noise key persistence (`savePhoneNoiseKeyB64(_:forKeyRef:)`),
/// key deletion (`deletePhoneNoiseKey(forKeyRef:)`), and key presence lookup (`persistedMachinesKeyLookup`)
/// fail closed on persistent Keychain failures (`-34018`, `errSecInteractionNotAllowed`, etc.).
public final class NativePairedMachineStore: @unchecked Sendable {
    private static let nativeMachinesKey = "goat.native.ios.paired-machines.v1"
    private static let nativeActiveMachineKey = "goat.native.ios.active-machine-id.v1"

    private let backend: any KeychainStorageBackend
    private let accessGroup: String?
    private let service: String
    private let cacheLock = NSLock()
    private var memoryCache: [String: String] = [:]
    private var usedDefaultAccessGroupFallback = false
    private var lastKeychainWriteStatus: OSStatus = errSecSuccess

    public init(
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend(),
        accessGroup: String? = nil,
        service: String = LegacyExpoSecureStoreReader.defaultNativeService
    ) {
        let trimmed = accessGroup?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.backend = backend
        self.accessGroup = (trimmed?.isEmpty == false) ? trimmed : nil
        self.service = service
    }

    var keychainBackend: any KeychainStorageBackend { backend }

    public var isUsingDefaultAccessGroupFallback: Bool {
        cacheLock.withLock { usedDefaultAccessGroupFallback }
    }

    public var lastWriteStatus: OSStatus {
        cacheLock.withLock { lastKeychainWriteStatus }
    }

    private func preferredGroup() -> String? {
        cacheLock.withLock { usedDefaultAccessGroupFallback ? nil : accessGroup }
    }

    private func markDefaultGroupFallback() {
        cacheLock.withLock { usedDefaultAccessGroupFallback = true }
    }

    private func copyMatchingWithEntitlementFallback(forKey key: String) -> KeychainLookupOutcome {
        let initialGroup = preferredGroup()
        let first = backend.copyMatching(
            LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: initialGroup)
        )
        if case .osError(errSecMissingEntitlement) = first, initialGroup != nil {
            markDefaultGroupFallback()
            GoatCoreLog.warning("NativePairedMachineStore read fell back to default access group after OSStatus=\(errSecMissingEntitlement)")
            return backend.copyMatching(
                LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: nil)
            )
        }
        return first
    }

    private func upsertWithEntitlementFallback(
        forKey key: String,
        valueData: Data,
        accessibility: KeychainAccessibility
    ) -> OSStatus {
        let initialGroup = preferredGroup()
        var status = backend.upsert(
            NativeKeychainWriteItem(
                service: service,
                logicalKey: key,
                valueData: valueData,
                accessGroup: initialGroup,
                accessibility: accessibility
            )
        )
        if status == errSecMissingEntitlement, initialGroup != nil {
            markDefaultGroupFallback()
            GoatCoreLog.warning("NativePairedMachineStore write fell back to default access group after OSStatus=\(errSecMissingEntitlement)")
            status = backend.upsert(
                NativeKeychainWriteItem(
                    service: service,
                    logicalKey: key,
                    valueData: valueData,
                    accessGroup: nil,
                    accessibility: accessibility
                )
            )
        }
        cacheLock.withLock { lastKeychainWriteStatus = status }
        return status
    }

    private func addIfAbsentWithEntitlementFallback(
        forKey key: String,
        valueData: Data,
        accessibility: KeychainAccessibility
    ) -> OSStatus {
        let initialGroup = preferredGroup()
        var status = backend.addIfAbsent(
            NativeKeychainWriteItem(
                service: service,
                logicalKey: key,
                valueData: valueData,
                accessGroup: initialGroup,
                accessibility: accessibility
            )
        )
        if status == errSecMissingEntitlement, initialGroup != nil {
            markDefaultGroupFallback()
            GoatCoreLog.warning("NativePairedMachineStore addIfAbsent fell back to default access group after OSStatus=\(errSecMissingEntitlement)")
            status = backend.addIfAbsent(
                NativeKeychainWriteItem(
                    service: service,
                    logicalKey: key,
                    valueData: valueData,
                    accessGroup: nil,
                    accessibility: accessibility
                )
            )
        }
        cacheLock.withLock { lastKeychainWriteStatus = status }
        return status
    }

    public func loadPhoneNoiseKeyB64() -> String? {
        guard let raw = readString(forKey: LegacyExpoSecureStoreKeys.phoneIdentityV1), !raw.isEmpty else {
            return nil
        }
        // Handle both raw base64 noise key or JSON `{ "noiseKeyB64": "..." }` written by RN cutover.
        if raw.hasPrefix("{"),
           let obj = LiveGoatCoreClientProjections.parseJSONObject(raw),
           let key = (obj["noiseKeyB64"] as? String) ?? (obj["noiseKey"] as? String),
           !key.isEmpty {
            return key
        }
        return raw
    }

    public func savePhoneNoiseKeyB64(_ noiseKeyB64: String) {
        writeString(noiseKeyB64, forKey: LegacyExpoSecureStoreKeys.phoneIdentityV1)
    }

    public func loadPhoneNoiseKeyB64(forKeyRef keyRef: String) -> String? {
        guard let raw = readMigratedString(forKey: keyRef) else {
            return nil
        }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    @discardableResult
    public func savePhoneNoiseKeyB64(
        _ noiseKeyB64: String,
        forKeyRef keyRef: String,
        accessibility: KeychainAccessibility = .whenUnlockedThisDeviceOnly
    ) -> Bool {
        let trimmedKey = noiseKeyB64.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedRef = keyRef.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedKey.isEmpty, !trimmedRef.isEmpty else { return false }
        let status = upsertWithEntitlementFallback(
            forKey: trimmedRef,
            valueData: Data(trimmedKey.utf8),
            accessibility: accessibility
        )
        if status == errSecSuccess {
            cacheLock.withLock { memoryCache[trimmedRef] = trimmedKey }
            return true
        }
        GoatCoreLog.warning("Keychain upsert for \(trimmedRef) failed closed with OSStatus=\(status)")
        return false
    }

    @discardableResult
    public func deletePhoneNoiseKey(forKeyRef keyRef: String) -> Bool {
        let trimmedRef = keyRef.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRef.isEmpty else { return false }
        if let group = accessGroup {
            let explicitStatus = backend.delete(
                LegacyKeychainLookupQuery(service: service, logicalKey: trimmedRef, accessGroup: group)
            )
            if explicitStatus == errSecMissingEntitlement {
                markDefaultGroupFallback()
            } else if explicitStatus != errSecSuccess && explicitStatus != errSecItemNotFound {
                GoatCoreLog.warning("Keychain delete for \(trimmedRef) failed closed with OSStatus=\(explicitStatus)")
                return false
            }
        }
        let defaultStatus = backend.delete(
            LegacyKeychainLookupQuery(service: service, logicalKey: trimmedRef, accessGroup: nil)
        )
        guard defaultStatus == errSecSuccess || defaultStatus == errSecItemNotFound else {
            GoatCoreLog.warning("Keychain default-group delete for \(trimmedRef) failed closed with OSStatus=\(defaultStatus)")
            return false
        }
        cacheLock.withLock { _ = memoryCache.removeValue(forKey: trimmedRef) }
        return true
    }

    public func readMigratedString(forKey key: String) -> String? {
        guard let raw = readString(forKey: key),
              !raw.isEmpty,
              raw != LegacyExpoSecureStoreKeys.removedStorageTombstone else {
            return nil
        }
        return raw
    }

    public func persistedMachinesKeyLookup() -> KeychainLookupOutcome {
        if let cached = cacheLock.withLock({ memoryCache[Self.nativeMachinesKey] }) {
            return .found(Data(cached.utf8))
        }
        let outcome = copyMatchingWithEntitlementFallback(forKey: Self.nativeMachinesKey)
        if case .found(let data) = outcome, let text = String(data: data, encoding: .utf8) {
            cacheLock.withLock { memoryCache[Self.nativeMachinesKey] = text }
        }
        return outcome
    }

    public func hasPersistedMachinesEntry() -> Bool {
        if case .found = persistedMachinesKeyLookup() {
            return true
        }
        return false
    }

    public func loadPairedMachines() -> [PersistedPairedMachineRecord] {
        guard let raw = readString(forKey: Self.nativeMachinesKey),
              let data = raw.data(using: .utf8),
              let decoded = try? JSONDecoder().decode([PersistedPairedMachineRecord].self, from: data) else {
            return []
        }
        return decoded
    }

    public func savePairedMachines(_ machines: [PersistedPairedMachineRecord]) {
        guard let data = try? JSONEncoder().encode(machines),
              let raw = String(data: data, encoding: .utf8) else {
            return
        }
        writeString(raw, forKey: Self.nativeMachinesKey)
    }

    @discardableResult
    public func savePairedMachinesIfAbsent(_ machines: [PersistedPairedMachineRecord]) -> Bool {
        guard let data = try? JSONEncoder().encode(machines),
              let raw = String(data: data, encoding: .utf8) else {
            return false
        }
        return writeStringIfAbsent(raw, forKey: Self.nativeMachinesKey)
    }

    public func loadActiveMachineID() -> String? {
        guard let raw = readString(forKey: Self.nativeActiveMachineKey) else {
            return nil
        }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    public func saveActiveMachineID(_ environmentID: String?) {
        let trimmed = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if trimmed.isEmpty {
            cacheLock.withLock { _ = memoryCache.removeValue(forKey: Self.nativeActiveMachineKey) }
            if let group = accessGroup {
                _ = backend.delete(
                    LegacyKeychainLookupQuery(service: service, logicalKey: Self.nativeActiveMachineKey, accessGroup: group)
                )
            }
            _ = backend.delete(
                LegacyKeychainLookupQuery(service: service, logicalKey: Self.nativeActiveMachineKey, accessGroup: nil)
            )
            return
        }
        writeString(trimmed, forKey: Self.nativeActiveMachineKey)
    }

    @discardableResult
    public func saveActiveMachineIDIfAbsent(_ environmentID: String) -> Bool {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        return writeStringIfAbsent(trimmed, forKey: Self.nativeActiveMachineKey)
    }

    private func readString(forKey key: String) -> String? {
        if let cached = cacheLock.withLock({ memoryCache[key] }), !cached.isEmpty {
            return cached
        }
        guard case .found(let data) = copyMatchingWithEntitlementFallback(forKey: key),
              let text = String(data: data, encoding: .utf8) else {
            return nil
        }
        cacheLock.withLock { memoryCache[key] = text }
        return text
    }

    private func writeString(_ value: String, forKey key: String) {
        let status = upsertWithEntitlementFallback(
            forKey: key,
            valueData: Data(value.utf8),
            accessibility: .afterFirstUnlock
        )
        if status == errSecSuccess {
            cacheLock.withLock { memoryCache[key] = value }
            return
        }
        // Keep the paired identity consistent for the current simulator session when -34018 occurs
        // on the default group so `openManagedSocket` reuses the exact Noise key paired with the host
        // (`M3IntiOSE2EFixesTests`), while recording `lastWriteStatus` for fail-closed callers.
        if status == errSecMissingEntitlement {
            cacheLock.withLock { memoryCache[key] = value }
            GoatCoreLog.warning("Keychain upsert for \(key) returned OSStatus=\(status); retained in memory cache for session")
        } else {
            GoatCoreLog.warning("Keychain upsert for \(key) failed closed with OSStatus=\(status)")
        }
    }

    private func writeStringIfAbsent(_ value: String, forKey key: String) -> Bool {
        let status = addIfAbsentWithEntitlementFallback(
            forKey: key,
            valueData: Data(value.utf8),
            accessibility: .afterFirstUnlock
        )
        if status == errSecSuccess {
            cacheLock.withLock { memoryCache[key] = value }
            return true
        }
        if status == errSecDuplicateItem {
            return false
        }
        // Fail closed on persistent `-34018`, `errSecInteractionNotAllowed`, or any other OSStatus:
        // never poison `memoryCache` or falsely report `didPersist == true`.
        GoatCoreLog.warning("Keychain addIfAbsent for \(key) failed closed with OSStatus=\(status)")
        return false
    }
}
