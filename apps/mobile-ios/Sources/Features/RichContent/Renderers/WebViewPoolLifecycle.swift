import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Moves the shared web view pool with the app: empty in the background, one view under memory pressure, back to normal when
/// the app is active again (RN `widgetWebViewLru.ts:393-404,459`; independent review of #6703, P2-3).
struct WebViewPoolLifecycle: ViewModifier {
    @Environment(\.scenePhase) private var scenePhase
    let pool: LiveHtmlWebViewPoolCoordinator

    func body(content: Content) -> some View {
        content
            .onChange(of: scenePhase) { _, phase in
                Self.handleScenePhase(phase, pool: pool)
            }
            #if canImport(UIKit)
            .onReceive(NotificationCenter.default.publisher(for: UIApplication.didReceiveMemoryWarningNotification)) { _ in
                pool.transition(to: .memoryWarning)
            }
            #endif
    }

    @MainActor
    static func handleScenePhase(_ phase: ScenePhase, pool: LiveHtmlWebViewPoolCoordinator) {
        switch phase {
        case .background: pool.transition(to: .background)
        case .active: pool.beginForegroundRestore()
        default: break
        }
    }
}

extension View {
    func webViewPoolLifecycle(_ pool: LiveHtmlWebViewPoolCoordinator = .shared) -> some View {
        modifier(WebViewPoolLifecycle(pool: pool))
    }
}
