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
            #if DEBUG
            if GoatPreviewDemoLaunch.isRequested() {
                GoatAppRootView(client: PreviewGoatCoreClient(), identity: .preview)
            } else {
                liveRootView
            }
            #else
            liveRootView
            #endif
            #else
            GoatAppRootView(
                client: UnconfiguredGoatCoreClient(),
                identity: .current()
            )
            #endif
        }
    }

    #if canImport(UIKit)
    private var liveRootView: GoatAppRootView {
        GoatAppRootView(
            client: UnconfiguredGoatCoreClient(),
            identity: appDelegate.bootstrap.identity,
            protectedDataGate: appDelegate.bootstrap.protectedDataGate,
            cutoverGate: appDelegate.bootstrap.cutoverGate
        )
    }
    #endif
}
