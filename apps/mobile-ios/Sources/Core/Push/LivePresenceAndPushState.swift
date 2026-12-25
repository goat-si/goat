import CryptoKit
import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thread-safe presence sequence numbers, APNs token state, cloud relay entitlement resolution,
/// and Rust `NotificationCoordinatorHandle` (`MIG-17`) coordination for push registration & dismiss sync.
final class LivePresenceAndPushState: @unchecked Sendable {
    private static let cloudSessionSecretKey = "signed-mobile-session"

    private struct StoredCloudSessionEntitlement: Decodable {
        let accountId: String
        let entitlement: String?
    }

    struct RegisteredPushAccount: Sendable {
        var environmentIDs: Set<String>
        let target: HostPushTarget
        let deviceID: String
        let phoneKeyRef: String
        let noiseKeyB64: String
        let accountKey: String
        let fingerprint: String
    }

    struct PendingPushUnregistration: Sendable {
        let accountKey: String
        let target: HostPushTarget
        let deviceID: String
        let noiseKeyB64: String
    }

    struct PendingPushCandidate: Sendable {
        let environmentID: String
        let environmentIDs: Set<String>
        let target: HostPushTarget
        let tokenHex: String
        let environment: String
        let phoneKeyRef: String
        let accountKey: String
    }

    private let lock = NSLock()
    let pushQueue = DispatchQueue(label: "si.goat.native.push-registration", qos: .utility)
    #if canImport(GoatClientCore)
    private let coordinator = GoatClientCore.NotificationCoordinatorHandle()
    #endif
    private var isPushSyncRunning = false
    private var pushSyncPending = false
    private var presenceSeqBySocket: [String: UInt64] = [:]
    private var lastSentPresenceKeyBySocket: [String: String] = [:]
    private var latestPresence = ClientPresenceState(focused: true, visible: true, mode: "bots")
    private var apnsTokenHex: String?
    private var apnsEnvironment: String = "production"
    private var pushTargetsByEnv: [String: HostPushTarget] = [:]
    private var registeredFingerprints: [String: String] = [:]
    private var activeRegistrationsByAccount: [String: RegisteredPushAccount] = [:]
    private var pendingUnregistrationsByAccount: [String: PendingPushUnregistration] = [:]
    private var dismissSeqByEnvSocket: [String: UInt64] = [:]
    private var onPendingPushSyncNeeded: (@Sendable () -> Void)?
    private var cloudEntitlementsByAccount: [String: String] = [:]
    private var fallbackCloudEntitlement: String?
    private var cloudEntitlementReader: (@Sendable (_ accountID: String) -> String?)?
    private var authUpdateObserver: (any NSObjectProtocol)?

    deinit {
        if let observer = lock.withLock({ () -> (any NSObjectProtocol)? in
            let current = authUpdateObserver; authUpdateObserver = nil; return current
        }) {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    func setPushSyncTrigger(_ trigger: @escaping @Sendable () -> Void) { lock.withLock { onPendingPushSyncNeeded = trigger } }
    func recordLatestPresence(_ presence: ClientPresenceState) { lock.withLock { latestPresence = presence } }
    func currentPresence() -> ClientPresenceState { lock.withLock { latestPresence } }

    func nextPresenceFrameJSON(socketID: String, environmentID: String?, presence: ClientPresenceState, force: Bool = false) -> String? {
        let scopedThreads = Self.scopedActiveThreadIDs(presence: presence, forEnvironmentID: environmentID)
        let dedupKey = Self.presenceDedupKey(state: presence, scopedThreads: scopedThreads)
        let seq: UInt64? = lock.withLock {
            latestPresence = presence
            if !force, lastSentPresenceKeyBySocket[socketID] == dedupKey { return nil }
            lastSentPresenceKeyBySocket[socketID] = dedupKey
            let next = (presenceSeqBySocket[socketID] ?? 0) &+ 1
            presenceSeqBySocket[socketID] = next
            return next
        }
        return seq.map { Self.encodePresenceFrame(seq: $0, state: presence, activeThreadIDs: scopedThreads) }
    }

    func clearSocket(_ socketID: String) {
        lock.withLock {
            presenceSeqBySocket.removeValue(forKey: socketID)
            lastSentPresenceKeyBySocket.removeValue(forKey: socketID)
        }
    }

    func clearEnvironment(_ environmentID: String) {
        let syncTrigger: (@Sendable () -> Void)? = lock.withLock {
            pushTargetsByEnv.removeValue(forKey: environmentID)
            dismissSeqByEnvSocket = dismissSeqByEnvSocket.filter { !$0.key.hasPrefix("\(environmentID)\u{0000}") }
            var queuedUnregistration = false
            for (acctKey, var active) in activeRegistrationsByAccount {
                active.environmentIDs.remove(environmentID)
                let stillReferenced = pushTargetsByEnv.values.contains { Self.accountKey(for: $0) == acctKey }
                if active.environmentIDs.isEmpty && !stillReferenced {
                    activeRegistrationsByAccount.removeValue(forKey: acctKey)
                    registeredFingerprints.removeValue(forKey: acctKey)
                    pendingUnregistrationsByAccount[acctKey] = PendingPushUnregistration(
                        accountKey: acctKey, target: active.target, deviceID: active.deviceID, noiseKeyB64: active.noiseKeyB64
                    )
                    queuedUnregistration = true
                } else {
                    activeRegistrationsByAccount[acctKey] = active
                }
            }
            return queuedUnregistration ? onPendingPushSyncNeeded : nil
        }
        syncTrigger?()
    }

    func recordPushTarget(_ target: HostPushTarget, for environmentID: String) {
        let acctKey = Self.accountKey(for: target)
        lock.withLock {
            pushTargetsByEnv[environmentID] = target
            pendingUnregistrationsByAccount.removeValue(forKey: acctKey)
            if var active = activeRegistrationsByAccount[acctKey] {
                active.environmentIDs.insert(environmentID)
                activeRegistrationsByAccount[acctKey] = active
            }
        }
    }

    func pushTarget(for environmentID: String) -> HostPushTarget? { lock.withLock { pushTargetsByEnv[environmentID] } }
    func setCloudEntitlementReader(_ reader: (@Sendable (_ accountID: String) -> String?)?) { lock.withLock { cloudEntitlementReader = reader } }

    func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) {
        let e = entitlement?.trimmingCharacters(in: .whitespacesAndNewlines)
        let a = accountID?.trimmingCharacters(in: .whitespacesAndNewlines)
        lock.withLock {
            if let a, !a.isEmpty {
                if let e, !e.isEmpty { cloudEntitlementsByAccount[a] = e } else { cloudEntitlementsByAccount.removeValue(forKey: a) }
            } else if let e, !e.isEmpty {
                fallbackCloudEntitlement = e
            } else {
                fallbackCloudEntitlement = nil; cloudEntitlementsByAccount.removeAll()
            }
        }
    }

    func clearInMemoryCloudEntitlements() { lock.withLock { fallbackCloudEntitlement = nil; cloudEntitlementsByAccount.removeAll() } }

    func ensureAuthUpdateObserver(onUpdate: @escaping @Sendable (_ entitlement: String?, _ accountID: String?) -> Void) {
        guard lock.withLock({ authUpdateObserver == nil }) else { return }
        let observer = NotificationCenter.default.addObserver(forName: .goatCloudAuthSessionDidUpdate, object: nil, queue: nil) { n in
            onUpdate(n.userInfo?["entitlement"] as? String, n.userInfo?["accountId"] as? String)
        }
        let keep = lock.withLock { () -> Bool in
            if authUpdateObserver != nil { return false }
            authUpdateObserver = observer; return true
        }
        if !keep { NotificationCenter.default.removeObserver(observer) }
    }

    func resolveEntitlement(for target: HostPushTarget, keychainAccessGroup: String?) -> String {
        let direct = target.entitlement.trimmingCharacters(in: .whitespacesAndNewlines)
        if !direct.isEmpty { return direct }
        let (inMemory, reader) = lock.withLock { (cloudEntitlementsByAccount[target.accountID] ?? fallbackCloudEntitlement, cloudEntitlementReader) }
        if let inMemory, !inMemory.isEmpty { return inMemory }
        if let v = reader?(target.accountID)?.trimmingCharacters(in: .whitespacesAndNewlines), !v.isEmpty { return v }
        return Self.readEntitlementFromCloudKeychain(accountID: target.accountID, accessGroup: keychainAccessGroup) ?? ""
    }

    static func readEntitlementFromCloudKeychain(
        accountID: String, accessGroup: String?, backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend()
    ) -> String? {
        let storage = MobileCloudKeychainStorage(group: accessGroup, backend: backend)
        guard let raw = try? storage.getSecret(key: cloudSessionSecretKey), !raw.isEmpty,
              let data = raw.data(using: .utf8),
              let session = try? JSONDecoder().decode(StoredCloudSessionEntitlement.self, from: data),
              session.accountId.trimmingCharacters(in: .whitespacesAndNewlines) == accountID else { return nil }
        let trimmed = session.entitlement?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? nil : trimmed
    }

    static func readCloudEntitlementFallback(
        accountID: String,
        accessGroup: String?,
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend()
    ) -> String? {
        if let fromSession = readEntitlementFromCloudKeychain(
            accountID: accountID,
            accessGroup: accessGroup,
            backend: backend
        ) {
            return fromSession
        }
        let services = [
            LegacyExpoSecureStoreReader.defaultNativeService,
            MobileCloudKeychainStorage.defaultService,
        ]
        for service in services {
            let storage = MobileCloudKeychainStorage(group: accessGroup, service: service, backend: backend)
            guard let raw = try? storage.getSecret(key: LegacyExpoSecureStoreKeys.cloudEntitlementV1) else {
                continue
            }
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            if trimmed.hasPrefix("{"),
               let data = trimmed.data(using: .utf8),
               let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
                if let acct = (obj["accountId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !acct.isEmpty, acct != accountID {
                    continue
                }
                if let ent = (obj["entitlement"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !ent.isEmpty {
                    return ent
                }
                continue
            }
            return trimmed
        }
        return nil
    }

    func enqueuePushSync(_ work: @escaping @Sendable () -> Void) {
        let shouldStart = lock.withLock { () -> Bool in
            pushSyncPending = true
            guard !isPushSyncRunning else { return false }
            isPushSyncRunning = true; return true
        }
        guard shouldStart else { return }
        pushQueue.async { [weak self] in
            guard let self else { return }
            while true {
                self.lock.withLock { self.pushSyncPending = false }
                work()
                let keepGoing = self.lock.withLock { () -> Bool in
                    if self.pushSyncPending { return true }
                    self.isPushSyncRunning = false; return false
                }
                if !keepGoing { return }
            }
        }
    }

    func recordApnsToken(hex: String, environment: String) -> Bool {
        let trimmed = hex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmed.isEmpty, trimmed.allSatisfy({ $0.isHexDigit }) else { return false }
        let env = environment == "sandbox" ? "sandbox" : "production"
        lock.withLock { apnsTokenHex = trimmed; apnsEnvironment = env }
        return true
    }

    func pendingPushUnregistrations() -> [PendingPushUnregistration] { lock.withLock { Array(pendingUnregistrationsByAccount.values) } }

    /// Whether this phone's own push token is registered with the relay that computer sends to.
    func isRegisteredForPush(environmentID: String) -> Bool {
        lock.withLock {
            guard let target = pushTargetsByEnv[environmentID] else { return false }
            let account = Self.accountKey(for: target)
            return registeredFingerprints[account] != nil && activeRegistrationsByAccount[account]?.environmentIDs.contains(environmentID) == true
        }
    }

    func markUnregistered(accountKey: String) {
        let removed: (String, String)? = lock.withLock {
            let dev = pendingUnregistrationsByAccount.removeValue(forKey: accountKey)?.deviceID
                ?? activeRegistrationsByAccount[accountKey]?.deviceID
            registeredFingerprints.removeValue(forKey: accountKey)
            activeRegistrationsByAccount.removeValue(forKey: accountKey)
            return dev.map { ($0, Bundle.main.bundleIdentifier ?? "si.goat.mobile") }
        }
        #if canImport(GoatClientCore)
        if let (deviceID, bundleID) = removed {
            _ = try? coordinator.unregisterPushToken(deviceId: deviceID, bundleId: bundleID)
        }
        #else
        _ = removed
        #endif
    }

    func pendingPushCandidates(pairedEnvironments: [String], phoneKeyRefByEnv: [String: String] = [:]) -> [PendingPushCandidate] {
        lock.withLock {
            guard let tokenHex = apnsTokenHex, !tokenHex.isEmpty else { return [] }
            let env = apnsEnvironment
            var envIDsByAccount: [String: Set<String>] = [:]
            var entriesByAccount: [String: [(envID: String, target: HostPushTarget, keyRef: String)]] = [:]
            for envID in pairedEnvironments.sorted() {
                guard let target = pushTargetsByEnv[envID] else { continue }
                let acctKey = Self.accountKey(for: target)
                envIDsByAccount[acctKey, default: []].insert(envID)
                entriesByAccount[acctKey, default: []].append((envID, target, phoneKeyRefByEnv[envID] ?? LegacyExpoSecureStoreKeys.phoneIdentityV1))
            }
            var out: [PendingPushCandidate] = []
            for acctKey in entriesByAccount.keys.sorted() {
                guard let entries = entriesByAccount[acctKey] else { continue }
                let allEnvs = envIDsByAccount[acctKey] ?? []
                let ordered = entries.sorted { lhs, rhs in
                    let lh = !lhs.target.entitlement.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    let rh = !rhs.target.entitlement.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    return lh != rh ? lh : lhs.envID < rhs.envID
                }
                for entry in ordered {
                    out.append(PendingPushCandidate(
                        environmentID: entry.envID, environmentIDs: allEnvs, target: entry.target,
                        tokenHex: tokenHex, environment: env, phoneKeyRef: entry.keyRef, accountKey: acctKey
                    ))
                }
            }
            return out
        }
    }

    func registrationFingerprint(target: HostPushTarget, deviceID: String, tokenHex: String, environment: String, entitlement: String, phoneKeyRef: String = "") -> String {
        Self.sha256Hex("\(target.baseURL)\n\(target.accountID)\n\(deviceID)\nios\n\(tokenHex)\n\(environment)\n\(Self.sha256Hex(entitlement))\n\(phoneKeyRef)")
    }

    func isRegistered(accountKey: String, fingerprint: String, environmentIDs: Set<String>) -> Bool {
        lock.withLock {
            guard registeredFingerprints[accountKey] == fingerprint else { return false }
            if var active = activeRegistrationsByAccount[accountKey] {
                active.environmentIDs = environmentIDs; activeRegistrationsByAccount[accountKey] = active
            }
            return true
        }
    }

    func markRegistered(
        accountKey: String, fingerprint: String, environmentIDs: Set<String>,
        target: HostPushTarget, deviceID: String, phoneKeyRef: String, noiseKeyB64: String
    ) {
        let tokenSnapshot: (String?, String) = lock.withLock {
            registeredFingerprints[accountKey] = fingerprint
            pendingUnregistrationsByAccount.removeValue(forKey: accountKey)
            activeRegistrationsByAccount[accountKey] = RegisteredPushAccount(
                environmentIDs: environmentIDs, target: target, deviceID: deviceID,
                phoneKeyRef: phoneKeyRef, noiseKeyB64: noiseKeyB64, accountKey: accountKey, fingerprint: fingerprint
            )
            return (apnsTokenHex, apnsEnvironment)
        }
        #if canImport(GoatClientCore)
        if let token = tokenSnapshot.0, !token.isEmpty {
            let input = GoatClientCore.FfiRegisterPushInput(
                deviceId: deviceID,
                bundleId: Bundle.main.bundleIdentifier ?? "si.goat.mobile",
                platform: .apns,
                pushToken: token,
                apsEnvironment: tokenSnapshot.1,
                appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String,
                notificationsEnabled: true,
                updatedAtMs: UInt64(max(0, Int64(Date().timeIntervalSince1970 * 1000)))
            )
            _ = try? coordinator.registerPushToken(input: input)
        }
        #else
        _ = tokenSnapshot
        #endif
    }

    func shouldAcceptDismiss(
        environmentID: String, socketID: String, sequence: UInt64,
        threadID: String = "", requestID: String? = nil, badgeCount: UInt32? = nil
    ) -> Bool {
        let key = "\(environmentID)\u{0000}\(socketID)"
        let monotonicOK: Bool = lock.withLock {
            if let last = dismissSeqByEnvSocket[key], sequence <= last { return false }
            dismissSeqByEnvSocket[key] = sequence
            return true
        }
        guard monotonicOK else { return false }
        #if canImport(GoatClientCore)
        if sequence > 0 {
            let directive = GoatClientCore.FfiDismissDirective(
                eventId: "dismiss:\(environmentID):\(socketID):\(sequence)",
                environmentId: environmentID.isEmpty ? socketID : environmentID,
                threadId: threadID.isEmpty ? socketID : threadID,
                requestId: requestID,
                sequence: sequence,
                badgeCount: badgeCount
            )
            if let action = try? coordinator.evaluateDismiss(directive: directive) {
                return action == .dismissExisting
            }
        }
        #endif
        return true
    }

    static func accountKey(for target: HostPushTarget) -> String { "\(target.baseURL)\n\(target.accountID)" }

    static func resolvePairedDeviceID(pairedPhoneID: String?, phoneIdentity: PenPhoneIdentityRecord) -> String {
        if let id = pairedPhoneID?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty, isValidPushDeviceID(id) { return id }
        let mat = phoneIdentity.signPubB64.trimmingCharacters(in: .whitespacesAndNewlines)
        let seed = mat.isEmpty ? phoneIdentity.noisePubB64.trimmingCharacters(in: .whitespacesAndNewlines) : mat
        return "paired-\(sha256Hex(seed.isEmpty ? phoneIdentity.noiseKeyB64 : seed).prefix(24))"
    }

    private static func isValidPushDeviceID(_ id: String) -> Bool {
        guard !id.isEmpty, id.count <= 128, !id.contains("..") else { return false }
        return id.utf8.allSatisfy { b in (48...57).contains(b) || (65...90).contains(b) || (97...122).contains(b) || b == 95 || b == 45 || b == 46 }
    }

    private static func sha256Hex(_ text: String) -> String {
        SHA256.hash(data: Data(text.utf8)).map { String(format: "%02x", $0) }.joined()
    }

    static func scopedActiveThreadIDs(presence: ClientPresenceState, forEnvironmentID environmentID: String?) -> [String] {
        guard presence.focused && presence.visible else { return [] }
        var out: [String] = []
        var seen = Set<String>()
        for raw in presence.activeThreadIDs {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            let (scopedEnv, rawThread): (String?, String) = {
                #if canImport(GoatClientCore)
                let json = GoatClientCore.wireParseHostScopedIdJson(raw: trimmed)
                if let data = json.data(using: .utf8),
                   let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                   (root["ok"] as? Bool) == true,
                   let inner = root["data"] as? [String: Any],
                   let tid = inner["threadId"] as? String {
                    return (inner["environmentId"] as? String, tid)
                }
                #endif
                return (HostScopedThreadID.environmentID(from: trimmed), HostScopedThreadID.rawThreadID(from: trimmed))
            }()
            if let scopedEnv, let environmentID, !environmentID.isEmpty, scopedEnv != environmentID { continue }
            let clean = rawThread.trimmingCharacters(in: .whitespacesAndNewlines)
            if !clean.isEmpty, seen.insert(clean).inserted { out.append(clean) }
        }
        return out
    }

    private static func presenceDedupKey(state: ClientPresenceState, scopedThreads: [String]) -> String {
        [
            state.focused ? "1" : "0", state.visible ? "1" : "0",
            state.mode?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "",
            scopedThreads.joined(separator: ","),
            state.selectedInboxRequestID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "",
            state.voiceActive ? "1" : "0", state.bannersDeliverable ? "1" : "0",
        ].joined(separator: "\u{0000}")
    }

    static func encodePresenceFrame(seq: UInt64, state: ClientPresenceState, activeThreadIDs: [String]? = nil) -> String {
        var payload: [String: Any] = [
            "type": "set_client_presence", "seq": seq, "deviceKind": "mobile",
            "focused": state.focused, "visible": state.visible,
            "voiceActive": state.voiceActive, "bannersDeliverable": state.bannersDeliverable,
        ]
        if let mode = state.mode?.trimmingCharacters(in: .whitespacesAndNewlines), !mode.isEmpty { payload["mode"] = mode }
        let cleanThreads = activeThreadIDs ?? scopedActiveThreadIDs(presence: state, forEnvironmentID: nil)
        if !cleanThreads.isEmpty { payload["activeThreadIds"] = cleanThreads }
        if let req = state.selectedInboxRequestID?.trimmingCharacters(in: .whitespacesAndNewlines), !req.isEmpty {
            payload["selectedInboxRequestId"] = req
        }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }
}

/// Broadcasts `.goatCloudAuthSessionDidUpdate` whenever `signed-mobile-session` is persisted,
/// hydrated, or cleared so `LivePresenceAndPushState` refreshes cloud relay push entitlements.
enum CloudAuthSessionNotification {
    private struct EncodedSessionSummary: Decodable {
        let accountId: String?
        let entitlement: String?
    }

    static func postSessionUpdated(
        accountID: String?,
        entitlement: String?,
        center: NotificationCenter = .default
    ) {
        var userInfo: [AnyHashable: Any] = [:]
        if let accountID = accountID?.trimmingCharacters(in: .whitespacesAndNewlines), !accountID.isEmpty {
            userInfo["accountId"] = accountID
        }
        if let entitlement = entitlement?.trimmingCharacters(in: .whitespacesAndNewlines), !entitlement.isEmpty {
            userInfo["entitlement"] = entitlement
        }
        center.post(
            name: .goatCloudAuthSessionDidUpdate,
            object: nil,
            userInfo: userInfo.isEmpty ? nil : userInfo
        )
    }

    static func postFromEncodedSessionJSON(_ rawJSON: String, center: NotificationCenter = .default) {
        if let data = rawJSON.data(using: .utf8),
           let decoded = try? JSONDecoder().decode(EncodedSessionSummary.self, from: data) {
            postSessionUpdated(accountID: decoded.accountId, entitlement: decoded.entitlement, center: center)
        } else {
            postSessionCleared(center: center)
        }
    }

    static func postSessionCleared(center: NotificationCenter = .default) {
        center.post(name: .goatCloudAuthSessionDidUpdate, object: nil, userInfo: nil)
    }
}
