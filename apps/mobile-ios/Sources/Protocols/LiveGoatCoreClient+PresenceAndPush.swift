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

/// Host-emitted `HostFrame::PhoneAlert` event (`crates/goat2-contracts/src/subscribe/host_frame_status.rs`).
public struct HostPhoneAlertEvent: Sendable, Equatable {
    public enum Kind: String, Sendable, Equatable {
        case needsYou = "needs_you"
        case botReply = "bot_reply"
        case turnCompleted = "turn_completed"
        case turnFailed = "turn_failed"
    }

    public let environmentID: String
    public let eventID: String
    public let kind: Kind
    public let threadID: String
    public let botID: String?
    public let requestID: String?
    public let preview: String?
    public let viaPush: Bool

    public init(
        environmentID: String,
        eventID: String,
        kind: Kind,
        threadID: String,
        botID: String? = nil,
        requestID: String? = nil,
        preview: String? = nil,
        viaPush: Bool = false
    ) {
        self.environmentID = environmentID
        self.eventID = eventID
        self.kind = kind
        self.threadID = threadID
        self.botID = botID
        self.requestID = requestID
        self.preview = preview
        self.viaPush = viaPush
    }

    /// Resolves the routable deep link for tapping this alert banner.
    public var deepLink: GoatDeepLink {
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

/// Holds thread-safe presence sequence numbers, APNs token state, cloud relay entitlement resolution,
/// and push-registration fingerprints.
final class LivePresenceAndPushState: @unchecked Sendable {
    private static let cloudSessionSecretKey = "signed-mobile-session"

    private struct StoredCloudSessionEntitlement: Decodable {
        let accountId: String
        let entitlement: String?
    }

    private let lock = NSLock()
    let pushQueue = DispatchQueue(label: "si.goat.native.push-registration", qos: .utility)
    private var isPushSyncRunning = false
    private var pushSyncPending = false
    private var presenceSeqBySocket: [String: UInt64] = [:]
    private var latestPresence = ClientPresenceState(focused: true, visible: true, mode: "bots")
    private var apnsTokenHex: String?
    private var apnsEnvironment: String = "production"
    private var pushTargetsByEnv: [String: HostPushTarget] = [:]
    private var registeredFingerprints: [String: String] = [:]
    private var dismissSeqByEnvSocket: [String: UInt64] = [:]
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

    func recordLatestPresence(_ presence: ClientPresenceState) {
        lock.withLock {
            latestPresence = presence
        }
    }

    func nextPresenceFrameJSON(socketID: String, presence: ClientPresenceState) -> String {
        let seq: UInt64 = lock.withLock {
            latestPresence = presence
            let next = (presenceSeqBySocket[socketID] ?? 0) &+ 1
            presenceSeqBySocket[socketID] = next
            return next
        }
        return Self.encodePresenceFrame(seq: seq, state: presence)
    }

    func currentPresence() -> ClientPresenceState {
        lock.withLock { latestPresence }
    }

    func clearSocket(_ socketID: String) {
        _ = lock.withLock {
            presenceSeqBySocket.removeValue(forKey: socketID)
        }
    }

    func clearEnvironment(_ environmentID: String) {
        lock.withLock {
            pushTargetsByEnv.removeValue(forKey: environmentID)
            dismissSeqByEnvSocket = dismissSeqByEnvSocket.filter { !$0.key.hasPrefix("\(environmentID)\u{0000}") }
        }
    }

    func recordPushTarget(_ target: HostPushTarget, for environmentID: String) {
        lock.withLock {
            pushTargetsByEnv[environmentID] = target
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

    struct PendingPushCandidate: Sendable {
        let environmentID: String
        let target: HostPushTarget
        let tokenHex: String
        let environment: String
        let accountKey: String
    }

    func pendingPushCandidates(pairedEnvironments: [String]) -> [PendingPushCandidate] {
        lock.withLock {
            guard let tokenHex = apnsTokenHex, !tokenHex.isEmpty else { return [] }
            let env = apnsEnvironment
            var out: [PendingPushCandidate] = []
            for envID in pairedEnvironments.sorted() {
                guard let target = pushTargetsByEnv[envID] else { continue }
                let acctKey = "\(target.baseURL)\n\(target.accountID)"
                out.append(PendingPushCandidate(
                    environmentID: envID,
                    target: target,
                    tokenHex: tokenHex,
                    environment: env,
                    accountKey: acctKey
                ))
            }
            return out
        }
    }

    func registrationFingerprint(
        target: HostPushTarget,
        deviceID: String,
        tokenHex: String,
        environment: String,
        entitlement: String
    ) -> String {
        let entitlementHash = Self.sha256Hex(entitlement)
        return Self.sha256Hex(
            "\(target.baseURL)\n\(target.accountID)\n\(deviceID)\nios\n\(tokenHex)\n\(environment)\n\(entitlementHash)"
        )
    }

    func isRegistered(accountKey: String, fingerprint: String) -> Bool {
        lock.withLock {
            registeredFingerprints[accountKey] == fingerprint
        }
    }

    func markRegistered(accountKey: String, fingerprint: String) {
        lock.withLock {
            registeredFingerprints[accountKey] = fingerprint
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

    static func encodePresenceFrame(seq: UInt64, state: ClientPresenceState) -> String {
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
        let cleanThreads = state.activeThreadIDs
            .map { HostScopedThreadID.rawThreadID(from: $0).trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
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

extension LiveGoatCoreClient: LivePresenceAndPushClient {
    public func updateClientPresence(_ state: ClientPresenceState) {
        presenceAndPush.recordLatestPresence(state)
        let sockets: [(envID: String, socketID: String)] = lock.withLock {
            socketIDByEnv.map { (envID: $0.key, socketID: $0.value) }
        }
        for pair in sockets {
            let frameJSON = presenceAndPush.nextPresenceFrameJSON(socketID: pair.socketID, presence: state)
            try? bridge.sendRawText(socketID: pair.socketID, text: frameJSON)
        }
    }

    func sendCurrentClientPresence(socketID: String) {
        let state = presenceAndPush.currentPresence()
        let frameJSON = presenceAndPush.nextPresenceFrameJSON(socketID: socketID, presence: state)
        try? bridge.sendRawText(socketID: socketID, text: frameJSON)
    }

    public func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String) {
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

    func syncPendingPushRegistrations() {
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
        let pairedIDs = lock.withLock { machineOrder }
        let candidates = presenceAndPush.pendingPushCandidates(pairedEnvironments: pairedIDs)
        guard !candidates.isEmpty else { return }
        var succeededAccounts = Set<String>()
        for item in candidates {
            if succeededAccounts.contains(item.accountKey) { continue }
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
                entitlement: entitlement
            )
            if presenceAndPush.isRegistered(accountKey: item.accountKey, fingerprint: fingerprint) {
                succeededAccounts.insert(item.accountKey)
                continue
            }
            do {
                try bridge.registerPushDevice(
                    noiseKeyB64: phoneIdentity.noiseKeyB64,
                    baseUrl: item.target.baseURL,
                    accountId: item.target.accountID,
                    deviceId: deviceID,
                    platform: "ios",
                    pushToken: item.tokenHex,
                    environment: item.environment,
                    entitlement: entitlement,
                    timeoutMs: 15_000
                )
                presenceAndPush.markRegistered(accountKey: item.accountKey, fingerprint: fingerprint)
                succeededAccounts.insert(item.accountKey)
            } catch {
                // Never log raw pushToken or entitlement; fall through to any remaining paired host for this account.
                GoatCoreLog.warning("APNs push device registration deferred for env=\(item.environmentID)")
            }
        }
    }
}
