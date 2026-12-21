import Foundation
#if canImport(UIKit)
import UIKit
#if canImport(UserNotifications)
import UserNotifications
#endif

/// Expo-free `UIApplicationDelegate` wiring `GoatAppBootstrap`, `GoatSuspensionDriver`,
/// `UNUserNotificationCenterDelegate`, APNs device-token registration, `notification_dismissed`
/// banner cleanup, and `set_client_presence` lifecycle heartbeats.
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
        bootstrap.suspensionDriver.handleDidFinishLaunching(
            inBackground: application.applicationState == .background
        )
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
            if let badge = ids.badgeCount {
                UNUserNotificationCenter.current().setBadgeCount(badge) { _ in }
            }
            #endif
            completionHandler(.newData)
            return
        }
        completionHandler(.noData)
    }

    public func applicationWillResignActive(_ application: UIApplication) {
        ComposerDraftStore.live.flushIfPending()
        bootstrap.suspensionDriver.handleWillResignActive()
        let inactive = ClientPresenceState(focused: false, visible: false)
        bootstrap.recordPendingPresence(inactive)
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
        let active = ClientPresenceState(focused: true, visible: true)
        bootstrap.recordPendingPresence(active)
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
        if let badge = event.badgeCount {
            UNUserNotificationCenter.current().setBadgeCount(Int(badge)) { _ in }
        }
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
            if let badge = ids.badgeCount {
                center.setBadgeCount(badge) { _ in }
            }
            completionHandler([])
            return
        }
        completionHandler([.banner, .list, .sound, .badge])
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
