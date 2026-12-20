import Foundation
#if canImport(UIKit)
import UIKit
#endif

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

/// Executes Path 1 (Pen QR v1/v2 + pairing link) real-hub pairing handshake over `PenPairingService`:
/// `pairOpen` -> `POST /api/pen/pair` -> `GET /api/pen/pair/result` (35s poll timeout > host 25s hold) ->
/// `openManagedSocket(localSignKeyB64: "", service: "goat2", wsPath: "/ws")`.
enum LiveGoatCoreClientPairing {
    private static let pairPostTimeoutMs: UInt32 = 20_000
    private static let pairResultPollTimeoutMs: UInt32 = 35_000
    private static let maxResultPollAttempts = 4

    static func loadPhoneIdentity(
        for machine: PersistedPairedMachineRecord,
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore
    ) throws -> PenPhoneIdentityRecord {
        if let keyRef = machine.phoneKeyRef?.trimmingCharacters(in: .whitespacesAndNewlines),
           !keyRef.isEmpty {
            guard let existingKey = store.loadPhoneNoiseKeyB64(forKeyRef: keyRef) else {
                throw GoatCoreError.rpcFailure(
                    message: "Missing migrated phone Noise key for '\(machine.displayName)'."
                )
            }
            return try bridge.phoneIdentity(fromNoiseKeyB64: existingKey)
        }
        return try loadOrCreatePhoneIdentity(bridge: bridge, store: store)
    }

    static func loadOrCreatePhoneIdentity(
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore
    ) throws -> PenPhoneIdentityRecord {
        if let existingKey = store.loadPhoneNoiseKeyB64(),
           let identity = try? bridge.phoneIdentity(fromNoiseKeyB64: existingKey) {
            return identity
        }
        let created = try bridge.newPhoneIdentity()
        store.savePhoneNoiseKeyB64(created.noiseKeyB64)
        return created
    }

    /// Sanitizes device name to 1..64 non-control ASCII/UTF-8 characters matching `goat2_contracts::phone::valid_name`.
    static func sanitizedDeviceName(_ raw: String? = nil) -> String {
        let candidate: String
        if let raw, !raw.isEmpty {
            candidate = raw
        } else {
            #if canImport(UIKit)
            candidate = "iPhone"
            #else
            candidate = Host.current().localizedName ?? "GOAT iOS"
            #endif
        }
        let filteredScalars = candidate.unicodeScalars.filter { scalar in
            scalar.value >= 0x20 && scalar.value != 0x7F
        }
        let cleaned = String(String.UnicodeScalarView(filteredScalars))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if cleaned.isEmpty {
            return "GOAT iPhone"
        }
        return String(cleaned.prefix(64))
    }

    static func pairWithPenQR(
        qr: ParsedPenQrPayload,
        bridge: any NativeClientBridgeProtocol,
        store: NativePairedMachineStore,
        deviceName: String? = nil,
        onSasCode: (@Sendable (String) -> Void)? = nil,
        isCurrent: (@Sendable () -> Bool)? = nil,
        onHandleOpened: (@Sendable (String) -> Bool)? = nil,
        onHandleClosed: (@Sendable (String) -> Bool)? = nil
    ) throws -> PersistedPairedMachineRecord {
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        let phoneIdentity = try loadOrCreatePhoneIdentity(bridge: bridge, store: store)
        let dialRelays = Self.resolvedRelays(
            relays: qr.relays,
            direct: qr.direct,
            compiledRelays: bridge.compiledRelays()
        ).relays
        GoatCoreLog.info("Pen pairing dial started nodeId=\(qr.nodeID) service=goat2 relays=\(dialRelays.count) direct=\(qr.direct.count)")
        let dial = PenPairingDialRequest(
            nodeID: qr.nodeID,
            remoteNoisePubB64: qr.serverNoisePubB64,
            secretB64: qr.secretB64,
            localNoiseKeyB64: phoneIdentity.noiseKeyB64,
            relays: dialRelays,
            direct: qr.direct,
            service: "goat2",
            timeoutMs: pairPostTimeoutMs
        )
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        let opened: PenPairingOpenedRecord
        do {
            opened = try bridge.pairOpen(request: dial)
        } catch {
            if let isCurrent, !isCurrent() {
                throw CancellationError()
            }
            throw error
        }
        if let onHandleOpened, !onHandleOpened(opened.handleID) {
            bridge.pairClose(handleID: opened.handleID)
            throw CancellationError()
        }
        defer {
            let shouldClose = onHandleClosed?(opened.handleID) ?? true
            if shouldClose {
                bridge.pairClose(handleID: opened.handleID)
            }
        }
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        onSasCode?(opened.sasCode)
        GoatCoreLog.info("Pen pairing opened nodeId=\(qr.nodeID) awaiting host confirmation")

        let safeName = sanitizedDeviceName(deviceName)
        let appVersion = (Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String) ?? "1.0.0"
        // Exact `PairBody` contract (`crates/goat2-host-ws/src/phone_pairing.rs:193-209`):
        // omit `signPub` unless accompanied by a valid `PhoneBindPairV1` `signPubProof`.
        let requestBody = LiveGoatCoreClientProjections.encodeJSON([
            "name": safeName,
            "platform": "ios",
            "appVersion": appVersion,
        ])
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        let postResp: PenPairingHttpResponse
        do {
            postResp = try bridge.pairHttp(
                handleID: opened.handleID,
                method: "POST",
                path: "/api/pen/pair",
                bodyText: requestBody,
                timeoutMs: pairPostTimeoutMs
            )
        } catch {
            if let isCurrent, !isCurrent() {
                throw CancellationError()
            }
            throw error
        }
        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }
        guard (200..<300).contains(postResp.status) else {
            throw GoatCoreError.rpcFailure(
                message: "Host pairing request rejected (HTTP \(postResp.status))."
            )
        }

        let postObj = LiveGoatCoreClientProjections.parseJSONObject(postResp.bodyText)
        var finalObj: [String: Any]?
        if postResp.status == 200, let env = postObj?["environmentId"] as? String, !env.isEmpty {
            finalObj = postObj
        } else {
            // Poll `GET /api/pen/pair/result` (bound to Pen stream; 204 = pending, 200 = approved, 409 = refused).
            var approved = false
            for _ in 0..<maxResultPollAttempts {
                if let isCurrent, !isCurrent() {
                    throw CancellationError()
                }
                let pollResp: PenPairingHttpResponse
                do {
                    pollResp = try bridge.pairHttp(
                        handleID: opened.handleID,
                        method: "GET",
                        path: "/api/pen/pair/result",
                        bodyText: nil,
                        timeoutMs: pairResultPollTimeoutMs
                    )
                } catch {
                    if let isCurrent, !isCurrent() {
                        throw CancellationError()
                    }
                    throw error
                }
                if let isCurrent, !isCurrent() {
                    throw CancellationError()
                }
                if pollResp.status == 204 {
                    continue
                }
                if pollResp.status == 409 {
                    let errObj = LiveGoatCoreClientProjections.parseJSONObject(pollResp.bodyText)
                    let reason = (errObj?["reason"] as? String) ?? "declined"
                    throw GoatCoreError.rpcFailure(message: "Pairing request was \(reason) on the host.")
                }
                guard pollResp.status == 200 else {
                    throw GoatCoreError.rpcFailure(
                        message: "Pairing approval poll failed (HTTP \(pollResp.status))."
                    )
                }
                let pollObj = LiveGoatCoreClientProjections.parseJSONObject(pollResp.bodyText)
                if let env = pollObj?["environmentId"] as? String, !env.isEmpty {
                    finalObj = pollObj
                    approved = true
                    break
                }
                let legacyStatus = ((pollObj?["status"] as? String) ?? "").lowercased()
                if legacyStatus == "denied" || legacyStatus == "rejected" || legacyStatus == "expired" {
                    throw GoatCoreError.rpcFailure(message: "Pairing request was \(legacyStatus) on the host.")
                }
            }
            if !approved {
                throw GoatCoreError.rpcFailure(message: "Timed out waiting for pairing approval on the host (SAS \(opened.sasCode)).")
            }
        }

        if let isCurrent, !isCurrent() {
            throw CancellationError()
        }

        let envID = (finalObj?["environmentId"] as? String)
            ?? (finalObj?["machineId"] as? String)
            ?? qr.nodeID
        let displayName = (finalObj?["label"] as? String)
            ?? (finalObj?["hostName"] as? String)
            ?? (finalObj?["machineName"] as? String)
            ?? "Host \(qr.nodeID.prefix(6))"
        let relays = (finalObj?["relays"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? qr.relays
        let direct = (finalObj?["direct"] as? [String]).flatMap { $0.isEmpty ? nil : $0 } ?? qr.direct
        let hostAddress = direct.first ?? relays.first ?? qr.nodeID

        return PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: qr.nodeID,
            displayName: displayName,
            remoteNoisePubB64: qr.serverNoisePubB64,
            relays: relays,
            direct: direct,
            hostAddress: hostAddress,
            routeKindRaw: qr.inferredRouteKind.rawValue
        )
    }

    static func resolvedRelays(
        relays: [String],
        direct: [String],
        compiledRelays: [String]
    ) -> (relays: [String], fallbackRelays: [String]) {
        if relays.isEmpty && !direct.isEmpty {
            // Relay-free direct LAN / Tailscale pairing must never inject fallback public relays.
            return ([], [])
        }
        let fallback = compiledRelays.isEmpty ? PairingLinkParser.defaultPenRelays : compiledRelays
        return (relays.isEmpty ? fallback : relays, fallback)
    }

    static func openSocketRequest(
        for machine: PersistedPairedMachineRecord,
        generation: UInt64,
        localNoiseKeyB64: String,
        compiledRelays: [String] = PairingLinkParser.defaultPenRelays
    ) -> PenOpenSocketRequest {
        let resolved = resolvedRelays(
            relays: machine.relays,
            direct: machine.direct,
            compiledRelays: compiledRelays
        )
        return PenOpenSocketRequest(
            socketID: "pen-\(machine.environmentID)-\(generation)",
            generation: generation,
            nodeID: machine.nodeID,
            remoteNoisePubB64: machine.remoteNoisePubB64,
            localNoiseKeyB64: localNoiseKeyB64,
            localSignKeyB64: "",
            relays: resolved.relays,
            fallbackRelays: resolved.fallbackRelays,
            direct: machine.direct,
            service: "goat2",
            wsPath: "/ws",
            timeoutMs: 30_000
        )
    }
}

extension LiveGoatCoreClient {
    /// Admits or updates a Google/Cloud Account-approved host into `pairedMachines` without
    /// overwriting or disconnecting other paired machines. Fails closed on Keychain write failure,
    /// invalid phone identity, or cross-lineage/TOFU key mismatch.
    func admitCloudAccountMachine(
        environmentID: String,
        nodeID: String,
        displayName: String,
        remoteNoisePubB64: String,
        relays: [String],
        phoneKey: String,
        keyRef: String
    ) throws {
        guard keyRef.hasPrefix("goat.native.cloud.identity."),
              !environmentID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !nodeID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !remoteNoisePubB64.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Invalid cloud machine identity.")
        }
        _ = try bridge.phoneIdentity(fromNoiseKeyB64: phoneKey)
        let trimmedName = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        let record = PersistedPairedMachineRecord(
            environmentID: environmentID,
            nodeID: nodeID,
            displayName: trimmedName.isEmpty ? nodeID : trimmedName,
            remoteNoisePubB64: remoteNoisePubB64,
            relays: relays,
            direct: [],
            hostAddress: relays.first ?? "",
            routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
            phoneKeyRef: keyRef
        )
        // Verify lineage & TOFU pinning before persisting the key or mutating state.
        try lock.withLock {
            if let existing = pairedMachines[environmentID] {
                guard existing.phoneKeyRef == keyRef && existing.remoteNoisePubB64 == remoteNoisePubB64 else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host update with mismatched lineage or key.")
                }
            }
            for existing in pairedMachines.values where existing.nodeID == nodeID && existing.environmentID != environmentID {
                guard existing.phoneKeyRef == keyRef && existing.remoteNoisePubB64 == remoteNoisePubB64 else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host replacement with mismatched lineage or key.")
                }
            }
        }
        guard machineStore.savePhoneNoiseKeyB64(phoneKey, forKeyRef: keyRef, accessibility: .whenUnlockedThisDeviceOnly) else {
            throw GoatCoreError.rpcFailure(message: "Could not persist cloud phone Noise key to Keychain.")
        }
        struct RollbackState {
            let pairedMachines: [String: PersistedPairedMachineRecord]
            let machineOrder: [String]
            let activeMachineID: String?
            let connectionStatus: MachineConnectionStatus?
        }
        let (rollback, evictedEnvIDs, evictedSockets) = try lock.withLock { () -> (RollbackState, [String], [String]) in
            if let existing = pairedMachines[environmentID] {
                guard existing.phoneKeyRef == keyRef && existing.remoteNoisePubB64 == remoteNoisePubB64 else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host update with mismatched lineage or key.")
                }
            }
            let snapshot = RollbackState(
                pairedMachines: pairedMachines,
                machineOrder: machineOrder,
                activeMachineID: activeMachineID,
                connectionStatus: connectionStatusByEnv[environmentID]
            )
            var closedSockets: [String] = []
            let stale = pairedMachines.values
                .filter { $0.nodeID == nodeID && $0.environmentID != environmentID }
                .map(\.environmentID)
            for oldEnv in stale {
                guard let existing = pairedMachines[oldEnv],
                      existing.phoneKeyRef == keyRef && existing.remoteNoisePubB64 == remoteNoisePubB64 else {
                    throw GoatCoreError.rpcFailure(message: "Refused cloud host replacement with mismatched lineage or key.")
                }
            }
            for oldEnv in stale {
                pairedMachines.removeValue(forKey: oldEnv)
                machineOrder.removeAll { $0 == oldEnv }
                connectionStatusByEnv.removeValue(forKey: oldEnv)
                subscribedThreadsByEnv.removeValue(forKey: oldEnv)
                cachedBotsRawJSONByEnv.removeValue(forKey: oldEnv)
                reconnectWorkItemByEnv.removeValue(forKey: oldEnv)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: oldEnv)
                reconnectAttemptByEnv.removeValue(forKey: oldEnv)
                revokedEnvIDs.remove(oldEnv)
                if let oldActive = socketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldActive) }
                if let oldPending = pendingSocketIDByEnv.removeValue(forKey: oldEnv) { closedSockets.append(oldPending) }
            }
            if pairedMachines[environmentID] != nil {
                if let oldActive = socketIDByEnv.removeValue(forKey: environmentID) { closedSockets.append(oldActive) }
                if let oldPending = pendingSocketIDByEnv.removeValue(forKey: environmentID) { closedSockets.append(oldPending) }
            }
            pairedMachines[environmentID] = record
            if !machineOrder.contains(environmentID) {
                machineOrder.append(environmentID)
            }
            if activeMachineID == nil {
                activeMachineID = environmentID
            }
            connectionStatusByEnv[environmentID] = .connecting
            reconnectWorkItemByEnv.removeValue(forKey: environmentID)?.cancel()
            reconnectTokenByEnv.removeValue(forKey: environmentID)
            reconnectAttemptByEnv.removeValue(forKey: environmentID)
            revokedEnvIDs.remove(environmentID)
            return (snapshot, stale, closedSockets)
        }
        do {
            try connectMachineSocket(record)
        } catch {
            lock.withLock {
                pairedMachines = rollback.pairedMachines
                machineOrder = rollback.machineOrder
                activeMachineID = rollback.activeMachineID
                if let prevStatus = rollback.connectionStatus {
                    connectionStatusByEnv[environmentID] = prevStatus
                } else {
                    connectionStatusByEnv.removeValue(forKey: environmentID)
                }
            }
            throw error
        }
        for oldSock in evictedSockets {
            bridge.closeManagedSocket(socketID: oldSock, reason: "replaced")
        }
        for oldEnv in evictedEnvIDs {
            frames.clearEnvironment(oldEnv)
        }
        persistMachinesSnapshot()
        if let active = lock.withLock({ activeMachineID.flatMap { pairedMachines[$0] != nil ? $0 : nil } }) {
            machineStore.saveActiveMachineID(active)
        }
        notifyWorkspaceChanged()
    }

    func dependentFleetPeerLabels(forHubEnvironmentID hubEnvironmentID: String) -> [String] {
        let directNodeIDs = lock.withLock { () -> Set<String> in
            var ids = Set<String>()
            for (envID, rec) in pairedMachines where envID != hubEnvironmentID {
                ids.insert(envID)
                ids.insert(rec.nodeID)
            }
            return ids
        }
        return frames.catalog.dependentFleetPeerLabels(
            forTransport: hubEnvironmentID,
            excludingNodeIDs: directNodeIDs
        )
    }

    func directPairedMachinesSnapshot() -> [PenPairedMachine] {
        lock.withLock {
            machineOrder.compactMap { envID -> PenPairedMachine? in
                guard let rec = pairedMachines[envID] else { return nil }
                let label = frames.hostLabel(for: envID) ?? rec.displayName
                return PenPairedMachine(
                    nodeId: rec.environmentID,
                    label: label,
                    environmentId: rec.environmentID,
                    relayCount: max(1, rec.relays.count),
                    refused: revokedEnvIDs.contains(envID)
                )
            }
        }
    }
}
