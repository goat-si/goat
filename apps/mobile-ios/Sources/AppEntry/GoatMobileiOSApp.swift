import GoatMobileiOSCore
import SwiftUI

@main
struct GoatMobileiOSApp: App {
    #if canImport(UIKit)
    @UIApplicationDelegateAdaptor(GoatAppDelegate.self) private var appDelegate
    #endif

    private let identity = GoatAppIdentity.current()

    var body: some Scene {
        WindowGroup {
            GoatAppRootView(
                client: UnconfiguredGoatCoreClient(),
                identity: identity
            )
        }
    }
}
