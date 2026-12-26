import GoatMobileiOSCore
import SwiftUI

@main
struct GoatMobileiOSApp: App {
    #if canImport(UIKit)
    @UIApplicationDelegateAdaptor(GoatAppDelegate.self) private var appDelegate
    #endif

    init() {
        // First, because the consent store reads the storage that this may put back.
        DemoModeController.shared.recoverAtLaunch()
        AIDataConsentGate.shared.requireConsent()
    }

    var body: some Scene {
        WindowGroup {
            #if canImport(UIKit)
            #if DEBUG
            if GoatPreviewDemoLaunch.isRequested() {
                let _ = GoatCoreLog.info(
                    "Active core client: PreviewGoatCoreClient (penChannel=\(GoatPreviewDemoLaunch.identity().penChannel.rawValue), reason=debug_preview_launch_flag)"
                )
                GoatAppRootView(client: PreviewGoatCoreClient(), identity: GoatPreviewDemoLaunch.identity())
            } else if GoatPreviewDemoLaunch.isUnpairedRequested() {
                DemoModeRoot(identity: GoatPreviewDemoLaunch.identity()) {
                    GoatAppRootView(client: GoatPreviewDemoLaunch.unpairedClient(), identity: GoatPreviewDemoLaunch.identity())
                }
            } else {
                rootView
            }
            #else
            rootView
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
    private var rootView: some View {
        DemoModeRoot(identity: appDelegate.bootstrap.identity) { liveRootView }
    }

    private var liveRootView: GoatAppRootView {
        GoatAppRootView(
            client: appDelegate.bootstrap.coreClient,
            identity: appDelegate.bootstrap.identity,
            protectedDataGate: appDelegate.bootstrap.protectedDataGate,
            cutoverGate: appDelegate.bootstrap.cutoverGate,
            memoryPressureHandler: appDelegate.bootstrap.memoryPressureHandler
        )
    }
    #endif
}
