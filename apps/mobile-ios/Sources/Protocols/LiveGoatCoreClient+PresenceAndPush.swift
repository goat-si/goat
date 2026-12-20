import CryptoKit
import Foundation

public extension Notification.Name {
    /// Posted when `HostFrame::NotificationDismissed` arrives so OS notification banners & badge stay in sync.
    static let goatLiveNotificationDismissed = Notification.Name("si.goat.native.liveNotificationDismissed")
    /// Posted when the user taps an OS notification carrying a routable `GoatDeepLink`.
    static let goatNotificationDeepLinkDidReceive = Notification.Name("si.goat.native.notificationDeepLinkDidReceive")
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
}

/// Holds thread-safe presence sequence numbers, APNs token state, and push-registration fingerprints.
final class LivePresenceAndPushState: @unchecked Sendable {
    private static let deviceIDDefaultsKey = "si.goat.native.push.device-id.v1"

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

    func pendingPushRegistrations(
        pairedEnvironments: [String]
    ) -> [(environmentID: String, target: HostPushTarget, tokenHex: String, environment: String, deviceID: String, accountKey: String, fingerprint: String)] {
        let deviceID = stableDeviceID()
        return lock.withLock {
            guard let tokenHex = apnsTokenHex, !tokenHex.isEmpty else { return [] }
            let env = apnsEnvironment
            var seenAccounts = Set<String>()
            var out: [(String, HostPushTarget, String, String, String, String, String)] = []
            for envID in pairedEnvironments.sorted() {
                guard let target = pushTargetsByEnv[envID] else { continue }
                let acctKey = "\(target.baseURL)\n\(target.accountID)"
                guard seenAccounts.insert(acctKey).inserted else { continue }
                let fingerprint = Self.sha256Hex("\(target.baseURL)\n\(target.accountID)\n\(deviceID)\nios\n\(tokenHex)\n\(env)\n\(envID)")
                if registeredFingerprints[acctKey] == fingerprint { continue }
                out.append((envID, target, tokenHex, env, deviceID, acctKey, fingerprint))
            }
            return out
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

    private func stableDeviceID() -> String {
        let defaults = UserDefaults.standard
        if let existing = defaults.string(forKey: Self.deviceIDDefaultsKey), !existing.isEmpty {
            return existing
        }
        let created = "ios-\(UUID().uuidString.lowercased())"
        defaults.set(created, forKey: Self.deviceIDDefaultsKey)
        return created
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
}

extension DeferredLiveGoatCoreClient: LivePresenceAndPushClient {
    func updateClientPresence(_ state: ClientPresenceState) {
        (resolvedClientIfReady() as? any LivePresenceAndPushClient)?.updateClientPresence(state)
    }

    func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String) {
        (resolvedClientIfReady() as? any LivePresenceAndPushClient)?.registerApnsDeviceTokenHex(tokenHex, environment: environment)
    }
}

extension LiveGoatCoreClient: LivePresenceAndPushClient {
    public func updateClientPresence(_ state: ClientPresenceState) {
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
        guard presenceAndPush.recordApnsToken(hex: tokenHex, environment: environment) else { return }
        syncPendingPushRegistrations()
    }

    func handlePushTargetAdvertised(environmentID: String, target: HostPushTarget) {
        presenceAndPush.recordPushTarget(target, for: environmentID)
        syncPendingPushRegistrations()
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
        let pending = presenceAndPush.pendingPushRegistrations(pairedEnvironments: pairedIDs)
        guard !pending.isEmpty else { return }
        for item in pending {
            let machine = lock.withLock { pairedMachines[item.environmentID] }
            guard let machine else { continue }
            guard let phoneIdentity = try? LiveGoatCoreClientPairing.loadPhoneIdentity(
                for: machine,
                bridge: bridge,
                store: machineStore
            ) else {
                continue
            }
            do {
                try bridge.registerPushDevice(
                    noiseKeyB64: phoneIdentity.noiseKeyB64,
                    baseUrl: item.target.baseURL,
                    accountId: item.target.accountID,
                    deviceId: item.deviceID,
                    platform: "ios",
                    pushToken: item.tokenHex,
                    environment: item.environment,
                    entitlement: item.target.entitlement,
                    timeoutMs: 15_000
                )
                presenceAndPush.markRegistered(accountKey: item.accountKey, fingerprint: item.fingerprint)
            } catch {
                // Never log raw pushToken or entitlement.
                GoatCoreLog.warning("APNs push device registration deferred for env=\(item.environmentID)")
            }
        }
    }
}
