import Foundation

public extension Notification.Name {
    /// Posted whenever `SettingsMachineDeviceOverridesStore` changes disabled hosts, custom direct
    /// addresses, or selected Hub so live transport enforces overrides immediately (`seq 755 P0-2`).
    static let goatMachineDeviceOverridesDidChange = Notification.Name("si.goat.native.machineDeviceOverridesDidChange")
}

/// Kind of phone-local machine override mutation broadcast over `.goatMachineDeviceOverridesDidChange`.
public enum MachineDeviceOverridesChangeKind: String, Sendable, Equatable {
    case enabled
    case directAddresses
    case selectedHub
    case forget
}

/// Thread-safe, value-type snapshot of phone-local Paired Hosts overrides consumed by
/// `NativePairedMachineStore`, `LiveMobileSocketGovernor`, and `LiveGoatCoreClient`.
public struct MachineDeviceOverridesSnapshot: Sendable, Equatable {
    public let disabledEnvironmentIDs: Set<String>
    public let customDirectAddressesByEnv: [String: [String]]
    public let selectedHubID: String?

    public static let empty = MachineDeviceOverridesSnapshot(
        disabledEnvironmentIDs: [],
        customDirectAddressesByEnv: [:],
        selectedHubID: nil
    )

    public init(
        disabledEnvironmentIDs: Set<String>,
        customDirectAddressesByEnv: [String: [String]],
        selectedHubID: String?
    ) {
        self.disabledEnvironmentIDs = disabledEnvironmentIDs
        self.customDirectAddressesByEnv = customDirectAddressesByEnv
        let trimmed = selectedHubID?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.selectedHubID = (trimmed?.isEmpty == false) ? trimmed : nil
    }

    public func isDisabled(_ environmentID: String) -> Bool {
        disabledEnvironmentIDs.contains(environmentID)
    }

    public func customDirectAddresses(for environmentID: String) -> [String] {
        customDirectAddressesByEnv[environmentID] ?? []
    }

    /// Prepends user-added custom direct addresses ahead of existing direct endpoints with
    /// case-insensitive deduplication so user LAN/Tailnet overrides are dialed first.
    public func mergedDirectAddresses(for environmentID: String, existing: [String]) -> [String] {
        let custom = customDirectAddresses(for: environmentID)
        var seen = Set<String>()
        var merged: [String] = []
        merged.reserveCapacity(custom.count + existing.count)
        for raw in custom + existing {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            if seen.insert(trimmed.lowercased()).inserted {
                merged.append(trimmed)
            }
        }
        return merged
    }

    /// Infers route kind when direct addresses are present, upgrading relay-only records when
    /// the user adds custom LAN or Tailnet direct hints.
    public func inferredRouteKindRaw(for direct: [String], fallbackRaw: String) -> String {
        guard !direct.isEmpty else { return fallbackRaw }
        if direct.contains(where: Self.isTailnetAddress) {
            return ConnectionRouteKind.tailscaleDirect.rawValue
        }
        if fallbackRaw == ConnectionRouteKind.penRelay.rawValue || fallbackRaw.isEmpty {
            return ConnectionRouteKind.directLAN.rawValue
        }
        return fallbackRaw
    }

    private static func isTailnetAddress(_ address: String) -> Bool {
        let lower = address.lowercased()
        if lower.hasPrefix("[fd7a:115c:a1e0:") || lower.contains(".ts.net") { return true }
        if lower.hasPrefix("100.") {
            let parts = lower.split(separator: ".")
            if parts.count >= 2, let second = Int(parts[1]), (64...127).contains(second) { return true }
        }
        return false
    }
}

/// Non-isolated, thread-safe reader backing `SettingsMachineDeviceOverridesStore` so transport
/// components read overrides synchronously without hopping onto `@MainActor`.
public final class MachineDeviceOverridesSource: @unchecked Sendable {
    public static let defaultKeyPrefix = "goat.native.ios.machines.v1."
    public static let shared = MachineDeviceOverridesSource(defaults: .standard, keyPrefix: defaultKeyPrefix)

    private struct StoredAddress: Codable, Equatable {
        let id: String
        let address: String
        let subtitle: String
    }

    public let keyPrefix: String
    private let defaults: UserDefaults
    public let notificationCenter: NotificationCenter

    public init(
        defaults: UserDefaults = .standard,
        keyPrefix: String = MachineDeviceOverridesSource.defaultKeyPrefix,
        notificationCenter: NotificationCenter = .default
    ) {
        self.defaults = defaults
        self.keyPrefix = keyPrefix
        self.notificationCenter = notificationCenter
    }

    var disabledKey: String { keyPrefix + "disabled" }
    var addressesKey: String { keyPrefix + "directAddresses" }
    var hubKey: String { keyPrefix + "selectedHubId" }

    public func snapshot() -> MachineDeviceOverridesSnapshot {
        let disabled = Set((defaults.stringArray(forKey: disabledKey) ?? []).compactMap { raw -> String? in
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        })
        var addressesByEnv: [String: [String]] = [:]
        if let data = defaults.data(forKey: addressesKey),
           let decoded = try? JSONDecoder().decode([String: [StoredAddress]].self, from: data) {
            for (envID, rows) in decoded {
                let cleaned = rows.compactMap { row -> String? in
                    let trimmed = row.address.trimmingCharacters(in: .whitespacesAndNewlines)
                    return trimmed.isEmpty ? nil : trimmed
                }
                if !cleaned.isEmpty { addressesByEnv[envID] = cleaned }
            }
        }
        let rawHub = defaults.string(forKey: hubKey)?.trimmingCharacters(in: .whitespacesAndNewlines)
        return MachineDeviceOverridesSnapshot(
            disabledEnvironmentIDs: disabled,
            customDirectAddressesByEnv: addressesByEnv,
            selectedHubID: (rawHub?.isEmpty == false) ? rawHub : nil
        )
    }

    /// Registers a notification observer filtered to this source's `keyPrefix` and dispatches
    /// mutations onto `queue`. Caller owns removing the returned token on `notificationCenter`.
    public func observeChanges(
        on queue: DispatchQueue,
        handler: @escaping @Sendable (_ kind: MachineDeviceOverridesChangeKind?, _ environmentID: String?) -> Void
    ) -> any NSObjectProtocol {
        let expectedPrefix = keyPrefix
        return notificationCenter.addObserver(
            forName: .goatMachineDeviceOverridesDidChange,
            object: nil,
            queue: nil
        ) { notification in
            if let postedPrefix = notification.userInfo?["keyPrefix"] as? String,
               postedPrefix != expectedPrefix {
                return
            }
            let kind = (notification.userInfo?["changeKind"] as? String)
                .flatMap(MachineDeviceOverridesChangeKind.init(rawValue:))
            let envID = notification.userInfo?["environmentID"] as? String
            queue.async {
                handler(kind, envID)
            }
        }
    }
}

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

    func named(_ name: String) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: environmentID, nodeID: nodeID, displayName: name, remoteNoisePubB64: remoteNoisePubB64, relays: relays,
            direct: direct, hostAddress: hostAddress, routeKindRaw: routeKindRaw, phoneKeyRef: phoneKeyRef
        )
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
    private let accessibilityMigrator = KeychainAccessibilityMigrator()
    private let accessGroup: String?
    private let service: String
    public let overridesSource: MachineDeviceOverridesSource
    private let cacheLock = NSLock()
    private var memoryCache: [String: String] = [:]
    private var usedDefaultAccessGroupFallback = false
    private var lastKeychainWriteStatus: OSStatus = errSecSuccess

    /// Whether the client knows what the Keychain's machine list holds. After a failed startup read it does not, and
    /// writing only its own machines would erase the saved ones.
    private enum StoredListKnowledge { case known, unread, protecting([PersistedPairedMachineRecord]) }
    private var storedList: StoredListKnowledge = .known

    public init(
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend(),
        accessGroup: String? = nil,
        service: String = LegacyExpoSecureStoreReader.defaultNativeService,
        overridesSource: MachineDeviceOverridesSource = .shared
    ) {
        let trimmed = accessGroup?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.backend = backend
        self.accessGroup = (trimmed?.isEmpty == false) ? trimmed : nil
        self.service = service
        self.overridesSource = overridesSource
    }

    /// Reads the latest phone-local overrides snapshot (disabled hosts, custom direct addresses, stored Hub).
    public func currentOverrides() -> MachineDeviceOverridesSnapshot {
        overridesSource.snapshot()
    }

    /// True when `environmentID` is not disabled in `SettingsMachineDeviceOverridesStore`.
    public func isMachineEnabled(_ environmentID: String) -> Bool {
        !overridesSource.snapshot().isDisabled(environmentID)
    }

    /// Stored Hub environment ID from phone-local overrides (`storedHubId`), if set.
    public func storedHubID() -> String? {
        overridesSource.snapshot().selectedHubID
    }

    /// Applies user-added custom direct addresses onto a persisted paired machine record without
    /// mutating Keychain storage, keeping user direct hints ahead of host-discovered direct routes.
    public func effectiveRecord(
        for record: PersistedPairedMachineRecord,
        overrides: MachineDeviceOverridesSnapshot? = nil
    ) -> PersistedPairedMachineRecord {
        let resolved = overrides ?? overridesSource.snapshot()
        let mergedDirect = resolved.mergedDirectAddresses(
            for: record.environmentID,
            existing: record.direct
        )
        guard mergedDirect != record.direct else {
            return record
        }
        let nextRouteKindRaw = resolved.inferredRouteKindRaw(
            for: mergedDirect,
            fallbackRaw: record.routeKindRaw
        )
        let nextHostAddress = mergedDirect.first ?? record.hostAddress
        return PersistedPairedMachineRecord(
            environmentID: record.environmentID,
            nodeID: record.nodeID,
            displayName: record.displayName,
            remoteNoisePubB64: record.remoteNoisePubB64,
            relays: record.relays,
            direct: mergedDirect,
            hostAddress: nextHostAddress,
            routeKindRaw: nextRouteKindRaw,
            phoneKeyRef: record.phoneKeyRef
        )
    }

    /// Resolves the Home Hub environment ID respecting `storedHubId` precedence and excluding
    /// disabled hosts (`seq 755 P0-2`). Returns `nil` when every paired machine is disabled.
    public func resolvePreferredHubID(
        among machineOrder: [String],
        activeMachineID: String?,
        overrides: MachineDeviceOverridesSnapshot? = nil
    ) -> String? {
        let resolved = overrides ?? overridesSource.snapshot()
        if let selectedHub = resolved.selectedHubID,
           machineOrder.contains(selectedHub),
           !resolved.isDisabled(selectedHub) {
            return selectedHub
        }
        if let active = activeMachineID,
           machineOrder.contains(active),
           !resolved.isDisabled(active) {
            return active
        }
        return machineOrder.first { !resolved.isDisabled($0) }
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
        let first = accessibilityMigrator.readAndUpgradeIfNeeded(
            backend: backend,
            query: LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: initialGroup)
        )
        if case .osError(errSecMissingEntitlement) = first, initialGroup != nil {
            markDefaultGroupFallback()
            GoatCoreLog.warning("NativePairedMachineStore read fell back to default access group after OSStatus=\(errSecMissingEntitlement)")
            return accessibilityMigrator.readAndUpgradeIfNeeded(
                backend: backend,
                query: LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: nil)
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
        var status = accessibilityMigrator.upsertPreservingStrongestAccessibility(
            backend: backend,
            item: NativeKeychainWriteItem(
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
            status = accessibilityMigrator.upsertPreservingStrongestAccessibility(
                backend: backend,
                item: NativeKeychainWriteItem(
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
            let explicitStatus = accessibilityMigrator.delete(
                backend: backend,
                query: LegacyKeychainLookupQuery(service: service, logicalKey: trimmedRef, accessGroup: group)
            )
            if explicitStatus == errSecMissingEntitlement {
                markDefaultGroupFallback()
            } else if explicitStatus != errSecSuccess && explicitStatus != errSecItemNotFound {
                GoatCoreLog.warning("Keychain delete for \(trimmedRef) failed closed with OSStatus=\(explicitStatus)")
                return false
            }
        }
        let defaultStatus = accessibilityMigrator.delete(
            backend: backend,
            query: LegacyKeychainLookupQuery(service: service, logicalKey: trimmedRef, accessGroup: nil)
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

    /// The startup read. Its caller adopts the list it finds, so a later success ends the protection of an unread list.
    public func persistedMachinesKeyLookup() -> KeychainLookupOutcome {
        let outcome = lookUpStoredMachines()
        cacheLock.withLock {
            switch outcome {
            case .found, .notFound: storedList = .known
            case .interactionNotAllowed, .osError: storedList = .unread
            }
        }
        return outcome
    }

    private func lookUpStoredMachines() -> KeychainLookupOutcome {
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
        if case .found = lookUpStoredMachines() {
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
        guard let machines = keepingUnreadMachines(machines) else { return }
        guard let data = try? JSONEncoder().encode(machines),
              let raw = String(data: data, encoding: .utf8) else {
            return
        }
        writeString(raw, forKey: Self.nativeMachinesKey)
    }

    /// Adds the saved machines the startup read missed; nil when they are still unreadable and nothing may be written.
    private func keepingUnreadMachines(_ machines: [PersistedPairedMachineRecord]) -> [PersistedPairedMachineRecord]? {
        let missed: [PersistedPairedMachineRecord]
        switch cacheLock.withLock({ storedList }) {
        case .known:
            return machines
        case .protecting(let records):
            missed = records
        case .unread:
            switch lookUpStoredMachines() {
            case .found(let data):
                missed = (try? JSONDecoder().decode([PersistedPairedMachineRecord].self, from: data)) ?? []
            case .notFound, .osError(errSecMissingEntitlement):
                // Without the entitlement this app never saved a list; the session keeps its machines in memory.
                return machines
            case .interactionNotAllowed, .osError:
                cacheLock.withLock { lastKeychainWriteStatus = errSecInteractionNotAllowed }
                GoatCoreLog.warning("Paired machines not saved: the stored list is still unreadable")
                return nil
            }
        }
        // A machine paired again in this session is the client's from now on, so removing it later removes it.
        let own = Set(machines.map(\.environmentID))
        let kept = missed.filter { !own.contains($0.environmentID) }
        cacheLock.withLock { storedList = .protecting(kept) }
        return kept + machines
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
        let overrides = overridesSource.snapshot()
        let persisted = loadPairedMachines()
        let raw = readString(forKey: Self.nativeActiveMachineKey)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let savedActive = (raw?.isEmpty == false) ? raw : nil

        if let hubID = overrides.selectedHubID,
           !overrides.isDisabled(hubID),
           (persisted.isEmpty || persisted.contains(where: { $0.environmentID == hubID })) {
            return hubID
        }
        if let savedActive {
            if !overrides.isDisabled(savedActive) {
                return savedActive
            }
            return persisted.first(where: { !overrides.isDisabled($0.environmentID) })?.environmentID
        }
        return nil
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
            accessibility: .afterFirstUnlockThisDeviceOnly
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
            accessibility: .afterFirstUnlockThisDeviceOnly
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
