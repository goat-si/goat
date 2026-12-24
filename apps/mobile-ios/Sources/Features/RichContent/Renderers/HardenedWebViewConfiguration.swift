import Foundation
import SwiftUI
#if canImport(WebKit)
import WebKit

/// Weak message-handler proxy, the hardened configuration and its teardown for `HardenedWebViewRepresentable`.
final class WeakScriptMessageHandler: NSObject, WKScriptMessageHandler {
    weak var target: (any WKScriptMessageHandler)?
    init(target: any WKScriptMessageHandler) {
        self.target = target
    }
    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        target?.userContentController(userContentController, didReceive: message)
    }
}

@MainActor
func makeHardenedConfiguration(
    coordinator: LiveHtmlWebViewCoordinator,
    bridgeSecret: String,
    mode: LiveHtmlRenderMode,
    sourceURL: URL?,
    isDocument: Bool = false
) -> WKWebViewConfiguration {
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()

    let controller = WKUserContentController()
    let proxy = WeakScriptMessageHandler(target: coordinator)

    // Register bridge handlers strictly in isolated `.defaultClient` content world so untrusted page scripts
    // cannot see or invoke `window.webkit.messageHandlers.*`.
    controller.add(proxy, contentWorld: .defaultClient, name: LiveHtmlSecurityPolicy.heightHandlerName)
    controller.add(proxy, contentWorld: .defaultClient, name: LiveHtmlSecurityPolicy.readyHandlerName)
    controller.add(proxy, contentWorld: .defaultClient, name: LiveHtmlSecurityPolicy.openLinkHandlerName)
    controller.add(proxy, contentWorld: .defaultClient, name: LiveHtmlSecurityPolicy.mcpAppHandlerName)
    controller.add(proxy, contentWorld: .defaultClient, name: LiveHtmlSecurityPolicy.runtimeErrorHandlerName)

    if mode != .svg {
        controller.addUserScript(
            WKUserScript(
                source: LiveHtmlDocumentBuilder.pageWorldEgressLockdownScript,
                injectionTime: .atDocumentStart,
                forMainFrameOnly: true,
                in: .page
            )
        )
    }

    if isDocument {
        controller.addUserScript(
            WKUserScript(
                source: LiveHtmlDocumentBuilder.buildEarlyErrorScript(bridgeSecret: bridgeSecret),
                injectionTime: .atDocumentStart,
                forMainFrameOnly: true,
                in: .defaultClient
            )
        )
    }

    // Isolated observer script runs in `.defaultClient` (works even for static `.svg` where page scripts are disabled).
    controller.addUserScript(
        WKUserScript(
            source: LiveHtmlDocumentBuilder.buildIsolatedBridgeScript(
                bridgeSecret: bridgeSecret,
                enableMcpRelay: mode == .mcpApp
            ),
            injectionTime: .atDocumentEnd,
            forMainFrameOnly: true,
            in: .defaultClient
        )
    )

    // Install external-network blocking rule list BEFORE initial load for all inline fragment documents.
    // Asset-backed URI loads (`sourceURL != nil`) rely on exact-URI navigation allowlist + CSP instead of blanket `^https?://.*` blocking.
    if sourceURL == nil {
        coordinator.installContentRulesIfNeeded(on: controller)
    } else {
        coordinator.markContentRulesReadyWithoutNetworkBlock()
    }

    configuration.userContentController = controller
    return configuration
}

@MainActor
func cleanupHardenedWebView(_ webView: WKWebView, coordinator: LiveHtmlWebViewCoordinator) {
    coordinator.mcpChannel?.detach(id: coordinator.mcpAttachmentID)
    let controller = webView.configuration.userContentController
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.heightHandlerName, contentWorld: .defaultClient)
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.readyHandlerName, contentWorld: .defaultClient)
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.openLinkHandlerName, contentWorld: .defaultClient)
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.mcpAppHandlerName, contentWorld: .defaultClient)
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.runtimeErrorHandlerName, contentWorld: .defaultClient)
    controller.removeAllUserScripts()
    webView.navigationDelegate = nil
    webView.uiDelegate = nil
    webView.stopLoading()
}
#endif
