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
public enum LiveHtmlSecurityPolicy {
    public static let minContentHeight: CGFloat = 64
    public static let defaultMaxContentHeight: CGFloat = 640
    public static let defaultInitialHeight: CGFloat = 220
    public static let maxFragmentBytes: Int = 256 * 1024

    public static let heightHandlerName = "goatHeight"
    public static let readyHandlerName = "goatVisualReady"
    public static let openLinkHandlerName = "goatOpenLink"
    public static let mcpAppHandlerName = "goatMcpBridge"
    /// Script errors and unhandled rejections the visual raised (RN `goat/error`).
    public static let runtimeErrorHandlerName = "goatVisualError"

    /// Strict zero-egress CSP for interactive `live-html` / `html.render` / `mcp-app` documents.
    public static let strictCSP: String =
        "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"

    /// Static non-scriptable CSP for `.svg` mode (`script-src 'none'`).
    public static let strictStaticSVGCSP: String =
        "default-src 'none'; style-src 'unsafe-inline'; script-src 'none'; img-src data: blob:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"

    public static func csp(for mode: LiveHtmlRenderMode) -> String {
        mode == .svg ? strictStaticSVGCSP : strictCSP
    }

    /// Generates a cryptographically random 128-bit lowercase hex bridge secret (32 hex chars).
    public static func generateBridgeSecret() -> String {
        var bytes = [UInt8](repeating: 0, count: 16)
        let status = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        if status != errSecSuccess {
            for index in bytes.indices {
                bytes[index] = UInt8.random(in: 0...255)
            }
        }
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    /// Constant-time string comparison for validating per-instance bridge secrets.
    public static func constantTimeEqual(_ lhs: String, _ rhs: String) -> Bool {
        let a = Array(lhs.utf8)
        let b = Array(rhs.utf8)
        guard a.count == b.count else { return false }
        var diff: UInt8 = 0
        for index in a.indices {
            diff |= a[index] ^ b[index]
        }
        return diff == 0
    }

    /// Clamps dynamic WebView content height cleanly (default `[64pt, 640pt]`).
    public static func clampContentHeight(
        _ rawHeight: CGFloat,
        minHeight: CGFloat = minContentHeight,
        maxHeight: CGFloat = defaultMaxContentHeight
    ) -> CGFloat {
        let safeMin = max(1, minHeight.isFinite ? minHeight : minContentHeight)
        let safeMax = max(safeMin, maxHeight.isFinite ? maxHeight : defaultMaxContentHeight)
        guard rawHeight.isFinite, rawHeight > 0 else {
            return safeMin
        }
        return min(safeMax, max(safeMin, ceil(rawHeight)))
    }

    /// Escapes characters that can break out of inline `<script>` blocks or JS literals.
    public static func escapeForInlineScript(_ raw: String) -> String {
        raw
            .replacingOccurrences(of: "&", with: "\\u0026")
            .replacingOccurrences(of: "<", with: "\\u003c")
            .replacingOccurrences(of: ">", with: "\\u003e")
            .replacingOccurrences(of: "\u{2028}", with: "\\u2028")
            .replacingOccurrences(of: "\u{2029}", with: "\\u2029")
    }

    /// Serializes a JSON-compatible object into a `<script>`-safe JavaScript literal.
    public static func serializeJSONLiteral(_ value: Any) -> String {
        if let str = value as? String {
            if let data = try? JSONSerialization.data(withJSONObject: [str], options: []),
               let arrayJSON = String(data: data, encoding: .utf8),
               arrayJSON.count >= 2 {
                let inner = String(arrayJSON.dropFirst().dropLast())
                return escapeForInlineScript(inner)
            }
            return "\"\""
        }
        guard JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .withoutEscapingSlashes]),
              let json = String(data: data, encoding: .utf8) else {
            return "null"
        }
        return escapeForInlineScript(json)
    }

    /// Sanitizes CSS property values to prevent rule or tag injection inside `<style>`.
    public static func sanitizeCSSValue(_ value: String) -> String {
        value.filter { ch in
            ch != ";" && ch != "{" && ch != "}" && ch != "<" && ch != ">"
        }
    }

    /// Truncates raw fragment safely to `maxBytes` without splitting UTF-8 scalar boundaries.
    public static func truncateToUTF8Budget(_ raw: String, maxBytes: Int = maxFragmentBytes) -> String {
        guard raw.utf8.count > maxBytes else { return raw }
        var byteCount = 0
        var endIndex = raw.startIndex
        for scalarIndex in raw.unicodeScalars.indices {
            let scalarLength = raw.unicodeScalars[scalarIndex].utf8.count
            if byteCount + scalarLength > maxBytes {
                break
            }
            byteCount += scalarLength
            endIndex = raw.unicodeScalars.index(after: scalarIndex)
        }
        return String(raw[..<endIndex])
    }

    /// Strips dangerous self-navigation/exfiltration elements from untrusted HTML/SVG fragments.
    /// When `stripScripts == true` (always true for `.svg` and for non-final streaming frames),
    /// `<script>` tags and inline `on*` event attributes are also removed.
    public static func sanitizeFragment(
        _ rawFragment: String,
        mode: LiveHtmlRenderMode,
        stripScripts: Bool = false
    ) -> String {
        var counter = MarkdownScanCounter()
        return sanitizeFragment(rawFragment, mode: mode, stripScripts: stripScripts, counter: &counter)
    }

    /// The same strips, in the same order, as the regex replacements they replace (iOS feed regex sweep): the tag and
    /// attribute patterns were quadratic on a 256 KiB fragment, so they are LiveHtmlTagStripper scans; the SVG href pattern
    /// is linear and stays a regex.
    static func sanitizeFragment(_ rawFragment: String, mode: LiveHtmlRenderMode, stripScripts: Bool,
                                 counter: inout MarkdownScanCounter) -> String {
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
            output = replacingMatches(in: output,
                pattern: #"(?is)\b(?:href|xlink:href|src)\s*=\s*(?:"\s*(?:javascript|vbscript|data:text/html)[^"]*"|'\s*(?:javascript|vbscript|data:text/html)[^']*')"#,
                with: "")
        }

        return output
    }

    /// Fail-closed navigation policy:
    /// - Allows `about:blank` (with or without fragment).
    /// - For asset-backed `.htmlRender` / `.mcpApp` modes with `sourceURL`, allows exact initial URI (ignoring fragment).
    /// - For `.mcpApp` subframes, allows strictly matching declared `https://` `allowedFrameDomains`.
    /// - Blocks arbitrary top-level navigation inside the sandbox; delegates user-activated safe `https://` links to `.openExternal`.
    public static func navigationDecision(
        for url: URL?,
        isMainFrame: Bool,
        isUserLinkActivated: Bool,
        mode: LiveHtmlRenderMode,
        sourceURL: URL? = nil,
        allowedFrameDomains: [String] = []
    ) -> LiveHtmlNavigationDecision {
        guard let url else { return .block }
        let raw = url.absoluteString
        guard !raw.isEmpty, !containsControlCharacters(raw) else {
            return .block
        }

        let targetWithoutFragment = stripFragment(raw)
        if targetWithoutFragment.lowercased() == "about:blank" {
            return .allow
        }

        // Exact initial asset URI match for asset-backed `html.render` / `mcp-app` (mirrors RN HtmlRenderWebView / McpAppWebView).
        if (mode == .htmlRender || mode == .mcpApp),
           let sourceURL,
           isValidAssetSourceURL(sourceURL),
           targetWithoutFragment == stripFragment(sourceURL.absoluteString) {
            return .allow
        }

        // Subframe allowlist strictly for MCP Apps with declared HTTPS frameDomains.
        if !isMainFrame, mode == .mcpApp, matchesAllowedHttpsFrameDomain(url, domains: allowedFrameDomains) {
            return .allow
        }

        // User-tapped safe https:// links delegate outside the WebView to the host callback.
        if isMainFrame, isUserLinkActivated, isSafeExternalHttpsURL(url) {
            return .openExternal(url)
        }

        return .block
    }

    /// Validates that `url` is a clean `https://` URL without credentials or control characters.
    public static func isSafeExternalHttpsURL(_ url: URL) -> Bool {
        let raw = url.absoluteString
        guard !raw.isEmpty, !containsControlCharacters(raw) else { return false }
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false) else {
            return false
        }
        guard components.scheme?.lowercased() == "https",
              let host = components.host, !host.isEmpty,
              components.user == nil,
              components.password == nil else {
            return false
        }
        return true
    }

    /// Validates an asset-backed `html.render` or `mcp-app` initial URL (`https://` or local `http://127.0.0.1` / `localhost`).
    public static func isValidAssetSourceURL(_ url: URL) -> Bool {
        let raw = url.absoluteString
        guard !raw.isEmpty, !containsControlCharacters(raw),
              let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let scheme = components.scheme?.lowercased(),
              let host = components.host?.lowercased(), !host.isEmpty,
              components.user == nil, components.password == nil else {
            return false
        }
        if scheme == "https" {
            return true
        }
        if scheme == "http", (host == "127.0.0.1" || host == "localhost" || host == "::1") {
            return true
        }
        return false
    }

    /// Parses an authenticated MCP App JSON-RPC message envelope from the WebView bridge,
    /// preserving distinct string vs numeric request IDs (`"1"` vs `1`).
    public static func parseMcpAppMessage(_ payload: [String: Any]) -> McpAppBridgeMessage? {
        if let method = payload["method"] as? String {
            let params = payload["params"] as? [String: Any]
            let requestID = parseMcpRequestID(payload["id"])
            switch method {
            case "ui/initialize", "initialize":
                return .initialized(id: requestID, protocolVersion: params?["protocolVersion"] as? String)
            case "ui/notifications/size-changed":
                if let h = (params?["height"] as? NSNumber)?.doubleValue, h.isFinite, h > 0 {
                    return .sizeChanged(height: CGFloat(h))
                }
            case "tools/call":
                guard let requestID else { return nil }
                if let name = params?["name"] as? String, !name.trimmingCharacters(in: .whitespaces).isEmpty {
                    let argsObj = params?["arguments"] ?? [:]
                    let argsJSON: String
                    if JSONSerialization.isValidJSONObject(argsObj),
                       let data = try? JSONSerialization.data(withJSONObject: argsObj, options: [.sortedKeys, .withoutEscapingSlashes]),
                       let text = String(data: data, encoding: .utf8) {
                        argsJSON = text
                    } else {
                        argsJSON = "{}"
                    }
                    return .toolCall(id: requestID, name: name, argumentsJSON: argsJSON)
                }
            case "ui/open-link":
                if let href = params?["url"] as? String ?? params?["href"] as? String,
                   let url = URL(string: href),
                   isSafeExternalHttpsURL(url) {
                    return .openLink(url)
                }
            case "ui/request-display-mode":
                if let mode = params?["mode"] as? String, (mode == "inline" || mode == "fullscreen") {
                    return .requestDisplayMode(mode)
                }
            case "goat/send-prompt":
                if let prompt = (params?["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !prompt.isEmpty {
                    return .sendPrompt(String(prompt.prefix(4000)))
                }
            case "ui/resource-teardown":
                return .teardownRequested
            default:
                break
            }
        }
        return nil
    }

    private static func parseMcpRequestID(_ raw: Any?) -> McpAppRequestID? {
        guard let raw else { return nil }
        if let str = raw as? String, !str.isEmpty {
            return .string(str)
        }
        if let number = raw as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() {
            return .number(number.int64Value)
        }
        return nil
    }

    private static func stripFragment(_ raw: String) -> String {
        raw.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init) ?? ""
    }

    private static func matchesAllowedHttpsFrameDomain(_ url: URL, domains: [String]) -> Bool {
        guard isSafeExternalHttpsURL(url), !domains.isEmpty,
              let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let targetHost = components.host?.lowercased() else {
            return false
        }
        let targetPort = components.port ?? 443
        let pattern = #"^https://(\*\.)?([a-z0-9-]+(?:\.[a-z0-9-]+)*)(?::(\d{1,5}))?$"#
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]) else {
            return false
        }
        for domain in domains {
            let trimmed = domain.trimmingCharacters(in: .whitespacesAndNewlines)
            guard let match = regex.firstMatch(in: trimmed, range: NSRange(trimmed.startIndex..., in: trimmed)),
                  let hostRange = Range(match.range(at: 2), in: trimmed) else {
                continue
            }
            let isWildcard = match.range(at: 1).location != NSNotFound
            let allowedHost = String(trimmed[hostRange]).lowercased()
            let allowedPort: Int
            if match.range(at: 3).location != NSNotFound,
               let portRange = Range(match.range(at: 3), in: trimmed),
               let parsedPort = Int(trimmed[portRange]) {
                allowedPort = parsedPort
            } else {
                allowedPort = 443
            }
            guard targetPort == allowedPort else { continue }
            if isWildcard {
                if targetHost.hasSuffix(".\(allowedHost)") {
                    return true
                }
            } else if targetHost == allowedHost {
                return true
            }
        }
        return false
    }

    private static func containsControlCharacters(_ raw: String) -> Bool {
        raw.unicodeScalars.contains { scalar in
            scalar.value <= 0x1F || scalar.value == 0x7F
        }
    }

    private static func replacingMatches(in text: String, pattern: String, with replacement: String) -> String {
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return text }
        let range = NSRange(text.startIndex..., in: text)
        return regex.stringByReplacingMatches(in: text, range: range, withTemplate: replacement)
    }
}

