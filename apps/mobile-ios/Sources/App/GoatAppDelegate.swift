import Foundation
#if canImport(UIKit)
import UIKit

/// Expo-free `UIApplicationDelegate` wiring `GoatSuspensionDriver` so SQLite WAL connections
/// quiesce and close cleanly before iOS suspends the process (`0xdead10cc` prevention).
public final class GoatAppDelegate: NSObject, UIApplicationDelegate {
    public let suspensionCoordinator: SerialSuspensionCoordinator
    public let suspensionDriver: GoatSuspensionDriver
    public let protectedDataGate: ProtectedDataGate

    public override init() {
        let coordinator = SerialSuspensionCoordinator()
        self.suspensionCoordinator = coordinator
        self.suspensionDriver = GoatSuspensionDriver(
            target: coordinator,
            taskRunner: UIKitSuspensionBackgroundTaskRunner.shared
        )
        self.protectedDataGate = ProtectedDataGate()
        super.init()
    }

    public func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        suspensionDriver.handleDidFinishLaunching(
            inBackground: application.applicationState == .background
        )
        return true
    }

    public func applicationWillResignActive(_ application: UIApplication) {
        suspensionDriver.handleWillResignActive()
    }

    public func applicationDidBecomeActive(_ application: UIApplication) {
        suspensionDriver.handleDidBecomeActive()
    }
}
#endif
