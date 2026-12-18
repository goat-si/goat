import GoatMobileiOSCore
import SwiftUI

@main
struct GoatMobileiOSApp: App {
    #if canImport(UIKit)
    @UIApplicationDelegateAdaptor(GoatAppDelegate.self) private var appDelegate
    #endif

    var body: some Scene {
        WindowGroup {
            #if canImport(UIKit)
            GoatAppRootView(
                client: UnconfiguredGoatCoreClient(),
                identity: appDelegate.bootstrap.identity,
                protectedDataGate: appDelegate.bootstrap.protectedDataGate,
                migrator: appDelegate.bootstrap.legacySecureStoreMigrator
            )
            #else
            GoatAppRootView(
                client: UnconfiguredGoatCoreClient(),
                identity: .current()
            )
            #endif
        }
    }
}
