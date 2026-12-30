import Foundation
import Security
import SwiftUI

#if canImport(WebKit)
import WebKit
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Hardened Security Policy & Sanitizer

/// What the app itself checks around a visual: bridge secret and messages, addresses and heights. Documents, scripts, policies and
/// sanitizing are in the Rust core (`RustRichContentBridge`), as is the navigation policy.
public enum LiveHtmlSecurityPolicy {
    public static let minContentHeight: CGFloat = 64
    public static let defaultMaxContentHeight: CGFloat = 640
    public static let defaultInitialHeight: CGFloat = 220
    /// The most a visual inside a conversation may hold. A larger one is not drawn (`LiveHtmlOversizeNotice`) and never cut.
    public static let maxFragmentBytes: Int = 256 * 1024
    /// The most an artifact holds (ARTIFACT_MAX_TEXT_BYTES, crates/goat2-contracts/src/artifact.rs), so every stored one previews.
    public static let maxArtifactBytes: Int = 1_048_576

    public static let heightHandlerName = "goatHeight"
    public static let readyHandlerName = "goatVisualReady"
    public static let openLinkHandlerName = "goatOpenLink"
    public static let mcpAppHandlerName = "goatMcpBridge"
    public static let runtimeErrorHandlerName = "goatVisualError"

    public static func generateBridgeSecret() -> String {
        var bytes = [UInt8](repeating: 0, count: 16)
        if SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) != errSecSuccess {
            for index in bytes.indices { bytes[index] = UInt8.random(in: 0...255) }
        }
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    public static func constantTimeEqual(_ lhs: String, _ rhs: String) -> Bool {
        let a = Array(lhs.utf8), b = Array(rhs.utf8)
        guard a.count == b.count else { return false }
        var diff: UInt8 = 0
        for index in a.indices { diff |= a[index] ^ b[index] }
        return diff == 0
    }

    public static func clampContentHeight(
        _ rawHeight: CGFloat, minHeight: CGFloat = minContentHeight, maxHeight: CGFloat = defaultMaxContentHeight
    ) -> CGFloat {
        let safeMin = max(1, minHeight.isFinite ? minHeight : minContentHeight)
        let safeMax = max(safeMin, maxHeight.isFinite ? maxHeight : defaultMaxContentHeight)
        guard rawHeight.isFinite, rawHeight > 0 else { return safeMin }
        return min(safeMax, max(safeMin, ceil(rawHeight)))
    }

    public static func navigationDecision(
        for url: URL?, isMainFrame: Bool, isUserLinkActivated: Bool, mode: LiveHtmlRenderMode,
        sourceURL: URL? = nil, allowedFrameDomains: [String] = []
    ) -> LiveHtmlNavigationDecision {
        guard let url else { return .block }
        #if canImport(GoatClientCore)
        return RustRichContentBridge.navigationDecision(
            for: url, isMainFrame: isMainFrame, isUserLinkActivated: isUserLinkActivated,
            mode: mode, sourceURL: sourceURL, allowedFrameDomains: allowedFrameDomains
        )
        #else
        return .block
        #endif
    }

    public static func isSafeExternalHttpsURL(_ url: URL) -> Bool {
        let raw = url.absoluteString
        guard !raw.isEmpty, !containsControlCharacters(raw),
              let c = URLComponents(url: url, resolvingAgainstBaseURL: false),
              c.scheme?.lowercased() == "https", let host = c.host, !host.isEmpty,
              c.user == nil, c.password == nil else { return false }
        return true
    }

    public static func isValidAssetSourceURL(_ url: URL) -> Bool {
        let raw = url.absoluteString
        guard !raw.isEmpty, !containsControlCharacters(raw),
              let c = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let scheme = c.scheme?.lowercased(), let host = c.host?.lowercased(), !host.isEmpty,
              c.user == nil, c.password == nil else { return false }
        return scheme == "https" || (scheme == "http" && (host == "127.0.0.1" || host == "localhost" || host == "::1"))
    }

    public static func parseMcpAppMessage(_ payload: [String: Any]) -> McpAppBridgeMessage? {
        guard let method = payload["method"] as? String else { return nil }
        let params = payload["params"] as? [String: Any]
        let requestID = parseMcpRequestID(payload["id"])
        switch method {
        case "ui/initialize", "initialize":
            return .initialized(id: requestID, protocolVersion: params?["protocolVersion"] as? String)
        case "ui/notifications/size-changed":
            if let h = (params?["height"] as? NSNumber)?.doubleValue, h.isFinite, h > 0 { return .sizeChanged(height: CGFloat(h)) }
        case "tools/call":
            guard let requestID, let name = params?["name"] as? String, !name.trimmingCharacters(in: .whitespaces).isEmpty else { return nil }
            let argsObj = params?["arguments"] ?? [:]
            let argsJSON = (JSONSerialization.isValidJSONObject(argsObj)
                ? (try? JSONSerialization.data(withJSONObject: argsObj, options: [.sortedKeys, .withoutEscapingSlashes]))
                    .flatMap { String(data: $0, encoding: .utf8) }
                : nil) ?? "{}"
            return .toolCall(id: requestID, name: name, argumentsJSON: argsJSON)
        case "ui/open-link":
            if let href = params?["url"] as? String ?? params?["href"] as? String,
               let url = URL(string: href), isSafeExternalHttpsURL(url) { return .openLink(url) }
        case "ui/request-display-mode":
            if let mode = params?["mode"] as? String, (mode == "inline" || mode == "fullscreen") { return .requestDisplayMode(mode) }
        case "goat/send-prompt":
            if let prompt = (params?["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !prompt.isEmpty {
                return .sendPrompt(String(prompt.prefix(4000)))
            }
        case "ui/resource-teardown":
            return .teardownRequested
        default: break
        }
        return nil
    }

    private static func parseMcpRequestID(_ raw: Any?) -> McpAppRequestID? {
        if let str = raw as? String, !str.isEmpty { return .string(str) }
        if let number = raw as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() { return .number(number.int64Value) }
        return nil
    }

    private static func containsControlCharacters(_ raw: String) -> Bool {
        raw.unicodeScalars.contains { $0.value <= 0x1F || $0.value == 0x7F }
    }
}
