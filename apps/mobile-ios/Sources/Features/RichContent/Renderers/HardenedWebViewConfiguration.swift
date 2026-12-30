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

    var scripts: [(LiveHtmlCoreScript, WKUserScriptInjectionTime, WKContentWorld)] = []
    if mode != .svg { scripts.append((.lockdown, .atDocumentStart, .page)) }
    if isDocument { scripts.append((.earlyErrors(secret: bridgeSecret), .atDocumentStart, .defaultClient)) }
    // The isolated bridge also works for a static `.svg`, where page scripts are disabled.
    scripts.append((.isolatedBridge(secret: bridgeSecret, relayAppMessages: mode == .mcpApp), .atDocumentEnd, .defaultClient))
    configuration.userContentController = controller
    for (script, time, world) in scripts {
        guard let source = RustRichContentBridge.liveHtmlScript(script).text else {
            coordinator.refuseToLoad()
            return configuration
        }
        controller.addUserScript(WKUserScript(source: source, injectionTime: time, forMainFrameOnly: true, in: world))
    }

    // Install external-network blocking rule list BEFORE initial load for all inline fragment documents.
    // Asset-backed URI loads (`sourceURL != nil`) rely on exact-URI navigation allowlist + CSP instead of blanket `^https?://.*` blocking.
    if sourceURL == nil {
        coordinator.installContentRulesIfNeeded(on: controller)
    } else {
        coordinator.markContentRulesReadyWithoutNetworkBlock()
    }

    return configuration
}

@MainActor
func cleanupHardenedWebView(_ webView: WKWebView, coordinator: LiveHtmlWebViewCoordinator) {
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
