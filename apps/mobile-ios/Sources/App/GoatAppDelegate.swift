import Foundation
#if canImport(UIKit)
import UIKit
#endif
#if canImport(UserNotifications)
import UserNotifications
#endif

// MARK: - Multi-Host OS Badge Guard (`S3-02`)

/// Aggregates OS app-icon badge counts across all connected online hosts so a single-host
/// `notification_dismissed` frame or silent APNs dismiss push never clobbers a multi-host
/// aggregate badge count down to `0`, and offline hosts never leak stale counts into the OS badge.
public final class MultiHostBadgeCoordinator: @unchecked Sendable {
    public static let shared = MultiHostBadgeCoordinator()

    private let lock = NSLock()
    private let applyBadgeCount: @Sendable (Int) -> Void
    private var hasWorkspaceSync = false
    private var pairedHostCount: Int?
    private var onlineHostIDs: Set<String> = []
    private var badgeCountByHostID: [String: Int] = [:]
    private var lastAppliedBadgeCount: Int?
    private var seenSilentDismissKeys: Set<String> = []
    private var seenSilentDismissOrder: [String] = []
    private static let maxSeenSilentDismissKeys = 256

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

    /// Records the known paired host count (e.g. from persisted machine store) so cold background
    /// silent-dismiss wakes know whether the device is single-host or multi-host before sockets connect.
    public func setKnownPairedHostCount(_ count: Int) {
        lock.withLock {
            pairedHostCount = max(0, count)
        }
    }

    /// Reconciles the authoritative online host set and per-host actionable ask counts from the live
    /// workspace snapshot, excluding offline hosts and parent-routed items.
    ///
    /// Fails closed (does not wipe OS badge to `0`) while `isLiveWorkspaceLoaded == false` (cold hot-shell
    /// hydration) or while paired hosts exist but none are online yet (connecting / airplane mode).
    /// Clears the OS badge to `0` when the live workspace confirms zero paired machines remain.
    @discardableResult
    public func syncWorkspaceHosts(
        machines: [MachineSummary],
        inboxItems: [InboxDecisionItem],
        isLiveWorkspaceLoaded: Bool = true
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
            pairedHostCount = machines.count
            // Fail closed on cold hot-shell hydration or before live feeds have loaded.
            guard isLiveWorkspaceLoaded else {
                return (aggregateLocked(), false)
            }
            // Zero paired machines confirmed by live workspace -> clear OS badge to 0.
            if machines.isEmpty {
                hasWorkspaceSync = true
                onlineHostIDs = []
                badgeCountByHostID = [:]
                let changed = lastAppliedBadgeCount != 0
                lastAppliedBadgeCount = 0
                return (0, changed)
            }
            // Paired hosts exist, but none are connected yet (connecting / offline / airplane mode):
            // fail closed so pending lock-screen APNs badges are never wiped to 0.
            if onlineIDs.isEmpty {
                onlineHostIDs = []
                return (aggregateLocked(), false)
            }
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
    /// (missing badge, offline/connecting fail-closed state, or pre-sync / anonymous dismiss that could
    /// clobber a multi-host OS badge to `0`).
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
                    // Fail closed if paired hosts exist but none are currently online.
                    if onlineHostIDs.isEmpty && (pairedHostCount ?? 0) > 0 {
                        return nil
                    }
                    // Only update counts for currently connected online hosts; ignore stale offline hosts.
                    if onlineHostIDs.contains(envID) {
                        badgeCountByHostID[envID] = sanitized
                    }
                    let total = aggregateLocked()
                    let changed = lastAppliedBadgeCount != total
                    lastAppliedBadgeCount = total
                    return (total, changed)
                }

                // Pre-sync (cold background silent APNs wake before workspace sockets connect):
                // record this host's count, but NEVER clobber the OS badge to 0 unless explicitly single-host.
                badgeCountByHostID[envID] = sanitized
                let total = badgeCountByHostID.values.reduce(0) { $0 + max(0, $1) }
                if total == 0, (pairedHostCount ?? 2) > 1 {
                    return nil
                }
                let changed = lastAppliedBadgeCount != total
                lastAppliedBadgeCount = total
                return (total, changed)
            }

            // Anonymous dismiss push (no environmentId): never clobber a multi-host aggregate.
            let knownHostCount = max(
                pairedHostCount ?? 0,
                hasWorkspaceSync ? onlineHostIDs.count : badgeCountByHostID.count
            )
            if hasWorkspaceSync && onlineHostIDs.isEmpty && (pairedHostCount ?? 0) > 0 {
                return nil
            }
            guard knownHostCount <= 1, (hasWorkspaceSync || pairedHostCount == 1) else {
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

    /// Deduplicates repeated silent APNs dismiss deliveries by `eventId`/`event_id` or
    /// `(environmentId, sequence)` (RN `notificationDismissSync.ts` `MAX_SEEN_PUSH_EVENTS = 256`).
    /// Returns `true` if this dismiss should be processed, `false` if already seen.
    public func shouldProcessSilentDismiss(userInfo: [AnyHashable: Any]) -> Bool {
        guard let key = Self.silentDismissDedupKey(from: userInfo) else { return true }
        return lock.withLock {
            if seenSilentDismissKeys.contains(key) { return false }
            if seenSilentDismissOrder.count >= Self.maxSeenSilentDismissKeys,
               let oldest = seenSilentDismissOrder.first {
                seenSilentDismissOrder.removeFirst()
                seenSilentDismissKeys.remove(oldest)
            }
            seenSilentDismissKeys.insert(key)
            seenSilentDismissOrder.append(key)
            return true
        }
    }

    public static func silentDismissDedupKey(from userInfo: [AnyHashable: Any]) -> String? {
        let payload = ForegroundNotificationPolicy.flattenedPayload(userInfo)
        if let eventID = ForegroundNotificationPolicy.firstNonEmptyString(in: payload, keys: ["eventId", "event_id"]) {
            return "ev:\(eventID)"
        }
        let seq = (payload["sequence"] as? Int)
            ?? (payload["seq"] as? Int)
            ?? (payload["sequence"] as? String).flatMap(Int.init)
        if let seq, seq > 0 {
            let envID = notificationEnvironmentID(from: userInfo) ?? ""
            return "seq:\(envID):\(seq)"
        }
        return nil
    }

    public func reset() {
        lock.withLock {
            hasWorkspaceSync = false
            pairedHostCount = nil
            onlineHostIDs.removeAll()
            badgeCountByHostID.removeAll()
            lastAppliedBadgeCount = nil
            seenSilentDismissKeys.removeAll()
            seenSilentDismissOrder.removeAll()
        }
    }

    private func aggregateLocked() -> Int {
        if hasWorkspaceSync {
            if onlineHostIDs.isEmpty && (pairedHostCount ?? 0) > 0 {
                return lastAppliedBadgeCount ?? 0
            }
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
    nonisolated(unsafe) private var tempWebAlertObserver: (any NSObjectProtocol)?
    nonisolated(unsafe) private var didEnterBackgroundObserver: (any NSObjectProtocol)?
    nonisolated(unsafe) private var didBecomeActiveObserver: (any NSObjectProtocol)?

    public override init() {
        // Read here, before anything runs off the main thread. Later a background thread would have to wait for the main one.
        _ = GoatDeviceFamily.isPad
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
        if let tempWebAlertObserver {
            NotificationCenter.default.removeObserver(tempWebAlertObserver)
        }
        if let didEnterBackgroundObserver {
            NotificationCenter.default.removeObserver(didEnterBackgroundObserver)
        }
        if let didBecomeActiveObserver {
            NotificationCenter.default.removeObserver(didBecomeActiveObserver)
        }
    }

    public func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        GoatAppBootstrap.configureSharedURLCache()
        _ = bootstrap.crashCaptureManager.start()
        LiveStreamDiagnosticsStore.install()
        let inBackground = application.applicationState == .background
        ForegroundPresenceStore.shared.setAppLifecycle(
            active: application.applicationState == .active,
            visible: !inBackground
        )
        ForegroundPresenceStore.shared.noteLaunch(inBackground: inBackground)
        bootstrap.suspensionDriver.handleDidFinishLaunching(inBackground: inBackground)
        BackgroundAppRefreshCoordinator.shared.registerIfAvailable(bootstrap: bootstrap)
        LiveActivityActionCenter.shared.install(bootstrap: bootstrap)
        // UIApplicationSceneManifest skips the delegate's didEnterBackground/didBecomeActive callbacks (C-Gate R1 #3).
        let bundleID = bootstrap.identity.bundleIdentifier
        let bootstrapRef = bootstrap
        didEnterBackgroundObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification,
            object: nil,
            queue: .main
        ) { _ in
            BackgroundAppRefreshCoordinator.shared.scheduleIfAvailable(bundleIdentifier: bundleID)
        }
        didBecomeActiveObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification,
            object: nil,
            queue: .main
        ) { _ in
            #if canImport(UserNotifications)
            InteractiveNotificationActionCoordinator.registerCategoriesIfAvailable()
            #endif
            BackgroundAppRefreshCoordinator.shared.resumePendingAttachmentUploadsIfNeeded(bootstrap: bootstrapRef)
        }
        #if canImport(UserNotifications)
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        InteractiveNotificationActionCoordinator.registerCategoriesIfAvailable()
        dismissObserver = NotificationCenter.default.addObserver(
            forName: .goatLiveNotificationDismissed,
            object: nil,
            queue: .main
        ) { notification in
            guard let event = notification.userInfo?["event"] as? HostNotificationDismissEvent else { return }
            Self.applyHostNotificationDismiss(event)
        }
        tempWebAlertObserver = NotificationCenter.default.addObserver(
            forName: .goatLiveTemporaryWebSessionAlert,
            object: nil,
            queue: .main
        ) { notification in
            guard let alert = notification.userInfo?["alert"] as? HostTemporaryWebSessionAlertEvent else { return }
            Self.postTemporaryWebSessionLocalNotification(alert)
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

    /// A quick action that launches the app, or opens a new window, arrives here. Later ones go to the scene delegate.
    public func application(
        _ application: UIApplication,
        configurationForConnecting connectingSceneSession: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        guard connectingSceneSession.role == .windowApplication else { return connectingSceneSession.configuration }
        let configuration = UISceneConfiguration(name: nil, sessionRole: connectingSceneSession.role)
        configuration.delegateClass = GoatQuickActionSceneDelegate.self
        return configuration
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
        #if canImport(UserNotifications)
        let sealedProvisioner = SealedPushProvisioner.live(identity: bootstrap.identity)
        if SealedPushEnvelope.isPresent(in: userInfo) {
            guard let clear = sealedProvisioner.openClear(userInfo) else {
                completionHandler(.noData)
                return
            }
            _ = MultiHostBadgeCoordinator.shared.applyHostDismiss(
                environmentID: clear.pairedAs,
                reportedBadgeCount: clear.payload.badgeCount
            )
            Task { @MainActor in
                await clear.removeDelivered()
                completionHandler(.newData)
            }
            return
        }
        #endif
        if GoatDeepLink.isSilentNotificationDismiss(userInfo) {
            #if canImport(UserNotifications)
            if sealedProvisioner.shouldRejectUnsealedRemoteNotification() {
                completionHandler(.noData)
                return
            }
            #endif
            guard MultiHostBadgeCoordinator.shared.shouldProcessSilentDismiss(userInfo: userInfo) else {
                completionHandler(.noData)
                return
            }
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

    public func application(
        _ application: UIApplication,
        continue userActivity: NSUserActivity,
        restorationHandler: @escaping ([any UIUserActivityRestoring]?) -> Void
    ) -> Bool {
        _ = (application, restorationHandler)
        return Self.handleUniversalLinkUserActivity(userActivity)
    }

    /// Handles `NSUserActivityTypeBrowsingWeb` Universal Links (`U-P0-11`), buffering valid links in
    /// `PendingNotificationDeepLinkStore` for cold-start and warm `GoatAppRootView` navigation.
    @discardableResult
    public static func handleUniversalLinkUserActivity(_ userActivity: NSUserActivity) -> Bool {
        UniversalLinkActivityRouter.handle(userActivity: userActivity) { link in
            PendingNotificationDeepLinkStore.shared.store(link)
        }
    }

    public func applicationWillResignActive(_ application: UIApplication) {
        ComposerDraftStore.live.flushIfPending()
        bootstrap.suspensionDriver.handleWillResignActive()
        let updated = ForegroundPresenceStore.shared.setAppLifecycle(active: false, visible: true)
        bootstrap.recordPendingPresence(updated.toClientPresenceState())
    }

    public func applicationDidEnterBackground(_ application: UIApplication) {
        ComposerDraftStore.live.flushIfPending()
        bootstrap.suspensionDriver.handleDidEnterBackground()
        BackgroundAppRefreshCoordinator.shared.scheduleIfAvailable(
            bundleIdentifier: bootstrap.identity.bundleIdentifier
        )
        let updated = ForegroundPresenceStore.shared.setAppLifecycle(active: false, visible: false)
        bootstrap.recordPendingPresence(updated.toClientPresenceState())
    }

    public func applicationDidBecomeActive(_ application: UIApplication) {
        bootstrap.suspensionDriver.handleDidBecomeActive()
        #if canImport(UserNotifications)
        InteractiveNotificationActionCoordinator.registerCategoriesIfAvailable()
        #endif
        BackgroundAppRefreshCoordinator.shared.resumePendingAttachmentUploadsIfNeeded(bootstrap: bootstrap)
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
    nonisolated private static func postTemporaryWebSessionLocalNotification(_ alert: HostTemporaryWebSessionAlertEvent) {
        guard Bundle.main.bundleURL.pathExtension == "app" else { return }
        let content = UNMutableNotificationContent()
        content.title = GoatL10n.sourceText("New temporary web session")
        let detail = [alert.browserLabel, alert.ipRegion]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
        content.body = detail.isEmpty ? alert.origin : "\(alert.origin) · \(detail)"
        content.sound = .default
        content.userInfo = ["v": 1, "kind": "temporary_web_session_alert", "environmentId": alert.environmentID, "sessionId": alert.sessionID]
        let req = UNNotificationRequest(identifier: "goat-temp-web-\(alert.sessionID)", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(req, withCompletionHandler: nil)
    }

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
        if SealedPushEnvelope(userInfo: userInfo)?.op == .clear {
            completionHandler([.badge])
            return
        }
        let isRemotePush = notification.request.trigger is UNPushNotificationTrigger
        if GoatDeepLink.isSilentNotificationDismiss(userInfo) {
            if isRemotePush && SealedPushProvisioner.live(identity: bootstrap.identity).shouldRejectUnsealedRemoteNotification() {
                completionHandler([])
                return
            }
            if MultiHostBadgeCoordinator.shared.shouldProcessSilentDismiss(userInfo: userInfo) {
                let ids = GoatDeepLink.notificationDismissIdentifiers(from: userInfo)
                Self.removeDeliveredNotifications(threadID: ids.threadID, requestID: ids.requestID, asksOnly: false, nonAsksOnly: false)
                let envID = MultiHostBadgeCoordinator.notificationEnvironmentID(from: userInfo, fallbackThreadID: ids.threadID)
                _ = MultiHostBadgeCoordinator.shared.applyHostDismiss(
                    environmentID: envID,
                    reportedBadgeCount: ids.badgeCount
                )
            }
            completionHandler([])
            return
        }

        let disposition = ForegroundNotificationPolicy.evaluate(
            identifier: notification.request.identifier,
            userInfo: userInfo,
            isRemotePush: isRemotePush,
            presence: ForegroundPresenceStore.shared.snapshot,
            resolveMachine: { [client = bootstrap.coreClient] in LiveGoatCoreClient.pairedEnvironmentID(forPushMachine: $0, client: client) }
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
        let actionID = response.actionIdentifier
        let userInfo = response.notification.request.content.userInfo
        if InteractiveNotificationActionCoordinator.isInteractiveAction(actionID) {
            let userText = (response as? UNTextInputNotificationResponse)?.userText
            let payload = InteractiveNotificationActionCoordinator.extractPayload(from: userInfo)
            let req = response.notification.request
            let content = req.content
            let flat = ForegroundNotificationPolicy.flattenedPayload(userInfo)
            let delivery = NotificationDeliveryContext(
                isRemotePush: req.trigger is UNPushNotificationTrigger,
                notificationIdentifier: req.identifier,
                categoryIdentifier: content.categoryIdentifier,
                shownTitle: content.title,
                shownSubtitle: content.subtitle,
                shownBody: content.body,
                receiptID: userInfo[ApprovalAlertReceipt.userInfoReceiptIDKey] as? String,
                eventID: ForegroundNotificationPolicy.firstNonEmptyString(in: flat, keys: ["eventId", "event_id"])
            )
            let bootstrap = self.bootstrap
            let notificationID = req.identifier
            let completionBox = SendableCompletionBox(completionHandler)
            Task.detached(priority: .userInitiated) {
                defer { completionBox.call() }
                let cutover = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
                guard cutover.allowsClientStartup else {
                    InteractiveNotificationActionCoordinator.postFailureRecoveryNotificationIfAvailable(payload: payload)
                    return
                }
                let ledger: ApprovalAlertReceiptLedger? = if let live = await LiveGoatCoreClient.resolveLiveClient(from: bootstrap.coreClient) {
                    live.sealedPush.receiptLedger
                } else {
                    SealedPushProvisioner.live(identity: bootstrap.identity).receiptLedger
                }
                let outcome = await InteractiveNotificationActionCoordinator.handleAction(
                    actionIdentifier: actionID,
                    userText: userText,
                    payload: payload,
                    client: bootstrap.coreClient,
                    delivery: delivery,
                    ledger: ledger
                )
                switch outcome {
                case .accepted, .queuedOffline:
                    UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [notificationID])
                case .rejected, .failed, .timedOut:
                    InteractiveNotificationActionCoordinator.postFailureRecoveryNotificationIfAvailable(payload: payload)
                case .ignored:
                    break
                }
                await BackgroundAppRefreshCoordinator.quiesceBackgroundSQLiteIfNeeded(bootstrap: bootstrap)
            }
            return
        }
        if actionID == UNNotificationDefaultActionIdentifier,
           let link = GoatDeepLink.fromNotificationUserInfo(userInfo)
        {
            PendingNotificationDeepLinkStore.shared.store(link)
            if let targetEnv = MultiHostBadgeCoordinator.notificationEnvironmentID(from: userInfo) {
                let bootstrap = self.bootstrap
                Task.detached(priority: .userInitiated) {
                    guard await bootstrap.awaitCutoverMigration(waitForUnlock: false).allowsClientStartup,
                          let live = await LiveGoatCoreClient.resolveLiveClient(from: bootstrap.coreClient) else { return }
                    live.explicitDialPairedMachineIfNeeded(environmentID: targetEnv)
                }
            }
        }
        completionHandler()
    }
}

private final class SendableCompletionBox: @unchecked Sendable {
    private let lock = NSLock()
    private var handler: (() -> Void)?

    init(_ handler: @escaping () -> Void) {
        self.handler = handler
    }

    func call() {
        let fn = lock.withLock { () -> (() -> Void)? in
            defer { handler = nil }
            return handler
        }
        if let fn {
            DispatchQueue.main.async { fn() }
        }
    }
}
#endif
#endif
