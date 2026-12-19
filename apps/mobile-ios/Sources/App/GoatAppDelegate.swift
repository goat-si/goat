import Foundation
#if canImport(UIKit)
import UIKit

/// Expo-free `UIApplicationDelegate` wiring `GoatAppBootstrap` and `GoatSuspensionDriver`.
///
/// Because SwiftUI apps declare `UIApplicationSceneManifest`, UIKit skips `applicationWillResignActive`
/// and `applicationDidBecomeActive` delegate callbacks; `GoatSuspensionDriver` observes all four
/// `UIApplication.*Notification` notifications directly and deduplicates transitions.
public final class GoatAppDelegate: NSObject, UIApplicationDelegate {
    public let bootstrap: GoatAppBootstrap

    public override init() {
        self.bootstrap = GoatAppBootstrap(
            identity: .current(),
            protectedDataGate: ProtectedDataGate(),
            taskRunner: UIKitSuspensionBackgroundTaskRunner.shared,
            postCutoverHook: GoatAppBootstrap.rnPreferencesCutover
        )
        super.init()
    }

    public func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        bootstrap.suspensionDriver.handleDidFinishLaunching(
            inBackground: application.applicationState == .background
        )
        return true
    }

    public func applicationWillResignActive(_ application: UIApplication) {
        ComposerDraftStore.live.flushIfPending()
        bootstrap.suspensionDriver.handleWillResignActive()
    }

    public func applicationDidBecomeActive(_ application: UIApplication) {
        bootstrap.suspensionDriver.handleDidBecomeActive()
    }
}
#endif
