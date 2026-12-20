import CryptoKit
import Foundation

public extension Notification.Name {
    /// Posted when `HostFrame::NotificationDismissed` arrives so OS notification banners & badge stay in sync.
    static let goatLiveNotificationDismissed = Notification.Name("si.goat.native.liveNotificationDismissed")
    /// Posted when `HostFrame::PhoneAlert` arrives over a paired phone socket.
    static let goatLivePhoneAlert = Notification.Name("si.goat.native.livePhoneAlert")
    /// Posted when `HostFrame::TemporaryWebSessionAlert` arrives on an Owner phone socket.
    static let goatLiveTemporaryWebSessionAlert = Notification.Name("si.goat.native.liveTemporaryWebSessionAlert")
    /// Posted when the user taps an OS notification carrying a routable `GoatDeepLink`.
    static let goatNotificationDeepLinkDidReceive = Notification.Name("si.goat.native.notificationDeepLinkDidReceive")
    /// Posted when `GoatSuspensionDriver` fires its 10s peer-release or 30s direct-close background quiesce mark.
    static let goatBackgroundQuiesceMarkDidFire = Notification.Name("si.goat.native.backgroundQuiesceMarkDidFire")
    /// Posted when iOS Low Power Mode changes (`NSProcessInfoPowerStateDidChange`).
    static let goatLowPowerModeDidChange = Notification.Name("si.goat.native.lowPowerModeDidChange")
    /// Posted when the mobile cloud auth session updates (sign-in, refresh, sign-out) so APNs push
    /// registration re-syncs with the latest cloud relay entitlement token.
    static let goatCloudAuthSessionDidUpdate = Notification.Name("si.goat.native.cloudAuthSessionDidUpdate")
}

/// Client surface presence sent via `ClientFrame::SetClientPresence` (`crates/goat2-contracts/src/notifications.rs`).
public struct ClientPresenceState: Sendable, Equatable {
    public let focused: Bool
    public let visible: Bool
    public let mode: String?
    public let activeThreadIDs: [String]
    public let selectedInboxRequestID: String?
    public let voiceActive: Bool
    public let bannersDeliverable: Bool

    public init(
        focused: Bool,
        visible: Bool,
        mode: String? = nil,
        activeThreadIDs: [String] = [],
        selectedInboxRequestID: String? = nil,
        voiceActive: Bool = false,
        bannersDeliverable: Bool = true
    ) {
        self.focused = focused
        self.visible = visible
        self.mode = mode
        self.activeThreadIDs = activeThreadIDs
        self.selectedInboxRequestID = selectedInboxRequestID
        self.voiceActive = voiceActive
        self.bannersDeliverable = bannersDeliverable
    }
}

/// Host-emitted `HostFrame::NotificationDismissed` event (`crates/goat2-contracts/src/subscribe/host_frame_status.rs`).
public struct HostNotificationDismissEvent: Sendable, Equatable {
    public enum Reason: String, Sendable, Equatable {
        case requestResolved = "request_resolved"
        case threadRead = "thread_read"
    }

    public let environmentID: String
    public let sequence: UInt64
    public let threadID: String
    public let requestID: String?
    public let reason: Reason
    public let threadOpenAsks: UInt32
    public let badgeCount: UInt32?

    public init(
        environmentID: String,
        sequence: UInt64,
        threadID: String,
        requestID: String?,
        reason: Reason,
        threadOpenAsks: UInt32,
        badgeCount: UInt32?
    ) {
        self.environmentID = environmentID
        self.sequence = sequence
        self.threadID = threadID
        self.requestID = requestID
        self.reason = reason
        self.threadOpenAsks = threadOpenAsks
        self.badgeCount = badgeCount
    }
}

public extension HostPhoneAlertEvent {
    /// Resolves the routable deep link for tapping this alert banner.
    var deepLink: GoatDeepLink {
        if kind == .botReply, let botID, !botID.isEmpty {
            return .detail(.goatBot(botId: botID, rosterEnvironmentId: environmentID.isEmpty ? nil : environmentID))
        }
        let scoped = environmentID.isEmpty
            ? threadID
            : HostScopedThreadID.format(environmentID: environmentID, threadID: threadID)
        return .detail(.thread(.existing(GoatThreadRef(environmentId: environmentID, threadId: scoped))))
    }
}

/// Host-emitted `HostFrame::TemporaryWebSessionAlert` event (`crates/goat2-contracts/src/web_session.rs`).
public struct HostTemporaryWebSessionAlertEvent: Sendable, Equatable {
    public let environmentID: String
    public let sessionID: String
    public let origin: String
    public let browserLabel: String?
    public let ipRegion: String?
    public let createdAt: String
    public let expiresAt: String

    public init(
        environmentID: String,
        sessionID: String,
        origin: String,
        browserLabel: String? = nil,
        ipRegion: String? = nil,
        createdAt: String,
        expiresAt: String
    ) {
        self.environmentID = environmentID
        self.sessionID = sessionID
        self.origin = origin
        self.browserLabel = browserLabel
        self.ipRegion = ipRegion
        self.createdAt = createdAt
        self.expiresAt = expiresAt
    }
}

/// Push gateway coordinates advertised by a paired host on `phone_hello`.
public struct HostPushTarget: Sendable, Equatable {
    public let baseURL: String
    public let accountID: String
    public let entitlement: String

    public init(baseURL: String, accountID: String, entitlement: String) {
        self.baseURL = baseURL
        self.accountID = accountID
        self.entitlement = entitlement
    }
}

/// Optional live client seam for `set_client_presence` heartbeats and APNs device-token registration.
public protocol LivePresenceAndPushClient: AnyObject, Sendable {
    func updateClientPresence(_ state: ClientPresenceState)
    func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String)
    func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?)
}

public extension LivePresenceAndPushClient {
    func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) {
        _ = entitlement
        _ = accountID
    }
}

/// Optional live client seam for system memory warnings (Cat 7 P0).
public protocol LiveMemoryTrimClient: AnyObject, Sendable {
    @discardableResult
    func trimMemoryForSystemWarning() -> NativeTrimReport
}

/// Optional live client seam for 10s/30s background quiesce and Low Power Mode socket shedding (Cat 10 P0).
public protocol LiveBackgroundQuiesceClient: AnyObject, Sendable {
    func quiesceBackgroundSockets(keepActiveMachine: Bool, reason: String)
}

/// Holds thread-safe presence sequence numbers, APNs token state, cloud relay entitlement resolution,
/// push-registration fingerprints, and stale-account unregistration records when paired machines are removed.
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

    private let lock = NSLock()
    let pushQueue = DispatchQueue(label: "si.goat.native.push-registration", qos: .utility)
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
            let current = authUpdateObserver
            authUpdateObserver = nil
            return current
        }) {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    func setPushSyncTrigger(_ trigger: @escaping @Sendable () -> Void) {
        lock.withLock {
            onPendingPushSyncNeeded = trigger
        }
    }

    func recordLatestPresence(_ presence: ClientPresenceState) {
        lock.withLock {
            latestPresence = presence
        }
    }

    /// Encodes a `set_client_presence` frame for `socketID` scoped to `environmentID`.
    /// Returns `nil` when `force == false` and the effective wire payload for `socketID` is unchanged.
    func nextPresenceFrameJSON(
        socketID: String,
        environmentID: String?,
        presence: ClientPresenceState,
        force: Bool = false
    ) -> String? {
        let scopedThreads = Self.scopedActiveThreadIDs(presence: presence, forEnvironmentID: environmentID)
        let dedupKey = Self.presenceDedupKey(state: presence, scopedThreads: scopedThreads)
        let seq: UInt64? = lock.withLock {
            latestPresence = presence
            if !force, lastSentPresenceKeyBySocket[socketID] == dedupKey {
                return nil
            }
            lastSentPresenceKeyBySocket[socketID] = dedupKey
            let next = (presenceSeqBySocket[socketID] ?? 0) &+ 1
            presenceSeqBySocket[socketID] = next
            return next
        }
        guard let seq else { return nil }
        return Self.encodePresenceFrame(seq: seq, state: presence, activeThreadIDs: scopedThreads)
    }

    func currentPresence() -> ClientPresenceState {
        lock.withLock { latestPresence }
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
                let stillReferencedByTarget = pushTargetsByEnv.values.contains {
                    Self.accountKey(for: $0) == acctKey
                }
                if active.environmentIDs.isEmpty && !stillReferencedByTarget {
                    activeRegistrationsByAccount.removeValue(forKey: acctKey)
                    registeredFingerprints.removeValue(forKey: acctKey)
                    pendingUnregistrationsByAccount[acctKey] = PendingPushUnregistration(
                        accountKey: acctKey,
                        target: active.target,
                        deviceID: active.deviceID,
                        noiseKeyB64: active.noiseKeyB64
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

    func pushTarget(for environmentID: String) -> HostPushTarget? {
        lock.withLock { pushTargetsByEnv[environmentID] }
    }

    func setCloudEntitlementReader(_ reader: (@Sendable (_ accountID: String) -> String?)?) {
        lock.withLock {
            cloudEntitlementReader = reader
        }
    }

    func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) {
        let trimmedEntitlement = entitlement?.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedAccount = accountID?.trimmingCharacters(in: .whitespacesAndNewlines)
        lock.withLock {
            if let trimmedAccount, !trimmedAccount.isEmpty {
                if let trimmedEntitlement, !trimmedEntitlement.isEmpty {
                    cloudEntitlementsByAccount[trimmedAccount] = trimmedEntitlement
                } else {
                    cloudEntitlementsByAccount.removeValue(forKey: trimmedAccount)
                }
            } else if let trimmedEntitlement, !trimmedEntitlement.isEmpty {
                fallbackCloudEntitlement = trimmedEntitlement
            } else {
                fallbackCloudEntitlement = nil
                cloudEntitlementsByAccount.removeAll()
            }
        }
    }

    func clearInMemoryCloudEntitlements() {
        lock.withLock {
            fallbackCloudEntitlement = nil
            cloudEntitlementsByAccount.removeAll()
        }
    }

    func ensureAuthUpdateObserver(onUpdate: @escaping @Sendable (_ entitlement: String?, _ accountID: String?) -> Void) {
        let alreadyAttached = lock.withLock { authUpdateObserver != nil }
        guard !alreadyAttached else { return }
        let observer = NotificationCenter.default.addObserver(
            forName: .goatCloudAuthSessionDidUpdate,
            object: nil,
            queue: nil
        ) { notification in
            let entitlement = notification.userInfo?["entitlement"] as? String
            let accountID = notification.userInfo?["accountId"] as? String
            onUpdate(entitlement, accountID)
        }
        let keep: Bool = lock.withLock {
            if authUpdateObserver != nil { return false }
            authUpdateObserver = observer
            return true
        }
        if !keep {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    func resolveEntitlement(
        for target: HostPushTarget,
        keychainAccessGroup: String?
    ) -> String {
        let direct = target.entitlement.trimmingCharacters(in: .whitespacesAndNewlines)
        if !direct.isEmpty {
            return direct
        }
        let (inMemory, reader): (String?, (@Sendable (String) -> String?)?) = lock.withLock {
            let cached = cloudEntitlementsByAccount[target.accountID] ?? fallbackCloudEntitlement
            return (cached, cloudEntitlementReader)
        }
        if let inMemory, !inMemory.isEmpty {
            return inMemory
        }
        if let reader {
            let value = reader(target.accountID)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if !value.isEmpty { return value }
        }
        return Self.readEntitlementFromCloudKeychain(
            accountID: target.accountID,
            accessGroup: keychainAccessGroup
        ) ?? ""
    }

    static func readEntitlementFromCloudKeychain(
        accountID: String,
        accessGroup: String?,
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend()
    ) -> String? {
        let storage = MobileCloudKeychainStorage(group: accessGroup, backend: backend)
        guard let raw = try? storage.getSecret(key: cloudSessionSecretKey),
              !raw.isEmpty,
              let data = raw.data(using: .utf8),
              let session = try? JSONDecoder().decode(StoredCloudSessionEntitlement.self, from: data) else {
            return nil
        }
        guard session.accountId.trimmingCharacters(in: .whitespacesAndNewlines) == accountID else {
            return nil
        }
        let trimmed = session.entitlement?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? nil : trimmed
    }

    func enqueuePushSync(_ work: @escaping @Sendable () -> Void) {
        let shouldStart: Bool = lock.withLock {
            pushSyncPending = true
            guard !isPushSyncRunning else { return false }
            isPushSyncRunning = true
            return true
        }
        guard shouldStart else { return }
        pushQueue.async { [weak self] in
            guard let self else { return }
            while true {
                self.lock.withLock { self.pushSyncPending = false }
                work()
                let keepGoing: Bool = self.lock.withLock {
                    if self.pushSyncPending { return true }
                    self.isPushSyncRunning = false
                    return false
                }
                if !keepGoing { return }
            }
        }
    }

    func recordApnsToken(hex: String, environment: String) -> Bool {
        let trimmed = hex.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmed.isEmpty, trimmed.allSatisfy({ $0.isHexDigit }) else { return false }
        let env = environment == "sandbox" ? "sandbox" : "production"
        lock.withLock {
            apnsTokenHex = trimmed
            apnsEnvironment = env
        }
        return true
    }

    func pendingPushUnregistrations() -> [PendingPushUnregistration] {
        lock.withLock {
            Array(pendingUnregistrationsByAccount.values)
        }
    }

    func markUnregistered(accountKey: String) {
        lock.withLock {
            pendingUnregistrationsByAccount.removeValue(forKey: accountKey)
            registeredFingerprints.removeValue(forKey: accountKey)
            activeRegistrationsByAccount.removeValue(forKey: accountKey)
        }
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

    func pendingPushCandidates(
        pairedEnvironments: [String],
        phoneKeyRefByEnv: [String: String] = [:]
    ) -> [PendingPushCandidate] {
        lock.withLock {
            guard let tokenHex = apnsTokenHex, !tokenHex.isEmpty else { return [] }
            let env = apnsEnvironment
            var envIDsByAccount: [String: Set<String>] = [:]
            var entriesByAccount: [String: [(envID: String, target: HostPushTarget, keyRef: String)]] = [:]
            for envID in pairedEnvironments.sorted() {
                guard let target = pushTargetsByEnv[envID] else { continue }
                let acctKey = Self.accountKey(for: target)
                let keyRef = phoneKeyRefByEnv[envID] ?? LegacyExpoSecureStoreKeys.phoneIdentityV1
                envIDsByAccount[acctKey, default: []].insert(envID)
                entriesByAccount[acctKey, default: []].append((envID, target, keyRef))
            }
            var out: [PendingPushCandidate] = []
            for acctKey in entriesByAccount.keys.sorted() {
                guard let entries = entriesByAccount[acctKey] else { continue }
                let allEnvs = envIDsByAccount[acctKey] ?? []
                // RN `penPushRegistration.ts:183-188`: prefer machines that already advertise a non-empty
                // entitlement first, preserving lowest-sorted order within each tier and keeping remaining
                // paired hosts as fallbacks if the first host fails.
                let ordered = entries.sorted { lhs, rhs in
                    let lhsHas = !lhs.target.entitlement.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    let rhsHas = !rhs.target.entitlement.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    if lhsHas != rhsHas { return lhsHas }
                    return lhs.envID < rhs.envID
                }
                for entry in ordered {
                    out.append(PendingPushCandidate(
                        environmentID: entry.envID,
                        environmentIDs: allEnvs,
                        target: entry.target,
                        tokenHex: tokenHex,
                        environment: env,
                        phoneKeyRef: entry.keyRef,
                        accountKey: acctKey
                    ))
                }
            }
            return out
        }
    }

    func registrationFingerprint(
        target: HostPushTarget,
        deviceID: String,
        tokenHex: String,
        environment: String,
        entitlement: String,
        phoneKeyRef: String = ""
    ) -> String {
        let entitlementHash = Self.sha256Hex(entitlement)
        return Self.sha256Hex(
            "\(target.baseURL)\n\(target.accountID)\n\(deviceID)\nios\n\(tokenHex)\n\(environment)\n\(entitlementHash)\n\(phoneKeyRef)"
        )
    }

    func isRegistered(accountKey: String, fingerprint: String, environmentIDs: Set<String>) -> Bool {
        lock.withLock {
            guard registeredFingerprints[accountKey] == fingerprint else { return false }
            if var active = activeRegistrationsByAccount[accountKey] {
                active.environmentIDs = environmentIDs
                activeRegistrationsByAccount[accountKey] = active
            }
            return true
        }
    }

    func markRegistered(
        accountKey: String,
        fingerprint: String,
        environmentIDs: Set<String>,
        target: HostPushTarget,
        deviceID: String,
        phoneKeyRef: String,
        noiseKeyB64: String
    ) {
        lock.withLock {
            registeredFingerprints[accountKey] = fingerprint
            pendingUnregistrationsByAccount.removeValue(forKey: accountKey)
            activeRegistrationsByAccount[accountKey] = RegisteredPushAccount(
                environmentIDs: environmentIDs,
                target: target,
                deviceID: deviceID,
                phoneKeyRef: phoneKeyRef,
                noiseKeyB64: noiseKeyB64,
                accountKey: accountKey,
                fingerprint: fingerprint
            )
        }
    }

    func shouldAcceptDismiss(environmentID: String, socketID: String, sequence: UInt64) -> Bool {
        let key = "\(environmentID)\u{0000}\(socketID)"
        return lock.withLock {
            if let last = dismissSeqByEnvSocket[key], sequence <= last {
                return false
            }
            dismissSeqByEnvSocket[key] = sequence
            return true
        }
    }

    private static func accountKey(for target: HostPushTarget) -> String {
        "\(target.baseURL)\n\(target.accountID)"
    }

    static func resolvePairedDeviceID(
        pairedPhoneID: String?,
        phoneIdentity: PenPhoneIdentityRecord
    ) -> String {
        if let pairedPhoneID = pairedPhoneID?.trimmingCharacters(in: .whitespacesAndNewlines),
           !pairedPhoneID.isEmpty,
           Self.isValidPushDeviceID(pairedPhoneID) {
            return pairedPhoneID
        }
        let keyMaterial = phoneIdentity.signPubB64.trimmingCharacters(in: .whitespacesAndNewlines)
        let fallbackSeed = keyMaterial.isEmpty
            ? phoneIdentity.noisePubB64.trimmingCharacters(in: .whitespacesAndNewlines)
            : keyMaterial
        let suffix = String(sha256Hex(fallbackSeed.isEmpty ? phoneIdentity.noiseKeyB64 : fallbackSeed).prefix(24))
        return "paired-\(suffix)"
    }

    private static func isValidPushDeviceID(_ id: String) -> Bool {
        guard !id.isEmpty, id.count <= 128, !id.contains("..") else { return false }
        return id.utf8.allSatisfy { byte in
            (byte >= 48 && byte <= 57) // 0-9
                || (byte >= 65 && byte <= 90) // A-Z
                || (byte >= 97 && byte <= 122) // a-z
                || byte == 95 || byte == 45 || byte == 46 // _ - .
        }
    }

    private static func sha256Hex(_ text: String) -> String {
        let digest = SHA256.hash(data: Data(text.utf8))
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    /// Mirrors RN `buildMobilePresencePayload` (`mobilePresence.ts:52-65`):
    /// - When unfocused/backgrounded, never report `activeThreadIds` (so push alerts are not suppressed).
    /// - When a thread ID is environment-scoped (`envA::thr-1`), send it ONLY on `envA`'s socket.
    static func scopedActiveThreadIDs(
        presence: ClientPresenceState,
        forEnvironmentID environmentID: String?
    ) -> [String] {
        guard presence.focused && presence.visible else { return [] }
        var out: [String] = []
        var seen = Set<String>()
        for raw in presence.activeThreadIDs {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { continue }
            if let scopedEnv = HostScopedThreadID.environmentID(from: trimmed),
               let environmentID,
               !environmentID.isEmpty,
               scopedEnv != environmentID {
                continue
            }
            let rawThread = HostScopedThreadID.rawThreadID(from: trimmed)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !rawThread.isEmpty, seen.insert(rawThread).inserted else { continue }
            out.append(rawThread)
        }
        return out
    }

    private static func presenceDedupKey(state: ClientPresenceState, scopedThreads: [String]) -> String {
        let mode = state.mode?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let req = state.selectedInboxRequestID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return [
            state.focused ? "1" : "0",
            state.visible ? "1" : "0",
            mode,
            scopedThreads.joined(separator: ","),
            req,
            state.voiceActive ? "1" : "0",
            state.bannersDeliverable ? "1" : "0",
        ].joined(separator: "\u{0000}")
    }

    static func encodePresenceFrame(
        seq: UInt64,
        state: ClientPresenceState,
        activeThreadIDs: [String]? = nil
    ) -> String {
        var payload: [String: Any] = [
            "type": "set_client_presence",
            "seq": seq,
            "deviceKind": "mobile",
            "focused": state.focused,
            "visible": state.visible,
            "voiceActive": state.voiceActive,
            "bannersDeliverable": state.bannersDeliverable,
        ]
        if let mode = state.mode?.trimmingCharacters(in: .whitespacesAndNewlines), !mode.isEmpty {
            payload["mode"] = mode
        }
        let cleanThreads = activeThreadIDs ?? scopedActiveThreadIDs(presence: state, forEnvironmentID: nil)
        if !cleanThreads.isEmpty {
            payload["activeThreadIds"] = cleanThreads
        }
        if let req = state.selectedInboxRequestID?.trimmingCharacters(in: .whitespacesAndNewlines), !req.isEmpty {
            payload["selectedInboxRequestId"] = req
        }
        return LiveGoatCoreClientProjections.encodeJSON(payload)
    }
}

/// Process-wide pending notification deep-link buffer so cold-start taps before `GoatAppRootView`
/// mounts are replayed once the root view appears.
public final class PendingNotificationDeepLinkStore: @unchecked Sendable {
    public static let shared = PendingNotificationDeepLinkStore()
    private let lock = NSLock()
    private var pendingLink: GoatDeepLink?

    public init() {}

    public func store(_ link: GoatDeepLink) {
        lock.withLock { pendingLink = link }
        NotificationCenter.default.post(
            name: .goatNotificationDeepLinkDidReceive,
            object: nil,
            userInfo: ["link": link]
        )
    }

    public func takePending() -> GoatDeepLink? {
        lock.withLock {
            let link = pendingLink
            pendingLink = nil
            return link
        }
    }
}

extension CutoverGatedGoatCoreClient: LivePresenceAndPushClient {
    public func updateClientPresence(_ state: ClientPresenceState) {
        guard cutoverGate.allowsClientStartupSync else { return }
        (underlying as? any LivePresenceAndPushClient)?.updateClientPresence(state)
    }

    public func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String) {
        guard cutoverGate.allowsClientStartupSync else { return }
        (underlying as? any LivePresenceAndPushClient)?.registerApnsDeviceTokenHex(tokenHex, environment: environment)
    }

    public func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) {
        guard cutoverGate.allowsClientStartupSync else { return }
        (underlying as? any LivePresenceAndPushClient)?.updateCloudRelayEntitlement(entitlement, accountID: accountID)
    }
}

extension DeferredLiveGoatCoreClient: LivePresenceAndPushClient {
    func updateClientPresence(_ state: ClientPresenceState) {
        (resolvedClientIfReady() as? any LivePresenceAndPushClient)?.updateClientPresence(state)
    }

    func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String) {
        (resolvedClientIfReady() as? any LivePresenceAndPushClient)?.registerApnsDeviceTokenHex(tokenHex, environment: environment)
    }

    func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) {
        (resolvedClientIfReady() as? any LivePresenceAndPushClient)?.updateCloudRelayEntitlement(entitlement, accountID: accountID)
    }
}

extension LiveGoatCoreClient: LiveMemoryTrimClient, LiveBackgroundQuiesceClient {
    @discardableResult
    public func trimMemoryForSystemWarning() -> NativeTrimReport {
        lock.withLock {
            uploadedAttachmentPreviewsByKey.removeAll()
            uploadedAttachmentPreviewOrder.removeAll()
            uploadedAttachmentPreviewTotalBytes = 0
        }
        return bridge.trimMemory()
    }

    public func quiesceBackgroundSockets(keepActiveMachine: Bool, reason: String) {
        let (closedSockets, affectedEnvs): ([String], [String]) = lock.withLock {
            var keepEnvID: String?
            if keepActiveMachine, let active = activeMachineID {
                if pairedMachines[active] != nil {
                    keepEnvID = active
                } else if let peer = frames.catalog.fleetPeer(
                    nodeID: active,
                    connectedTransports: Set(socketIDByEnv.keys)
                ) {
                    keepEnvID = peer.transportEnvironmentID
                }
            }
            var socketsToClose: [String] = []
            var envsClosed: [String] = []
            for envID in machineOrder {
                if let keepEnvID, envID == keepEnvID {
                    continue
                }
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: envID)
                var closedForEnv = false
                if let activeSock = socketIDByEnv.removeValue(forKey: envID) {
                    socketsToClose.append(activeSock)
                    closedForEnv = true
                }
                if let pendingSock = pendingSocketIDByEnv.removeValue(forKey: envID) {
                    socketsToClose.append(pendingSock)
                    closedForEnv = true
                }
                if closedForEnv {
                    subscribedThreadsByEnv.removeValue(forKey: envID)
                    lastDrainedSocketIDByEnv.removeValue(forKey: envID)
                    invalidateOfflineShellSummaryLocked()
                    if !revokedEnvIDs.contains(envID) {
                        connectionStatusByEnv[envID] = .offline
                    }
                    envsClosed.append(envID)
                }
            }
            return (socketsToClose, envsClosed)
        }
        guard !closedSockets.isEmpty else { return }
        for sock in closedSockets {
            presenceAndPush.clearSocket(sock)
            bridge.closeManagedSocket(socketID: sock, reason: reason)
        }
        for envID in affectedEnvs {
            failPendingRPCs(for: envID, error: GoatCoreError.environmentOffline(environmentID: envID))
        }
        notifyWorkspaceChanged()
    }
}

extension LiveGoatCoreClient: LivePresenceAndPushClient {
    public func updateClientPresence(_ state: ClientPresenceState) {
        presenceAndPush.recordLatestPresence(state)
        let sockets: [(envID: String, socketID: String)] = lock.withLock {
            socketIDByEnv.map { (envID: $0.key, socketID: $0.value) }
        }
        for pair in sockets {
            if let frameJSON = presenceAndPush.nextPresenceFrameJSON(
                socketID: pair.socketID,
                environmentID: pair.envID,
                presence: state
            ) {
                try? bridge.sendRawText(socketID: pair.socketID, text: frameJSON)
            }
        }
    }

    func sendCurrentClientPresence(socketID: String) {
        let envID = lock.withLock {
            socketIDByEnv.first(where: { $0.value == socketID })?.key
        }
        let state = presenceAndPush.currentPresence()
        if let frameJSON = presenceAndPush.nextPresenceFrameJSON(
            socketID: socketID,
            environmentID: envID,
            presence: state,
            force: true
        ) {
            try? bridge.sendRawText(socketID: socketID, text: frameJSON)
        }
    }

    public func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String) {
        wirePushSyncTrigger()
        attachCloudAuthPushObserverIfNeeded()
        guard presenceAndPush.recordApnsToken(hex: tokenHex, environment: environment) else { return }
        syncPendingPushRegistrations()
    }

    public func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) {
        attachCloudAuthPushObserverIfNeeded()
        presenceAndPush.updateCloudRelayEntitlement(entitlement, accountID: accountID)
        syncPendingPushRegistrations()
    }

    func handlePushTargetAdvertised(environmentID: String, target: HostPushTarget) {
        wirePushSyncTrigger()
        attachCloudAuthPushObserverIfNeeded()
        presenceAndPush.recordPushTarget(target, for: environmentID)
        syncPendingPushRegistrations()
    }

    private func attachCloudAuthPushObserverIfNeeded() {
        presenceAndPush.ensureAuthUpdateObserver { [weak self] entitlement, accountID in
            guard let self else { return }
            if entitlement != nil || accountID != nil {
                self.presenceAndPush.updateCloudRelayEntitlement(entitlement, accountID: accountID)
            } else {
                // Generic auth update (sign-out or Keychain refresh without userInfo): drop stale
                // in-memory tokens so `resolveEntitlement` re-reads fresh Keychain state or fails closed.
                self.presenceAndPush.clearInMemoryCloudEntitlements()
            }
            self.syncPendingPushRegistrations()
        }
    }

    func handleNotificationDismissedFrame(environmentID: String, socketID: String, event: HostNotificationDismissEvent) {
        guard presenceAndPush.shouldAcceptDismiss(
            environmentID: environmentID,
            socketID: socketID,
            sequence: event.sequence
        ) else {
            return
        }
        NotificationCenter.default.post(
            name: .goatLiveNotificationDismissed,
            object: nil,
            userInfo: ["event": event]
        )
    }

    private func wirePushSyncTrigger() {
        presenceAndPush.setPushSyncTrigger { [weak self] in
            self?.syncPendingPushRegistrations()
        }
    }

    func syncPendingPushRegistrations() {
        wirePushSyncTrigger()
        presenceAndPush.enqueuePushSync { [weak self] in
            self?.runPushRegistrationPass()
        }
    }

    /// Waits for all queued APNs push registrations on the background serial queue to settle (for deterministic tests).
    func waitForPushRegistrationIdle() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            presenceAndPush.pushQueue.async {
                continuation.resume()
            }
        }
    }

    private func runPushRegistrationPass() {
        // 1. Unregister stale push accounts whose last paired machine was removed (RN `penPushRegistration.ts:199-227`).
        let stale = presenceAndPush.pendingPushUnregistrations()
        for item in stale {
            let unregEntitlement = presenceAndPush.resolveEntitlement(
                for: item.target,
                keychainAccessGroup: identity.keychainAccessGroup
            )
            do {
                try bridge.unregisterPushDevice(
                    noiseKeyB64: item.noiseKeyB64,
                    baseUrl: item.target.baseURL,
                    accountId: item.target.accountID,
                    deviceId: item.deviceID,
                    entitlement: unregEntitlement,
                    timeoutMs: 15_000
                )
                presenceAndPush.markUnregistered(accountKey: item.accountKey)
            } catch {
                // Never log raw entitlement or keys; leave queued for next sync retry.
                GoatCoreLog.warning("APNs push device unregistration deferred for account=\(item.target.accountID)")
            }
        }

        // 2. Register active push accounts for currently paired machines.
        let (pairedIDs, phoneKeyRefByEnv): ([String], [String: String]) = lock.withLock {
            var refs: [String: String] = [:]
            for envID in machineOrder {
                if let keyRef = pairedMachines[envID]?.phoneKeyRef, !keyRef.isEmpty {
                    refs[envID] = keyRef
                }
            }
            return (machineOrder, refs)
        }
        let candidates = presenceAndPush.pendingPushCandidates(
            pairedEnvironments: pairedIDs,
            phoneKeyRefByEnv: phoneKeyRefByEnv
        )
        guard !candidates.isEmpty else { return }

        struct ResolvedPushCandidate {
            let item: LivePresenceAndPushState.PendingPushCandidate
            let entitlement: String
            let phoneIdentity: PenPhoneIdentityRecord
            let deviceID: String
            let fingerprint: String
        }

        var resolvedCandidates: [ResolvedPushCandidate] = []
        resolvedCandidates.reserveCapacity(candidates.count)
        var succeededAccounts = Set<String>()

        for item in candidates {
            let machine = lock.withLock { pairedMachines[item.environmentID] }
            guard let machine else { continue }
            let entitlement = presenceAndPush.resolveEntitlement(
                for: item.target,
                keychainAccessGroup: identity.keychainAccessGroup
            )
            // Rust Pen push relay returns HTTP 401 ("relay entitlement required") on an empty Bearer token.
            // Fail closed and stay pending until the cloud auth session provides a real relay entitlement.
            guard !entitlement.isEmpty else { continue }
            guard let phoneIdentity = try? LiveGoatCoreClientPairing.loadPhoneIdentity(
                for: machine,
                bridge: bridge,
                store: machineStore
            ) else {
                continue
            }
            let deviceID = LivePresenceAndPushState.resolvePairedDeviceID(
                pairedPhoneID: frames.phoneID(for: item.environmentID),
                phoneIdentity: phoneIdentity
            )
            let fingerprint = presenceAndPush.registrationFingerprint(
                target: item.target,
                deviceID: deviceID,
                tokenHex: item.tokenHex,
                environment: item.environment,
                entitlement: entitlement,
                phoneKeyRef: item.phoneKeyRef
            )
            if presenceAndPush.isRegistered(
                accountKey: item.accountKey,
                fingerprint: fingerprint,
                environmentIDs: item.environmentIDs
            ) {
                succeededAccounts.insert(item.accountKey)
                continue
            }
            resolvedCandidates.append(ResolvedPushCandidate(
                item: item,
                entitlement: entitlement,
                phoneIdentity: phoneIdentity,
                deviceID: deviceID,
                fingerprint: fingerprint
            ))
        }

        for candidate in resolvedCandidates {
            let item = candidate.item
            if succeededAccounts.contains(item.accountKey) { continue }
            do {
                try bridge.registerPushDevice(
                    noiseKeyB64: candidate.phoneIdentity.noiseKeyB64,
                    baseUrl: item.target.baseURL,
                    accountId: item.target.accountID,
                    deviceId: candidate.deviceID,
                    platform: "ios",
                    pushToken: item.tokenHex,
                    environment: item.environment,
                    entitlement: candidate.entitlement,
                    timeoutMs: 15_000
                )
                let resolvedTarget = HostPushTarget(
                    baseURL: item.target.baseURL,
                    accountID: item.target.accountID,
                    entitlement: candidate.entitlement
                )
                presenceAndPush.markRegistered(
                    accountKey: item.accountKey,
                    fingerprint: candidate.fingerprint,
                    environmentIDs: item.environmentIDs,
                    target: resolvedTarget,
                    deviceID: candidate.deviceID,
                    phoneKeyRef: item.phoneKeyRef,
                    noiseKeyB64: candidate.phoneIdentity.noiseKeyB64
                )
                succeededAccounts.insert(item.accountKey)
            } catch {
                // Never log raw pushToken or entitlement; fall through to any remaining paired host for this account.
                GoatCoreLog.warning("APNs push device registration deferred for env=\(item.environmentID)")
            }
        }
    }
}
