import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public extension Notification.Name {
    static let goatLiveNotificationDismissed = Notification.Name("si.goat.native.liveNotificationDismissed")
    static let goatLivePhoneAlert = Notification.Name("si.goat.native.livePhoneAlert")
    static let goatLiveTemporaryWebSessionAlert = Notification.Name("si.goat.native.liveTemporaryWebSessionAlert")
    static let goatNotificationDeepLinkDidReceive = Notification.Name("si.goat.native.notificationDeepLinkDidReceive")
    static let goatBackgroundQuiesceMarkDidFire = Notification.Name("si.goat.native.backgroundQuiesceMarkDidFire")
    static let goatLowPowerModeDidChange = Notification.Name("si.goat.native.lowPowerModeDidChange")
    static let goatCloudAuthSessionDidUpdate = Notification.Name("si.goat.native.cloudAuthSessionDidUpdate")
    static let goatVolatileCachesShouldTrim = Notification.Name("si.goat.native.volatileCachesShouldTrim")
}

/// Client surface presence sent via `ClientFrame::SetClientPresence` (`crates/goat2-contracts/src/notifications.rs`).
public struct ClientPresenceState: Sendable, Equatable {
    public let focused: Bool, visible: Bool, mode: String?, activeThreadIDs: [String]
    public let selectedInboxRequestID: String?, voiceActive: Bool, bannersDeliverable: Bool

    public init(
        focused: Bool, visible: Bool, mode: String? = nil, activeThreadIDs: [String] = [],
        selectedInboxRequestID: String? = nil, voiceActive: Bool = false, bannersDeliverable: Bool = true
    ) {
        self.focused = focused; self.visible = visible; self.mode = mode
        self.activeThreadIDs = activeThreadIDs; self.selectedInboxRequestID = selectedInboxRequestID
        self.voiceActive = voiceActive; self.bannersDeliverable = bannersDeliverable
    }
}

/// Host-emitted `HostFrame::NotificationDismissed` event.
public struct HostNotificationDismissEvent: Sendable, Equatable {
    public enum Reason: String, Sendable, Equatable {
        case requestResolved = "request_resolved"
        case threadRead = "thread_read"
    }

    public let environmentID: String, sequence: UInt64, threadID: String, requestID: String?
    public let reason: Reason, threadOpenAsks: UInt32, badgeCount: UInt32?

    public init(
        environmentID: String, sequence: UInt64, threadID: String, requestID: String?,
        reason: Reason, threadOpenAsks: UInt32, badgeCount: UInt32?
    ) {
        self.environmentID = environmentID; self.sequence = sequence; self.threadID = threadID
        self.requestID = requestID; self.reason = reason; self.threadOpenAsks = threadOpenAsks; self.badgeCount = badgeCount
    }
}

public extension HostPhoneAlertEvent {
    var deepLink: GoatDeepLink {
        // The thread names the chat of the bot, and opens in Bot Chat. An alert without one can only open the bot.
        if threadID.isEmpty, kind == .botReply, let botID, !botID.isEmpty {
            return .detail(.goatBot(botId: botID, rosterEnvironmentId: environmentID.isEmpty ? nil : environmentID))
        }
        let scoped = environmentID.isEmpty ? threadID : HostScopedThreadID.format(environmentID: environmentID, threadID: threadID)
        return .detail(.thread(.existing(GoatThreadRef(environmentId: environmentID, threadId: scoped))))
    }
}

/// Host-emitted `HostFrame::TemporaryWebSessionAlert` event.
public struct HostTemporaryWebSessionAlertEvent: Sendable, Equatable {
    public let environmentID: String, sessionID: String, origin: String
    public let browserLabel: String?, ipRegion: String?, createdAt: String, expiresAt: String

    public init(
        environmentID: String, sessionID: String, origin: String, browserLabel: String? = nil,
        ipRegion: String? = nil, createdAt: String, expiresAt: String
    ) {
        self.environmentID = environmentID; self.sessionID = sessionID; self.origin = origin
        self.browserLabel = browserLabel; self.ipRegion = ipRegion; self.createdAt = createdAt; self.expiresAt = expiresAt
    }
}

/// Push gateway coordinates advertised by a paired host on `phone_hello`.
public struct HostPushTarget: Sendable, Equatable {
    public let baseURL: String, accountID: String, entitlement: String
    public init(baseURL: String, accountID: String, entitlement: String) {
        self.baseURL = baseURL; self.accountID = accountID; self.entitlement = entitlement
    }
}

public protocol LivePresenceAndPushClient: AnyObject, Sendable {
    func updateClientPresence(_ state: ClientPresenceState)
    func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String)
    func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?)
}

public extension LivePresenceAndPushClient {
    func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) { _ = (entitlement, accountID) }
}

public protocol LiveMemoryTrimClient: AnyObject, Sendable {
    @discardableResult func trimMemoryForSystemWarning() -> NativeTrimReport
}

public protocol LiveBackgroundQuiesceClient: AnyObject, Sendable {
    func quiesceBackgroundSockets(keepActiveMachine: Bool, reason: String)
}

/// Process-wide cold-start notification deep-link buffer backed by Rust `DeepLinkRouterHandle` (`MIG-17`)
/// and `R-19D` `normalize_push_payload_json` via `GoatDeepLink.fromNotificationUserInfo`.
public final class PendingNotificationDeepLinkStore: @unchecked Sendable {
    public static let shared = PendingNotificationDeepLinkStore()
    private let lock = NSLock()
    private var pendingLink: GoatDeepLink?
    #if canImport(GoatClientCore)
    private let router = GoatClientCore.DeepLinkRouterHandle.withCapacity(maxEntries: 8)
    #endif

    public init() {}

    public var pendingCount: Int {
        lock.withLock {
            #if canImport(GoatClientCore)
            if let count = try? router.pendingCount(), count > 0 { return Int(count) }
            #endif
            return pendingLink == nil ? 0 : 1
        }
    }

    /// Normalizes a raw APNs `userInfo` payload through Rust `R-19D` and buffers any resulting deep link.
    @discardableResult
    public func ingestNotificationUserInfo(_ userInfo: [AnyHashable: Any]) -> GoatDeepLink? {
        guard let link = GoatDeepLink.fromNotificationUserInfo(userInfo) else { return nil }
        store(link)
        return link
    }

    public func store(_ link: GoatDeepLink) {
        lock.withLock {
            #if canImport(GoatClientCore)
            try? router.clear()
            try? router.markNotReady()
            if let target = link.toRustDeepLinkTarget() {
                let nowMs = UInt64(max(0, Int64(Date().timeIntervalSince1970 * 1000)))
                _ = try? router.submitPushTap(target: target, receivedAtMs: nowMs)
            }
            #endif
            pendingLink = link
        }
        NotificationCenter.default.post(name: .goatNotificationDeepLinkDidReceive, object: nil, userInfo: ["link": link])
    }

    public func takePending() -> GoatDeepLink? {
        lock.withLock {
            defer { pendingLink = nil }
            #if canImport(GoatClientCore)
            let drained = (try? router.markReady()) ?? []
            try? router.clear()
            try? router.markNotReady()
            if let last = drained.last, let mapped = GoatDeepLink.mapRustDeepLinkTarget(last.target) { return mapped }
            #endif
            return pendingLink
        }
    }
}

extension CutoverGatedGoatCoreClient: LivePresenceAndPushClient {
    public func updateClientPresence(_ state: ClientPresenceState) {
        if cutoverGate.allowsClientStartupSync { (underlying as? any LivePresenceAndPushClient)?.updateClientPresence(state) }
    }
    public func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String) {
        if cutoverGate.allowsClientStartupSync { (underlying as? any LivePresenceAndPushClient)?.registerApnsDeviceTokenHex(tokenHex, environment: environment) }
    }
    public func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) {
        if cutoverGate.allowsClientStartupSync { (underlying as? any LivePresenceAndPushClient)?.updateCloudRelayEntitlement(entitlement, accountID: accountID) }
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
        let volatile = trimVolatileCachesWithReport()
        let bridgeReport = bridge.trimMemory()
        return NativeTrimReport(
            freedBytes: bridgeReport.freedBytes > 0 ? bridgeReport.freedBytes : volatile.estimatedBytes,
            trimmedCacheEntries: bridgeReport.trimmedCacheEntries &+ volatile.evictedEntries,
            reclaimedVolatileBytes: volatile.estimatedBytes
        )
    }

    public func quiesceBackgroundSockets(keepActiveMachine: Bool, reason: String) {
        let (closedSockets, affectedEnvs): ([String], [String]) = lock.withLock {
            let keepEnvID: String? = {
                guard keepActiveMachine, let active = activeMachineID else { return nil }
                if pairedMachines[active] != nil { return active }
                return frames.catalog.fleetPeer(nodeID: active, connectedTransports: Set(socketIDByEnv.keys))?.transportEnvironmentID
            }()
            var sockets: [String] = [], envs: [String] = []
            for envID in machineOrder where envID != keepEnvID {
                reconnectWorkItemByEnv.removeValue(forKey: envID)?.cancel()
                reconnectTokenByEnv.removeValue(forKey: envID)
                if let interrupted = interruptedSocketIDByEnv.removeValue(forKey: envID) {
                    recordSupersededSocketLocked(environmentID: envID, socketID: interrupted)
                }
                let closed = [socketIDByEnv.removeValue(forKey: envID), pendingSocketIDByEnv.removeValue(forKey: envID)].compactMap { $0 }
                for sock in closed { recordSupersededSocketLocked(environmentID: envID, socketID: sock) }
                guard !closed.isEmpty else { continue }
                sockets.append(contentsOf: closed)
                subscribedThreadsByEnv.removeValue(forKey: envID)
                lastDrainedSocketIDByEnv.removeValue(forKey: envID)
                invalidateOfflineShellSummaryLocked()
                if !revokedEnvIDs.contains(envID) { connectionStatusByEnv[envID] = .offline }
                envs.append(envID)
            }
            return (sockets, envs)
        }
        guard !closedSockets.isEmpty else { return }
        for sock in closedSockets {
            presenceAndPush.clearSocket(sock)
            sealedPush.forgetSocket(sock)
            bridge.closeManagedSocket(socketID: sock, reason: reason)
        }
        for envID in affectedEnvs { failPendingRPCs(for: envID, error: GoatCoreError.environmentOffline(environmentID: envID)) }
        notifyWorkspaceChanged()
    }
}

extension LiveGoatCoreClient: LivePresenceAndPushClient {
    public func updateClientPresence(_ state: ClientPresenceState) {
        presenceAndPush.recordLatestPresence(state)
        for pair in lock.withLock({ socketIDByEnv.map { (envID: $0.key, socketID: $0.value) } }) {
            if let frameJSON = presenceAndPush.nextPresenceFrameJSON(socketID: pair.socketID, environmentID: pair.envID, presence: state) {
                try? bridge.sendRawText(socketID: pair.socketID, text: frameJSON)
            }
        }
    }

    func sendCurrentClientPresence(socketID: String) {
        let envID = lock.withLock { socketIDByEnv.first(where: { $0.value == socketID })?.key }
        if let frameJSON = presenceAndPush.nextPresenceFrameJSON(socketID: socketID, environmentID: envID, presence: presenceAndPush.currentPresence(), force: true) {
            try? bridge.sendRawText(socketID: socketID, text: frameJSON)
        }
    }

    public func registerApnsDeviceTokenHex(_ tokenHex: String, environment: String) {
        wirePushSyncTrigger(); attachCloudAuthPushObserverIfNeeded()
        if presenceAndPush.recordApnsToken(hex: tokenHex, environment: environment) { syncPendingPushRegistrations() }
    }

    public func updateCloudRelayEntitlement(_ entitlement: String?, accountID: String?) {
        attachCloudAuthPushObserverIfNeeded()
        presenceAndPush.updateCloudRelayEntitlement(entitlement, accountID: accountID)
        syncPendingPushRegistrations()
    }

    func handlePushTargetAdvertised(environmentID: String, target: HostPushTarget) {
        wirePushSyncTrigger(); attachCloudAuthPushObserverIfNeeded()
        presenceAndPush.recordPushTarget(target, for: environmentID)
        syncPendingPushRegistrations()
    }

    private func attachCloudAuthPushObserverIfNeeded() {
        presenceAndPush.ensureAuthUpdateObserver { [weak self] entitlement, accountID in
            guard let self else { return }
            if entitlement != nil || accountID != nil { self.presenceAndPush.updateCloudRelayEntitlement(entitlement, accountID: accountID) }
            else { self.presenceAndPush.clearInMemoryCloudEntitlements() }
            self.syncPendingPushRegistrations()
        }
    }

    func handleNotificationDismissedFrame(environmentID: String, socketID: String, event: HostNotificationDismissEvent) {
        guard presenceAndPush.shouldAcceptDismiss(
            environmentID: environmentID, socketID: socketID, sequence: event.sequence,
            threadID: event.threadID, requestID: event.requestID, badgeCount: event.badgeCount
        ) else { return }
        NotificationCenter.default.post(name: .goatLiveNotificationDismissed, object: nil, userInfo: ["event": event])
    }

    func handleTemporaryWebSessionAlertFrame(environmentID: String, alert: HostTemporaryWebSessionAlertEvent) {
        let testHandler: (@Sendable (HostTemporaryWebSessionAlertEvent) -> Void)? = lock.withLock {
            if !recentTemporaryWebSessionAlerts.contains(where: { $0.environmentID == environmentID && $0.sessionID == alert.sessionID }) {
                recentTemporaryWebSessionAlerts.append(alert)
                if recentTemporaryWebSessionAlerts.count > 32 {
                    recentTemporaryWebSessionAlerts.removeFirst(recentTemporaryWebSessionAlerts.count - 32)
                }
            }
            return onTemporaryWebSessionAlertDeliveredForTesting
        }
        GoatCoreLog.info("Temporary web session alert env=\(environmentID) session=\(alert.sessionID) origin=\(alert.origin)")
        testHandler?(alert)
    }

    public func recentTemporaryWebSessionAlertsSnapshot() -> [HostTemporaryWebSessionAlertEvent] {
        lock.withLock { recentTemporaryWebSessionAlerts }
    }

    public func configureCloudEntitlementReader(_ reader: (@Sendable (_ accountID: String) -> String?)?) {
        presenceAndPush.setCloudEntitlementReader(reader)
        syncPendingPushRegistrations()
    }

    private func wirePushSyncTrigger() {
        presenceAndPush.setPushSyncTrigger { [weak self] in self?.syncPendingPushRegistrations() }
    }

    func syncPendingPushRegistrations() {
        wirePushSyncTrigger()
        presenceAndPush.enqueuePushSync { [weak self] in self?.runPushRegistrationPass() }
    }

    func waitForPushRegistrationIdle() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            presenceAndPush.pushQueue.async { continuation.resume() }
        }
    }

    private func runPushRegistrationPass() {
        for item in presenceAndPush.pendingPushUnregistrations() {
            let ent = presenceAndPush.resolveEntitlement(for: item.target, keychainAccessGroup: identity.keychainAccessGroup)
            do {
                try bridge.unregisterPushDevice(
                    noiseKeyB64: item.noiseKeyB64, baseUrl: item.target.baseURL, accountId: item.target.accountID,
                    deviceId: item.deviceID, entitlement: ent, timeoutMs: 15_000
                )
                presenceAndPush.markUnregistered(accountKey: item.accountKey)
            } catch {
                GoatCoreLog.warning("APNs push device unregistration deferred for account=\(item.target.accountID)")
            }
        }

        let (pairedIDs, phoneKeyRefByEnv): ([String], [String: String]) = lock.withLock {
            var refs: [String: String] = [:]
            for envID in machineOrder { if let r = pairedMachines[envID]?.phoneKeyRef, !r.isEmpty { refs[envID] = r } }
            return (machineOrder, refs)
        }
        let candidates = presenceAndPush.pendingPushCandidates(pairedEnvironments: pairedIDs, phoneKeyRefByEnv: phoneKeyRefByEnv)
        var succeededAccounts = Set<String>()
        for item in candidates where !succeededAccounts.contains(item.accountKey) {
            guard let machine = lock.withLock({ pairedMachines[item.environmentID] }) else { continue }
            let ent = presenceAndPush.resolveEntitlement(for: item.target, keychainAccessGroup: identity.keychainAccessGroup)
            guard !ent.isEmpty, let phoneIdentity = try? LiveGoatCoreClientPairing.loadPhoneIdentity(for: machine, bridge: bridge, store: machineStore) else { continue }
            let deviceID = LivePresenceAndPushState.resolvePairedDeviceID(pairedPhoneID: frames.phoneID(for: item.environmentID), phoneIdentity: phoneIdentity)
            let fp = presenceAndPush.registrationFingerprint(target: item.target, deviceID: deviceID, tokenHex: item.tokenHex, environment: item.environment, entitlement: ent, phoneKeyRef: item.phoneKeyRef)
            if presenceAndPush.isRegistered(accountKey: item.accountKey, fingerprint: fp, environmentIDs: item.environmentIDs) {
                succeededAccounts.insert(item.accountKey)
                requestPushSealKeys(environmentIDs: item.environmentIDs, accountID: item.target.accountID, deviceID: deviceID)
                continue
            }
            do {
                try bridge.registerPushDevice(
                    noiseKeyB64: phoneIdentity.noiseKeyB64, baseUrl: item.target.baseURL, accountId: item.target.accountID,
                    deviceId: deviceID, platform: "ios", pushToken: item.tokenHex, environment: item.environment, entitlement: ent, timeoutMs: 15_000
                )
                presenceAndPush.markRegistered(
                    accountKey: item.accountKey, fingerprint: fp, environmentIDs: item.environmentIDs,
                    target: HostPushTarget(baseURL: item.target.baseURL, accountID: item.target.accountID, entitlement: ent),
                    deviceID: deviceID, phoneKeyRef: item.phoneKeyRef, noiseKeyB64: phoneIdentity.noiseKeyB64
                )
                succeededAccounts.insert(item.accountKey)
                requestPushSealKeys(environmentIDs: item.environmentIDs, accountID: item.target.accountID, deviceID: deviceID)
            } catch {
                GoatCoreLog.warning("APNs push device registration deferred for env=\(item.environmentID)")
            }
        }
    }

    /// Every computer of the account is told the one device id this phone registered at the relay for the account. An id
    /// the relay does not know would leave the registered one on readable pushes.
    private func requestPushSealKeys(environmentIDs: Set<String>, accountID: String, deviceID: String) {
        for envID in environmentIDs.sorted() where frames.supportsPushSeal(for: envID) && presenceAndPush.pushTarget(for: envID)?.accountID == accountID {
            guard let socketID = lock.withLock({ socketIDByEnv[envID] }),
                  let ask = sealedPush.begin(socketID: socketID, pairedAs: envID, accountID: accountID, deviceID: deviceID) else { continue }
            sendPushSealAsk(ask, socketID: socketID)
        }
    }

    func handlePushSealKeyAnswer(environmentID: String, socketID: String, answer: HostPushSealKeyAnswer) {
        if let next = sealedPush.receive(answer, socketID: socketID, pairedAs: environmentID) { sendPushSealAsk(next, socketID: socketID) }
    }

    private func sendPushSealAsk(_ ask: SealedPushProvisioner.Ask, socketID: String) {
        // A lost ask is sent again on the next connection.
        do { try bridge.sendRawText(socketID: socketID, text: ask.json) } catch { sealedPush.forgetSocket(socketID) }
    }
}
