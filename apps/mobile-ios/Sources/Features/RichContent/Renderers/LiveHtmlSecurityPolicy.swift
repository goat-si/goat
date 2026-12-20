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

/// Zero-exfiltration CSP, fragment sanitizer, navigation allowlist, height clamping, and script escaping.
/// Navigation policy delegates directly to Rust `wire_rich_ffi.rs::rich_navigation_decision_json` when `GoatClientCore` is linked.
public enum LiveHtmlSecurityPolicy {
    public static let minContentHeight: CGFloat = 64
    public static let defaultMaxContentHeight: CGFloat = 640
    public static let defaultInitialHeight: CGFloat = 220
    public static let maxFragmentBytes: Int = 256 * 1024

    public static let heightHandlerName = "goatHeight"
    public static let readyHandlerName = "goatVisualReady"
    public static let openLinkHandlerName = "goatOpenLink"
    public static let mcpAppHandlerName = "goatMcpBridge"
    public static let runtimeErrorHandlerName = "goatVisualError"

    public static let strictCSP: String =
        "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"
    public static let strictStaticSVGCSP: String =
        "default-src 'none'; style-src 'unsafe-inline'; script-src 'none'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"

    private static let svgHrefSchemeRegex = try? NSRegularExpression(
        pattern: #"\b(?:href|xlink:href|src)\s*=\s*(?:"\s*(?:javascript|vbscript|data:text/html)[^"]*"|'\s*(?:javascript|vbscript|data:text/html)[^']*')"#,
        options: [.caseInsensitive, .dotMatchesLineSeparators]
    )

    public static func csp(for mode: LiveHtmlRenderMode) -> String { mode == .svg ? strictStaticSVGCSP : strictCSP }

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

    public static func escapeForInlineScript(_ raw: String) -> String {
        raw.replacingOccurrences(of: "&", with: "\\u0026")
            .replacingOccurrences(of: "<", with: "\\u003c")
            .replacingOccurrences(of: ">", with: "\\u003e")
            .replacingOccurrences(of: "\u{2028}", with: "\\u2028")
            .replacingOccurrences(of: "\u{2029}", with: "\\u2029")
    }

    public static func serializeJSONLiteral(_ value: Any) -> String {
        if let str = value as? String {
            if let data = try? JSONSerialization.data(withJSONObject: [str], options: []),
               let arrayJSON = String(data: data, encoding: .utf8), arrayJSON.count >= 2 {
                return escapeForInlineScript(String(arrayJSON.dropFirst().dropLast()))
            }
            return "\"\""
        }
        guard JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .withoutEscapingSlashes]),
              let json = String(data: data, encoding: .utf8) else { return "null" }
        return escapeForInlineScript(json)
    }

    public static func sanitizeCSSValue(_ value: String) -> String {
        value.filter { !";{}<>".contains($0) }
    }

    public static func truncateToUTF8Budget(_ raw: String, maxBytes: Int = maxFragmentBytes) -> String {
        guard raw.utf8.count > maxBytes else { return raw }
        var byteCount = 0, endIndex = raw.startIndex
        for scalarIndex in raw.unicodeScalars.indices {
            let scalarLength = raw.unicodeScalars[scalarIndex].utf8.count
            if byteCount + scalarLength > maxBytes { break }
            byteCount += scalarLength
            endIndex = raw.unicodeScalars.index(after: scalarIndex)
        }
        return String(raw[..<endIndex])
    }

    public static func sanitizeFragment(_ rawFragment: String, mode: LiveHtmlRenderMode, stripScripts: Bool = false) -> String {
        var counter = MarkdownScanCounter()
        return sanitizeFragment(rawFragment, mode: mode, stripScripts: stripScripts, counter: &counter)
    }

    static func sanitizeFragment(
        _ rawFragment: String, mode: LiveHtmlRenderMode, stripScripts: Bool, counter: inout MarkdownScanCounter
    ) -> String {
        var output = truncateToUTF8Budget(rawFragment)
        output = LiveHtmlTagStripper.removeTags(output, name: "base", counter: &counter)
        output = LiveHtmlTagStripper.removeTags(output, name: "meta", attribute: "http-equiv", counter: &counter)
        output = LiveHtmlTagStripper.removeElements(output, name: "iframe", counter: &counter)
        output = LiveHtmlTagStripper.removeSelfClosing(output, name: "iframe", counter: &counter)
        output = LiveHtmlTagStripper.removeElements(output, name: "object", counter: &counter)
        output = LiveHtmlTagStripper.removeSelfClosing(output, name: "object", counter: &counter)
        output = LiveHtmlTagStripper.removeTags(output, name: "embed", counter: &counter)
        output = LiveHtmlTagStripper.removeTags(output, name: "link", counter: &counter)
        if mode == .svg || stripScripts {
            output = LiveHtmlTagStripper.removeElements(output, name: "script", counter: &counter)
            output = LiveHtmlTagStripper.removeSelfClosing(output, name: "script", counter: &counter)
            output = LiveHtmlTagStripper.removeEventAttributes(output, counter: &counter)
        }
        if mode == .svg {
            output = LiveHtmlTagStripper.removeElements(output, name: "foreignObject", counter: &counter)
            if let regex = svgHrefSchemeRegex {
                output = regex.stringByReplacingMatches(in: output, range: NSRange(output.startIndex..., in: output), withTemplate: "")
            }
        }
        return output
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
        let raw = url.absoluteString
        guard !raw.isEmpty, !containsControlCharacters(raw) else { return .block }
        let targetWithoutFragment = stripFragment(raw)
        if targetWithoutFragment.lowercased() == "about:blank" { return .allow }
        if (mode == .htmlRender || mode == .mcpApp), let sourceURL, isValidAssetSourceURL(sourceURL),
           targetWithoutFragment == stripFragment(sourceURL.absoluteString) { return .allow }
        if !isMainFrame, mode == .mcpApp, matchesAllowedHttpsFrameDomain(url, domains: allowedFrameDomains) { return .allow }
        if isMainFrame, isUserLinkActivated, isSafeExternalHttpsURL(url) { return .openExternal(url) }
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

    #if !canImport(GoatClientCore)
    private static let allowedFrameDomainRegex = try? NSRegularExpression(
        pattern: #"^https://(\*\.)?([a-z0-9-]+(?:\.[a-z0-9-]+)*)(?::(\d{1,5}))?$"#, options: [.caseInsensitive]
    )

    private static func stripFragment(_ raw: String) -> String {
        raw.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? ""
    }

    private static func matchesAllowedHttpsFrameDomain(_ url: URL, domains: [String]) -> Bool {
        guard isSafeExternalHttpsURL(url), !domains.isEmpty,
              let targetHost = URLComponents(url: url, resolvingAgainstBaseURL: false)?.host?.lowercased(),
              let regex = allowedFrameDomainRegex else { return false }
        let targetPort = URLComponents(url: url, resolvingAgainstBaseURL: false)?.port ?? 443
        for domain in domains {
            let trimmed = domain.trimmingCharacters(in: .whitespacesAndNewlines)
            guard let match = regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)),
                  let hostRange = Range(match.range(at: 2), in: trimmed) else { continue }
            let isWildcard = match.range(at: 1).location != NSNotFound
            let allowedHost = String(trimmed[hostRange]).lowercased()
            let allowedPort: Int = if match.range(at: 3).location != NSNotFound,
                let portRange = Range(match.range(at: 3), in: trimmed),
                let parsed = Int(trimmed[portRange]) { parsed } else { 443 }
            guard targetPort == allowedPort else { continue }
            if isWildcard ? targetHost.hasSuffix(".\(allowedHost)") : (targetHost == allowedHost) { return true }
        }
        return false
    }
    #endif

    private static func containsControlCharacters(_ raw: String) -> Bool {
        raw.unicodeScalars.contains { $0.value <= 0x1F || $0.value == 0x7F }
    }
}
