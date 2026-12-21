import Foundation
#if canImport(UIKit)
import UIKit
#endif
#if canImport(UserNotifications)
import UserNotifications
#endif

// MARK: - Foreground Presence & Push Suppression (`S5-02`, RN `foregroundNotificationBehavior.ts:70`)

/// Snapshot of the user's current foreground visibility and on-screen conversation, shared safely
/// between `GoatAppRootView` (SwiftUI scene/route state) and `GoatAppDelegate` (`UNUserNotificationCenterDelegate`).
public struct ForegroundPresenceSnapshot: Sendable, Equatable {
    public let isAppActive: Bool
    public let isVisible: Bool
    public let mode: String?
    public let activeThreadIDs: [String]
    public let activeBotID: String?
    public let activeEnvironmentID: String?

    public init(
        isAppActive: Bool = false,
        isVisible: Bool = false,
        mode: String? = nil,
        activeThreadIDs: [String] = [],
        activeBotID: String? = nil,
        activeEnvironmentID: String? = nil
    ) {
        self.isAppActive = isAppActive
        self.isVisible = isVisible
        self.mode = mode
        self.activeThreadIDs = activeThreadIDs
        self.activeBotID = activeBotID
        self.activeEnvironmentID = activeEnvironmentID
    }

    public func toClientPresenceState() -> ClientPresenceState {
        let onScreenThreads = (isAppActive && isVisible) ? activeThreadIDs : []
        return ClientPresenceState(
            focused: isAppActive,
            visible: isVisible,
            mode: mode,
            activeThreadIDs: onScreenThreads
        )
    }
}

/// Process-wide thread-safe store of the latest foreground presence snapshot.
public final class ForegroundPresenceStore: @unchecked Sendable {
    public static let shared = ForegroundPresenceStore()

    private let lock = NSLock()
    private var current = ForegroundPresenceSnapshot()

    public init() {}

    public var snapshot: ForegroundPresenceSnapshot {
        lock.withLock { current }
    }

    public func update(_ next: ForegroundPresenceSnapshot) {
        lock.withLock { current = next }
    }

    /// Updates app lifecycle activity without clobbering the currently tracked `mode` / on-screen conversation
    /// when returning to active foreground.
    @discardableResult
    public func setAppLifecycle(active: Bool, visible: Bool) -> ForegroundPresenceSnapshot {
        lock.withLock {
            let next = ForegroundPresenceSnapshot(
                isAppActive: active,
                isVisible: visible,
                mode: current.mode,
                activeThreadIDs: visible ? current.activeThreadIDs : [],
                activeBotID: visible ? current.activeBotID : nil,
                activeEnvironmentID: visible ? current.activeEnvironmentID : nil
            )
            current = next
            return next
        }
    }

    public func reset() {
        lock.withLock { current = ForegroundPresenceSnapshot() }
    }
}

/// Presentation outcome for an incoming notification in `willPresent`.
public enum ForegroundNotificationDisposition: Sendable, Equatable {
    /// Suppress banner, notification center list entry, and sound (`[]`).
    case suppress
    /// Show banner, notification center list entry, and sound (`[.banner, .list, .sound]`, never clobbering OS badge).
    case showBannerAndSound
}

/// Pure Swift port of RN `foregroundNotificationBehavior.ts:59-105` (`S5-02`):
/// - Silent dismiss pushes are always suppressed.
/// - Genuine local Settings test notifications always show, even while the app is active.
/// - Remote pushes spoofing the Settings test notification stay suppressed while the app is active.
/// - While the app is active in foreground (or visibly displaying the matching thread/bot on screen),
///   all regular alerts stay silent so banners never cover the active conversation.
public enum ForegroundNotificationPolicy {
    public static func isSettingsTestNotification(
        identifier: String,
        userInfo: [AnyHashable: Any],
        isRemotePush: Bool
    ) -> Bool {
        guard !isRemotePush else { return false }
        guard identifier == SettingsTestNotification.identifier else { return false }
        let payload = flattenedPayload(userInfo)
        let kind = (payload["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        return kind == SettingsTestNotification.kind
    }

    public static func notificationTargetsActiveConversation(
        userInfo: [AnyHashable: Any],
        presence: ForegroundPresenceSnapshot
    ) -> Bool {
        guard presence.isVisible else { return false }
        let payload = flattenedPayload(userInfo)
        let notifEnv = MultiHostBadgeCoordinator.notificationEnvironmentID(from: userInfo)
        let rawNotifThread = firstNonEmptyString(in: payload, keys: ["threadId", "thread_id"])
        let notifBot = firstNonEmptyString(in: payload, keys: ["botId", "bot_id"])

        var candidateThreadIDs: [String] = []
        var candidateEnvID: String? = notifEnv
        var candidateBotID: String? = notifBot

        if let rawNotifThread {
            candidateThreadIDs.append(rawNotifThread)
            if candidateEnvID == nil {
                candidateEnvID = HostScopedThreadID.environmentID(from: rawNotifThread)
            }
        }
        if let link = GoatDeepLink.fromNotificationUserInfo(userInfo) {
            switch link {
            case .detail(.thread(.existing(let ref))):
                candidateThreadIDs.append(ref.threadId)
                if candidateEnvID == nil && !ref.environmentId.isEmpty {
                    candidateEnvID = ref.environmentId
                }
            case .detail(.goatBot(let botID, let envID)):
                if candidateBotID == nil { candidateBotID = botID }
                if candidateEnvID == nil { candidateEnvID = envID }
            default:
                break
            }
        }

        // Match active thread IDs (strictly checking environment ID when both sides know it).
        for activeThread in presence.activeThreadIDs {
            let activeRaw = HostScopedThreadID.rawThreadID(from: activeThread)
            let activeEnv = HostScopedThreadID.environmentID(from: activeThread) ?? presence.activeEnvironmentID
            for notifThread in candidateThreadIDs {
                let targetRaw = HostScopedThreadID.rawThreadID(from: notifThread)
                guard !activeRaw.isEmpty, activeRaw == targetRaw else { continue }
                let targetEnv = HostScopedThreadID.environmentID(from: notifThread) ?? candidateEnvID
                if let activeEnv, !activeEnv.isEmpty, let targetEnv, !targetEnv.isEmpty, activeEnv != targetEnv {
                    continue
                }
                return true
            }
        }

        // Match active bot ID when the user is viewing that bot chat on screen.
        if let activeBot = presence.activeBotID?.trimmingCharacters(in: .whitespacesAndNewlines), !activeBot.isEmpty,
           let targetBot = candidateBotID?.trimmingCharacters(in: .whitespacesAndNewlines), !targetBot.isEmpty,
           activeBot == targetBot {
            if let activeEnv = presence.activeEnvironmentID, !activeEnv.isEmpty,
               let targetEnv = candidateEnvID, !targetEnv.isEmpty,
               activeEnv != targetEnv {
                return false
            }
            return true
        }

        return false
    }

    public static func evaluate(
        identifier: String,
        userInfo: [AnyHashable: Any],
        isRemotePush: Bool,
        presence: ForegroundPresenceSnapshot
    ) -> ForegroundNotificationDisposition {
        if GoatDeepLink.isSilentNotificationDismiss(userInfo) {
            return .suppress
        }
        if isSettingsTestNotification(identifier: identifier, userInfo: userInfo, isRemotePush: isRemotePush) {
            return .showBannerAndSound
        }
        if presence.isAppActive {
            return .suppress
        }
        if notificationTargetsActiveConversation(userInfo: userInfo, presence: presence) {
            return .suppress
        }
        return .showBannerAndSound
    }

    fileprivate static func flattenedPayload(_ userInfo: [AnyHashable: Any]) -> [String: Any] {
        var out: [String: Any] = [:]
        for containerKey in ["data", "goat"] {
            if let nested = userInfo[containerKey] as? [AnyHashable: Any] {
                for (k, v) in nested {
                    if let key = k as? String { out[key] = v }
                }
            }
        }
        for (k, v) in userInfo {
            if let key = k as? String, key != "aps" { out[key] = v }
        }
        return out
    }

    fileprivate static func firstNonEmptyString(in dict: [String: Any], keys: [String]) -> String? {
        for key in keys {
            if let raw = (dict[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty {
                return raw
            }
        }
        return nil
    }
}

// MARK: - Multi-Host OS Badge Guard (`S3-02`)

/// Aggregates OS app-icon badge counts across all connected online hosts so a single-host
/// `notification_dismissed` frame or silent APNs dismiss push never clobbers a multi-host
/// aggregate badge count down to `0`, and offline hosts never leak stale counts into the OS badge.
public final class MultiHostBadgeCoordinator: @unchecked Sendable {
    public static let shared = MultiHostBadgeCoordinator()

    private let lock = NSLock()
    private let applyBadgeCount: @Sendable (Int) -> Void
    private var hasWorkspaceSync = false
    private var onlineHostIDs: Set<String> = []
    private var badgeCountByHostID: [String: Int] = [:]
    private var lastAppliedBadgeCount: Int?

    public init(applyBadgeCount: (@Sendable (Int) -> Void)? = nil) {
        if let applyBadgeCount {
            self.applyBadgeCount = applyBadgeCount
        } else {
            #if canImport(UIKit) && canImport(UserNotifications)
            self.applyBadgeCount = { count in
                UNUserNotificationCenter.current().setBadgeCount(max(0, count)) { _ in }
            }
            #else
            self.applyBadgeCount = { _ in }
            #endif
        }
    }

    public static func notificationEnvironmentID(
        from userInfo: [AnyHashable: Any],
        fallbackThreadID: String? = nil
    ) -> String? {
        let payload = ForegroundNotificationPolicy.flattenedPayload(userInfo)
        if let direct = ForegroundNotificationPolicy.firstNonEmptyString(
            in: payload,
            keys: ["environmentId", "environment_id", "machineId", "machine_id", "nodeId", "node_id"]
        ) {
            return direct
        }
        if let fallbackThreadID,
           let scopedEnv = HostScopedThreadID.environmentID(from: fallbackThreadID),
           !scopedEnv.isEmpty {
            return scopedEnv
        }
        if let threadID = ForegroundNotificationPolicy.firstNonEmptyString(in: payload, keys: ["threadId", "thread_id"]),
           let scopedEnv = HostScopedThreadID.environmentID(from: threadID),
           !scopedEnv.isEmpty {
            return scopedEnv
        }
        return nil
    }

    public var currentAggregateBadgeCount: Int {
        lock.withLock { aggregateLocked() }
    }

    /// Reconciles the authoritative online host set and per-host actionable ask counts from the live
    /// workspace snapshot, excluding offline hosts and parent-routed items.
    @discardableResult
    public func syncWorkspaceHosts(
        machines: [MachineSummary],
        inboxItems: [InboxDecisionItem]
    ) -> Int {
        let onlineIDs = Set(
            machines
                .filter { $0.status == .online || $0.status == .degraded }
                .map(\.id)
        )
        var countsByHost: [String: Int] = Dictionary(uniqueKeysWithValues: onlineIDs.map { ($0, 0) })
        for item in inboxItems where !item.routedToParent {
            guard onlineIDs.contains(item.machineID) else { continue }
            countsByHost[item.machineID, default: 0] += 1
        }
        let (aggregate, shouldApply): (Int, Bool) = lock.withLock {
            hasWorkspaceSync = true
            onlineHostIDs = onlineIDs
            badgeCountByHostID = countsByHost
            let total = aggregateLocked()
            let changed = lastAppliedBadgeCount != total
            lastAppliedBadgeCount = total
            return (total, changed)
        }
        if shouldApply {
            applyBadgeCount(aggregate)
        }
        return aggregate
    }

    /// Applies a single host's `notification_dismissed` badge report without clobbering other connected
    /// online hosts. Returns the resulting aggregate badge count, or `nil` when the update was ignored
    /// (missing badge or anonymous single-host dismiss in a multi-host session).
    @discardableResult
    public func applyHostDismiss(
        environmentID: String?,
        reportedBadgeCount: Int?
    ) -> Int? {
        guard let reportedBadgeCount else { return nil }
        let sanitized = max(0, reportedBadgeCount)
        let trimmedEnv = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines)

        let decision: (aggregate: Int, shouldApply: Bool)? = lock.withLock {
            if let envID = trimmedEnv, !envID.isEmpty {
                if hasWorkspaceSync {
                    // Only update counts for currently connected online hosts; ignore stale offline hosts.
                    if onlineHostIDs.contains(envID) {
                        badgeCountByHostID[envID] = sanitized
                    }
                } else {
                    badgeCountByHostID[envID] = sanitized
                }
                let total = aggregateLocked()
                let changed = lastAppliedBadgeCount != total
                lastAppliedBadgeCount = total
                return (total, changed)
            }

            // Anonymous dismiss push (no environmentId): never clobber a multi-host aggregate.
            let knownHostCount = hasWorkspaceSync ? onlineHostIDs.count : badgeCountByHostID.count
            guard knownHostCount <= 1 else {
                return nil
            }
            if let soleHost = hasWorkspaceSync ? onlineHostIDs.first : badgeCountByHostID.keys.first {
                badgeCountByHostID[soleHost] = sanitized
            }
            let total = hasWorkspaceSync ? aggregateLocked() : sanitized
            let changed = lastAppliedBadgeCount != total
            lastAppliedBadgeCount = total
            return (total, changed)
        }

        guard let decision else { return nil }
        if decision.shouldApply {
            applyBadgeCount(decision.aggregate)
        }
        return decision.aggregate
    }

    public func reset() {
        lock.withLock {
            hasWorkspaceSync = false
            onlineHostIDs.removeAll()
            badgeCountByHostID.removeAll()
            lastAppliedBadgeCount = nil
        }
    }

    private func aggregateLocked() -> Int {
        if hasWorkspaceSync {
            return onlineHostIDs.reduce(0) { $0 + max(0, badgeCountByHostID[$1] ?? 0) }
        }
        return badgeCountByHostID.values.reduce(0) { $0 + max(0, $1) }
    }
}

#if canImport(UIKit)
/// Expo-free `UIApplicationDelegate` wiring `GoatAppBootstrap`, `GoatSuspensionDriver`,
/// `UNUserNotificationCenterDelegate`, APNs device-token registration, `notification_dismissed`
/// banner cleanup, multi-host OS badge aggregation, foreground push suppression, and
/// `set_client_presence` lifecycle heartbeats.
///
/// Because SwiftUI apps declare `UIApplicationSceneManifest`, UIKit skips `applicationWillResignActive`
/// and `applicationDidBecomeActive` delegate callbacks; `GoatSuspensionDriver` observes all four
/// `UIApplication.*Notification` notifications directly and deduplicates transitions.
public final class GoatAppDelegate: NSObject, UIApplicationDelegate {
    public let bootstrap: GoatAppBootstrap
    private let tokenLock = NSLock()
    private var cachedApnsTokenHex: String?
    nonisolated(unsafe) private var dismissObserver: (any NSObjectProtocol)?

    public override init() {
        self.bootstrap = GoatAppBootstrap(
            identity: .current(),
            protectedDataGate: ProtectedDataGate(),
            taskRunner: UIKitSuspensionBackgroundTaskRunner.shared,
            postCutoverHook: GoatAppBootstrap.rnPreferencesCutover
        )
        super.init()
    }

    deinit {
        if let dismissObserver {
            NotificationCenter.default.removeObserver(dismissObserver)
        }
    }

    public func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        GoatAppBootstrap.configureSharedURLCache()
        _ = bootstrap.crashCaptureManager.start()
        let inBackground = application.applicationState == .background
        ForegroundPresenceStore.shared.setAppLifecycle(
            active: application.applicationState == .active,
            visible: !inBackground
        )
        bootstrap.suspensionDriver.handleDidFinishLaunching(inBackground: inBackground)
        #if canImport(UserNotifications)
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        dismissObserver = NotificationCenter.default.addObserver(
            forName: .goatLiveNotificationDismissed,
            object: nil,
            queue: .main
        ) { notification in
            guard let event = notification.userInfo?["event"] as? HostNotificationDismissEvent else { return }
            Self.applyHostNotificationDismiss(event)
        }
        center.getNotificationSettings { settings in
            let authorized: Bool
            switch settings.authorizationStatus {
            case .authorized, .provisional, .ephemeral: authorized = true
            default: authorized = false
            }
            if authorized {
                Task { @MainActor in
                    UIApplication.shared.registerForRemoteNotifications()
                }
            }
        }
        #endif
        return true
    }

    public func application(
        _ application: UIApplication,
        didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data
    ) {
        let tokenHex = deviceToken.map { String(format: "%02x", $0) }.joined()
        guard !tokenHex.isEmpty else { return }
        #if DEBUG
        let apnsEnv = "sandbox"
        #else
        let apnsEnv = "production"
        #endif
        tokenLock.withLock { cachedApnsTokenHex = tokenHex }
        bootstrap.recordPendingApnsToken(hex: tokenHex, environment: apnsEnv)
    }

    public func applicationDidReceiveMemoryWarning(_ application: UIApplication) {
        bootstrap.scheduleMemoryWarningTrim()
    }

    public func application(
        _ application: UIApplication,
        didFailToRegisterForRemoteNotificationsWithError error: any Error
    ) {
        // Safe when a dev/preview profile omits aps-environment; never crash or log secrets.
        GoatCoreLog.warning("APNs remote notification registration unavailable: \((error as NSError).domain) (\((error as NSError).code))")
    }

    public func application(
        _ application: UIApplication,
        didReceiveRemoteNotification userInfo: [AnyHashable: Any],
        fetchCompletionHandler completionHandler: @escaping (UIBackgroundFetchResult) -> Void
    ) {
        if GoatDeepLink.isSilentNotificationDismiss(userInfo) {
            let ids = GoatDeepLink.notificationDismissIdentifiers(from: userInfo)
            #if canImport(UserNotifications)
            Self.removeDeliveredNotifications(threadID: ids.threadID, requestID: ids.requestID, asksOnly: false, nonAsksOnly: false)
            let envID = MultiHostBadgeCoordinator.notificationEnvironmentID(from: userInfo, fallbackThreadID: ids.threadID)
            _ = MultiHostBadgeCoordinator.shared.applyHostDismiss(
                environmentID: envID,
                reportedBadgeCount: ids.badgeCount
            )
            #endif
            completionHandler(.newData)
            return
        }
        completionHandler(.noData)
    }

    public func applicationWillResignActive(_ application: UIApplication) {
        ComposerDraftStore.live.flushIfPending()
        bootstrap.suspensionDriver.handleWillResignActive()
        let updated = ForegroundPresenceStore.shared.setAppLifecycle(active: false, visible: false)
        bootstrap.recordPendingPresence(updated.toClientPresenceState())
    }

    public func applicationDidBecomeActive(_ application: UIApplication) {
        bootstrap.suspensionDriver.handleDidBecomeActive()
        if let tokenHex = tokenLock.withLock({ cachedApnsTokenHex }) {
            #if DEBUG
            let apnsEnv = "sandbox"
            #else
            let apnsEnv = "production"
            #endif
            bootstrap.recordPendingApnsToken(hex: tokenHex, environment: apnsEnv)
        } else {
            #if canImport(UserNotifications)
            UNUserNotificationCenter.current().getNotificationSettings { settings in
                let authorized: Bool
                switch settings.authorizationStatus {
                case .authorized, .provisional, .ephemeral: authorized = true
                default: authorized = false
                }
                if authorized {
                    Task { @MainActor in
                        UIApplication.shared.registerForRemoteNotifications()
                    }
                }
            }
            #endif
        }
        let updated = ForegroundPresenceStore.shared.setAppLifecycle(active: true, visible: true)
        bootstrap.recordPendingPresence(updated.toClientPresenceState())
    }

    #if canImport(UserNotifications)
    nonisolated private static func applyHostNotificationDismiss(_ event: HostNotificationDismissEvent) {
        switch event.reason {
        case .requestResolved:
            removeDeliveredNotifications(
                threadID: event.threadOpenAsks == 0 ? event.threadID : nil,
                requestID: event.requestID,
                asksOnly: true,
                nonAsksOnly: false
            )
        case .threadRead:
            removeDeliveredNotifications(
                threadID: event.threadID,
                requestID: nil,
                asksOnly: false,
                nonAsksOnly: true
            )
        }
        _ = MultiHostBadgeCoordinator.shared.applyHostDismiss(
            environmentID: event.environmentID,
            reportedBadgeCount: event.badgeCount.map(Int.init)
        )
    }

    nonisolated private static func removeDeliveredNotifications(
        threadID: String?,
        requestID: String?,
        asksOnly: Bool,
        nonAsksOnly: Bool
    ) {
        let center = UNUserNotificationCenter.current()
        center.getDeliveredNotifications { notifications in
            let matching = notifications.compactMap { notif -> String? in
                let info = notif.request.content.userInfo
                let ids = GoatDeepLink.notificationDismissIdentifiers(from: info)
                let kind = ((info["kind"] as? String) ?? ((info["data"] as? [AnyHashable: Any])?["kind"] as? String) ?? "").lowercased()
                let isAsk = kind == "needs_you" || ids.requestID != nil
                if asksOnly && !isAsk { return nil }
                if nonAsksOnly && isAsk { return nil }
                if let requestID, !requestID.isEmpty, ids.requestID == requestID {
                    return notif.request.identifier
                }
                if let threadID, !threadID.isEmpty, let notifThread = ids.threadID,
                   HostScopedThreadID.rawThreadID(from: notifThread) == HostScopedThreadID.rawThreadID(from: threadID) {
                    return notif.request.identifier
                }
                return nil
            }
            if !matching.isEmpty {
                UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: matching)
            }
        }
    }
    #endif
}

#if canImport(UserNotifications)
extension GoatAppDelegate: UNUserNotificationCenterDelegate {
    nonisolated public func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        let userInfo = notification.request.content.userInfo
        if GoatDeepLink.isSilentNotificationDismiss(userInfo) {
            let ids = GoatDeepLink.notificationDismissIdentifiers(from: userInfo)
            Self.removeDeliveredNotifications(threadID: ids.threadID, requestID: ids.requestID, asksOnly: false, nonAsksOnly: false)
            let envID = MultiHostBadgeCoordinator.notificationEnvironmentID(from: userInfo, fallbackThreadID: ids.threadID)
            _ = MultiHostBadgeCoordinator.shared.applyHostDismiss(
                environmentID: envID,
                reportedBadgeCount: ids.badgeCount
            )
            completionHandler([])
            return
        }

        let isRemotePush = notification.request.trigger is UNPushNotificationTrigger
        let disposition = ForegroundNotificationPolicy.evaluate(
            identifier: notification.request.identifier,
            userInfo: userInfo,
            isRemotePush: isRemotePush,
            presence: ForegroundPresenceStore.shared.snapshot
        )
        switch disposition {
        case .suppress:
            completionHandler([])
        case .showBannerAndSound:
            completionHandler([.banner, .list, .sound])
        }
    }

    nonisolated public func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        if let link = GoatDeepLink.fromNotificationUserInfo(response.notification.request.content.userInfo) {
            PendingNotificationDeepLinkStore.shared.store(link)
        }
        completionHandler()
    }
}
#endif
#endif
