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

// MARK: - Render Mode, Chrome Style & Navigation Policy

/// Supported sandboxed WebView rendering modes matching shipping GOAT 2 Mobile RN renderers.
public enum LiveHtmlRenderMode: String, Sendable, Equatable, Hashable {
    case liveHtml = "live-html"
    case svg = "svg"
    case htmlRender = "html.render"
    case mcpApp = "mcp-app"

    public var displayTitle: String {
        switch self {
        case .liveHtml: return "Live Visual"
        case .svg: return "SVG Visual"
        case .htmlRender: return "HTML Render"
        case .mcpApp: return "MCP App"
        }
    }
}

/// Visual chrome wrapper mode decoupled from `fullscreen` LRU bypass so embedded views stay LRU-bounded.
public enum LiveHtmlChromeStyle: Sendable, Equatable {
    /// Standalone card with header bar, expand affordance, and `16pt` border.
    case card
    /// Borderless embedded frame hosted inside another card (e.g. `MermaidDiagramView`); still obeys LRU pool.
    case embedded
}

/// Fail-closed navigation decision for sandboxed WebView requests.
public enum LiveHtmlNavigationDecision: Sendable, Equatable {
    case allow
    case openExternal(URL)
    case block
}

/// Payload handed to the host fullscreen sheet when the user taps the expand action.
public struct LiveHtmlExpandPayload: Sendable, Equatable {
    public let title: String
    public let mode: LiveHtmlRenderMode
    public let fragment: String
    public let sourceURL: URL?

    public init(title: String, mode: LiveHtmlRenderMode, fragment: String, sourceURL: URL? = nil) {
        self.title = title
        self.mode = mode
        self.fragment = fragment
        self.sourceURL = sourceURL
    }
}

/// Preserves JSON-RPC request ID type (`number` vs `string`) so `"1"` and `1` never collide.
public enum McpAppRequestID: Sendable, Equatable, Hashable {
    case string(String)
    case number(Int64)

    public var jsonValue: Any {
        switch self {
        case .string(let value): return value
        case .number(let value): return NSNumber(value: value)
        }
    }
}

/// Inbound JSON-RPC / host-bridge messages emitted by an `McpApp` sandboxed WebView.
public enum McpAppBridgeMessage: Sendable, Equatable {
    case initialized(id: McpAppRequestID?, protocolVersion: String?)
    case sizeChanged(height: CGFloat)
    case toolCall(id: McpAppRequestID, name: String, argumentsJSON: String)
    case openLink(URL)
    case requestDisplayMode(String)
    case teardownRequested
}

/// Main-actor controller enabling hosts to push JSON-RPC responses/tool results into a live `McpApp` WebView.
@MainActor
public final class LiveHtmlMcpChannel: ObservableObject {
    private var sender: ((String) -> Void)?

    public init() {}

    fileprivate func attach(_ sender: ((String) -> Void)?) {
        self.sender = sender
    }

    /// Delivers a JSON-RPC object (`result` / `error` / notification) into the mounted WebView.
    public func sendJSONRPC(_ object: [String: Any]) {
        let script = LiveHtmlDocumentBuilder.buildMcpAppDeliveryScript(jsonRPCObject: object)
        sender?(script)
    }
}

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
        var output = truncateToUTF8Budget(rawFragment)

        let blockedTagPatterns = [
            #"(?is)<base\b[^>]*>"#,
            #"(?is)<meta\b[^>]*\bhttp-equiv\b[^>]*>"#,
            #"(?is)<iframe\b[^>]*>.*?</iframe>"#,
            #"(?is)<iframe\b[^>]*/>"#,
            #"(?is)<object\b[^>]*>.*?</object>"#,
            #"(?is)<object\b[^>]*/>"#,
            #"(?is)<embed\b[^>]*>"#,
            #"(?is)<link\b[^>]*>"#,
        ]
        for pattern in blockedTagPatterns {
            output = replacingMatches(in: output, pattern: pattern, with: "")
        }

        if mode == .svg || stripScripts {
            let scriptStripPatterns = [
                #"(?is)<script\b[^>]*>.*?</script>"#,
                #"(?is)<script\b[^>]*/>"#,
                #"(?is)\s+on[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#,
            ]
            for pattern in scriptStripPatterns {
                output = replacingMatches(in: output, pattern: pattern, with: "")
            }
        }

        if mode == .svg {
            let svgStripPatterns = [
                #"(?is)<foreignObject\b[^>]*>.*?</foreignObject>"#,
                #"(?is)\b(?:href|xlink:href|src)\s*=\s*(?:"\s*(?:javascript|vbscript|data:text/html)[^"]*"|'\s*(?:javascript|vbscript|data:text/html)[^']*')"#,
            ]
            for pattern in svgStripPatterns {
                output = replacingMatches(in: output, pattern: pattern, with: "")
            }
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

// MARK: - Exact RN htmlRenderTheme CSS Token Mapping

/// Maps `GoatColorPalette` + `ColorScheme` to exact RN `htmlRenderTheme` & mobile theme CSS variables.
public enum LiveHtmlThemeTokens {
    private static let defaultSansFont =
        #"-apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", system-ui, sans-serif"#
    private static let defaultMonoFont =
        #""SF Mono", "SFMono-Regular", Menlo, Consolas, monospace"#

    public static func cssVariables(
        for palette: GoatColorPalette,
        colorScheme: ColorScheme,
        fontScale: CGFloat = 1.0
    ) -> [(String, String)] {
        let clampedScale = min(1.35, max(0.85, fontScale.isFinite ? fontScale : 1.0))
        let chartPalette = colorScheme == .dark ? GoatChartSeriesPalette.dark : GoatChartSeriesPalette.light
        let scaleStr = String(format: "%.2f", clampedScale)

        return [
            // Exact RN mobile CSS variables
            ("--color-screen", palette.screen.hexString),
            ("--color-card", palette.card.hexString),
            ("--color-foreground", palette.foreground.hexString),
            ("--color-foreground-muted", palette.foregroundMuted.hexString),
            ("--color-border", palette.border.hexString),
            ("--color-focus", palette.focus.hexString),

            // Canonical GOAT htmlRenderTheme variables
            ("--background", palette.screen.hexString),
            ("--foreground", palette.foreground.hexString),
            ("--surface-canvas", palette.screen.hexString),
            ("--surface-code-well", palette.recessedTray.hexString),
            ("--surface-card", palette.card.hexString),
            ("--surface-card-raised", palette.groupedCard.hexString),
            ("--surface-overlay", palette.sheet.hexString),
            ("--card", palette.card.hexString),
            ("--card-foreground", palette.foreground.hexString),
            ("--muted", palette.recessedTray.hexString),
            ("--muted-foreground", palette.foregroundMuted.hexString),
            ("--border", palette.border.hexString),
            ("--input", palette.border.hexString),
            ("--ring", palette.focus.hexString),
            ("--primary", palette.primary.hexString),
            ("--primary-foreground", palette.primaryForeground.hexString),
            ("--accent", palette.focus.hexString),
            ("--accent-foreground", palette.primaryForeground.hexString),
            ("--destructive", palette.danger.hexString),
            ("--destructive-foreground", palette.primaryForeground.hexString),
            ("--warning", palette.warning.hexString),
            ("--success", palette.statusOnline.hexString),
            ("--code-background", palette.recessedTray.hexString),
            ("--code-foreground", palette.foreground.hexString),
            ("--chart-1", chartPalette[0].hexString),
            ("--chart-2", chartPalette[1].hexString),
            ("--chart-3", chartPalette[2].hexString),
            ("--chart-4", chartPalette[3].hexString),
            ("--chart-5", chartPalette[4].hexString),
            ("--chart-6", chartPalette[5].hexString),
            ("--radius", "10px"),
            ("--font-sans", defaultSansFont),
            ("--font-mono", defaultMonoFont),
            ("--goat-font-scale", scaleStr),
        ]
    }

    public static func rootCSSRule(for palette: GoatColorPalette, colorScheme: ColorScheme, fontScale: CGFloat = 1.0) -> String {
        let modeName = colorScheme == .dark ? "dark" : "light"
        let declarations = cssVariables(for: palette, colorScheme: colorScheme, fontScale: fontScale)
            .map { name, value in
                "\(name):\(LiveHtmlSecurityPolicy.sanitizeCSSValue(value));"
            }
            .joined()
        return ":root{color-scheme:\(modeName);\(declarations)}"
    }
}

// MARK: - Hardened HTML Document & Script Builder

/// Constructs CSP-hardened, theme-synced HTML documents, isolated content-world bridge scripts,
/// reload-free theme updates, and incremental fragment patches.
public enum LiveHtmlDocumentBuilder {
    /// Page-world zero-egress lockdown injected at `.atDocumentStart` before any author script runs.
    public static let pageWorldEgressLockdownScript: String = """
    (function(){"use strict";
    var d=Object.getOwnPropertyDescriptor(window,"__goatSandboxEgressLocked");
    if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;
    var def=Object.defineProperty,refApply=Reflect.apply;
    function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}
    lock(window,"__goatSandboxEgressLocked",true);
    function isBlocked(u){var s=String(u==null?"":u).replace(/[\\u0000-\\u0020]+/g,"").toLowerCase();return s.indexOf("//")===0||/^(?:https?:|wss?:)/.test(s);}
    var blocked=["RTCPeerConnection","webkitRTCPeerConnection","mozRTCPeerConnection","RTCDataChannel","Worker","SharedWorker","WebSocket","EventSource"];
    for(var i=0;i<blocked.length;i++){lock(window,blocked[i],undefined);}
    lock(window,"open",function(){return null;});
    if(typeof navigator!=="undefined"&&navigator){lock(navigator,"serviceWorker",undefined);lock(navigator,"mediaDevices",undefined);lock(navigator,"sendBeacon",function(){return false;});}
    if(typeof window.fetch==="function"){var origFetch=window.fetch;lock(window,"fetch",function(input,init){var u=typeof input==="string"?input:(input&&typeof input==="object"&&"url" in input?input.url:String(input));if(isBlocked(u)){return Promise.reject(new TypeError("Sandbox network egress blocked"));}return refApply(origFetch,this,[input,init]);});}
    if(typeof window.XMLHttpRequest==="function"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open==="function"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,"open",function(m,u){if(isBlocked(u)){throw new TypeError("Sandbox network egress blocked");}return refApply(origOpen,this,arguments);});}
    })();
    """

    /// Builds the isolated `.defaultClient` content-world observer script so untrusted author scripts
    /// in `.page` world cannot access `webkit.messageHandlers` or `bridgeSecret`.
    public static func buildIsolatedBridgeScript(bridgeSecret: String, enableMcpRelay: Bool = false) -> String {
        let encodedSecret = LiveHtmlSecurityPolicy.serializeJSONLiteral(bridgeSecret)
        let mcpRelaySnippet: String
        if enableMcpRelay {
            mcpRelaySnippet = """
            var mcpHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.mcpAppHandlerName)?handlers.\(LiveHtmlSecurityPolicy.mcpAppHandlerName):null;
            window.addEventListener("message",function(ev){
              if(ev.source!==window)return;
              var d=ev.data;
              if(!d||typeof d!=="object"||d.jsonrpc!=="2.0"||typeof d.method!=="string")return;
              if(mcpHandler){try{mcpHandler.postMessage({secret:secret,message:d});}catch(_e){}}
            });
            """
        } else {
            mcpRelaySnippet = ""
        }
        return """
        (function(){"use strict";
        var secret=\(encodedSecret);
        var handlers=window.webkit&&window.webkit.messageHandlers?window.webkit.messageHandlers:null;
        var heightHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.heightHandlerName)?handlers.\(LiveHtmlSecurityPolicy.heightHandlerName):null;
        var readyHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.readyHandlerName)?handlers.\(LiveHtmlSecurityPolicy.readyHandlerName):null;
        var linkHandler=handlers&&handlers.\(LiveHtmlSecurityPolicy.openLinkHandlerName)?handlers.\(LiveHtmlSecurityPolicy.openLinkHandlerName):null;
        \(mcpRelaySnippet)
        var lastH=0,rafId=0;
        function measureHeight(){
          var root=document.getElementById("goat-viz-root")||document.body;
          if(!root)return 0;
          var rect=root.getBoundingClientRect();
          return Math.ceil(Math.max(root.scrollHeight||0,Math.ceil(rect.height||0)));
        }
        function reportHeight(){
          var h=measureHeight();
          if(h>0&&Math.abs(h-lastH)>=2){
            lastH=h;
            if(heightHandler){try{heightHandler.postMessage({secret:secret,height:h});}catch(_e){}}
          }
        }
        function scheduleMeasure(){
          if(rafId)return;
          rafId=window.requestAnimationFrame(function(){rafId=0;reportHeight();});
        }
        document.addEventListener("click",function(ev){
          if(!ev.isTrusted)return;
          var anchor=ev.target&&ev.target.closest?ev.target.closest("a[href]"):null;
          if(!anchor)return;
          var href=anchor.getAttribute("href")||"";
          if(/^https:\\/\\//i.test(href)){
            ev.preventDefault();
            if(linkHandler){try{linkHandler.postMessage({secret:secret,href:href});}catch(_e){}}
          }else if(href.charAt(0)!=="#"){
            ev.preventDefault();
          }
        },true);
        function finishReveal(){
          reportHeight();
          window.requestAnimationFrame(function(){
            window.requestAnimationFrame(function(){
              reportHeight();
              if(readyHandler){try{readyHandler.postMessage({secret:secret,ready:true});}catch(_e){}}
            });
          });
        }
        if(document.readyState==="complete"){finishReveal();}else{window.addEventListener("load",finishReveal);}
        if(typeof ResizeObserver!=="undefined"){
          var ro=new ResizeObserver(scheduleMeasure);
          var r=document.getElementById("goat-viz-root")||document.body;
          if(r)ro.observe(r);
          scheduleMeasure();
        }
        if(typeof MutationObserver!=="undefined"){
          var mo=new MutationObserver(scheduleMeasure);
          var mr=document.getElementById("goat-viz-root")||document.body;
          if(mr)mo.observe(mr,{childList:true,subtree:true,attributes:true});
        }
        })();
        """
    }

    /// Builds the complete hardened HTML document loaded at `about:blank`.
    /// Note: For `.svg` mode, CSP uses `script-src 'none'` (strictly static, zero inline script tags).
    /// When `isFinal == false`, author `<script>` tags are stripped so non-final streaming shells never execute scripts prematurely.
    public static func buildDocument(
        fragment: String,
        mode: LiveHtmlRenderMode,
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        bridgeSecret: String,
        fontScale: CGFloat = 1.0,
        fullscreen: Bool = false,
        isFinal: Bool = true
    ) -> String {
        let appearance = colorScheme == .dark ? "dark" : "light"
        let sanitizedBody = LiveHtmlSecurityPolicy.sanitizeFragment(fragment, mode: mode, stripScripts: !isFinal)
        let themeCSS = LiveHtmlThemeTokens.rootCSSRule(for: palette, colorScheme: colorScheme, fontScale: fontScale)
        let csp = LiveHtmlSecurityPolicy.csp(for: mode)

        let renderedContent: String
        if mode == .svg {
            renderedContent = #"<div class="goat-svg-stage">"# + sanitizedBody + "</div>"
        } else {
            renderedContent = sanitizedBody
        }

        let kitCSS = """
        :root{--hairline-width:1px}
        @media (resolution >= 1.5x){:root{--hairline-width:0.5px}}
        *,*::before,*::after{box-sizing:border-box}
        html{background:transparent;color:var(--color-foreground);font-family:var(--font-sans);font-size:max(12px,calc(14px * var(--goat-font-scale,1)));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}
        html::-webkit-scrollbar{display:none}
        body{margin:0;padding:\(fullscreen ? "16px" : "0");background:\(fullscreen ? "var(--color-screen)" : "transparent");color:var(--color-foreground);overflow-x:hidden}
        #goat-viz-root{width:100%;min-width:0;overflow-y:\(fullscreen ? "visible" : "hidden")}
        .goat-svg-stage{width:100%;display:flex;align-items:center;justify-content:center;padding:8px}
        .goat-svg-stage svg{max-width:100%;height:auto;display:block}
        svg,canvas,img{max-width:100%;display:block}
        a{color:var(--color-focus);text-decoration:underline;text-underline-offset:2px}
        table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}
        th,td{padding:7px 10px;border-bottom:var(--hairline-width) solid var(--color-border);text-align:left}
        th{color:var(--color-foreground-muted);background:var(--muted);font-weight:600}
        code,pre{font-family:var(--font-mono)}
        .card,.stat-card{background:var(--color-card);color:var(--color-foreground);border:var(--hairline-width) solid var(--color-border);border-radius:var(--radius);padding:12px 14px}
        .viz-grid,.stat-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}
        """

        // Keep static `.svg` documents 100% script-free (`script-src 'none'`).
        // For interactive documents, only include the zero-egress lockdown inline; the secret-authenticated
        // height/ready/link bridge runs strictly in the isolated `.defaultClient` WKContentWorld so author
        // scripts in `.page` world can never inspect `bridgeSecret` or `webkit.messageHandlers`.
        _ = bridgeSecret
        let headScriptTag: String
        if mode == .svg {
            headScriptTag = ""
        } else {
            headScriptTag = "<script>\(pageWorldEgressLockdownScript)</script>"
        }

        return """
        <!doctype html>
        <html class="\(appearance)" data-theme="\(appearance)">
        <head>
        <meta charset="utf-8">
        <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">
        <meta http-equiv="x-dns-prefetch-control" content="off">
        <meta http-equiv="Content-Security-Policy" content="\(csp)">
        <style id="goat-theme">\(themeCSS)\(kitCSS)</style>
        \(headScriptTag)
        </head>
        <body><div id="goat-viz-root">\(renderedContent)</div></body>
        </html>
        """
    }

    /// Generates a guaranteed syntactically valid, reload-free JavaScript snippet that updates theme variables
    /// live on Light/Dark switch (JSON-serialized so quoted font stacks never break JS syntax).
    public static func buildThemeUpdateScript(
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        fontScale: CGFloat = 1.0
    ) -> String {
        let modeName = colorScheme == .dark ? "dark" : "light"
        let pairs = LiveHtmlThemeTokens.cssVariables(for: palette, colorScheme: colorScheme, fontScale: fontScale)
        var varsDict: [String: String] = [:]
        for (key, value) in pairs {
            varsDict[key] = LiveHtmlSecurityPolicy.sanitizeCSSValue(value)
        }
        let payload: [String: Any] = [
            "type": "goat/theme",
            "mode": modeName,
            "tokens": varsDict,
        ]
        let hostContextNotification: [String: Any] = [
            "jsonrpc": "2.0",
            "method": "ui/notifications/host-context-changed",
            "params": [
                "theme": modeName,
                "styles": ["variables": varsDict],
            ],
        ]
        let encodedPayload = LiveHtmlSecurityPolicy.serializeJSONLiteral(payload)
        let encodedHostContext = LiveHtmlSecurityPolicy.serializeJSONLiteral(hostContextNotification)

        return """
        (function(){
          var p=\(encodedPayload);
          var root=document.documentElement;
          if(root){
            var isDark=p.mode==="dark";
            root.classList.toggle("dark",isDark);
            root.classList.toggle("light",!isDark);
            root.setAttribute("data-theme",p.mode);
            root.style.colorScheme=p.mode;
            var tokens=p.tokens||{};
            var keys=Object.keys(tokens);
            for(var i=0;i<keys.length;i++){root.style.setProperty(keys[i],tokens[keys[i]]);}
          }
          if(typeof window.__goatVizApplyTheme==="function"){try{window.__goatVizApplyTheme(p);}catch(_e){}}
          try{window.postMessage(\(encodedHostContext),"*");}catch(_e){}
          try{window.dispatchEvent(new CustomEvent("themechange",{detail:p}));}catch(_e){}
        })();
        """
    }

    /// Generates a reload-free DOM reconciliation patch script for streaming HTML/SVG updates.
    /// Reconciles matching DOM nodes in place (preserving live `<input>`/`<textarea>`/`<select>` user state)
    /// and executes inline scripts strictly ONCE when `isFinal == true` (`data-goat-executed="1"`).
    public static func buildFragmentPatchScript(
        fragment: String,
        mode: LiveHtmlRenderMode,
        isFinal: Bool = true
    ) -> String {
        let sanitized = LiveHtmlSecurityPolicy.sanitizeFragment(fragment, mode: mode, stripScripts: false)
        let wrapped = mode == .svg ? #"<div class="goat-svg-stage">"# + sanitized + "</div>" : sanitized
        let encodedHTML = LiveHtmlSecurityPolicy.serializeJSONLiteral(wrapped)
        let activateScripts = (isFinal && mode != .svg) ? "true" : "false"
        let isFinalFlag = isFinal ? "true" : "false"
        return """
        (function(){
          var root=document.getElementById("goat-viz-root");
          if(!root)return;
          var isFinal=\(isFinalFlag);
          var tpl=document.createElement("template");
          tpl.innerHTML=\(encodedHTML);
          var scripts=[];
          var found=tpl.content.querySelectorAll("script");
          for(var i=0;i<found.length;i++){
            var sc=found[i];
            scripts.push({type:sc.type||"",text:sc.textContent||""});
            if(sc.parentNode)sc.parentNode.removeChild(sc);
          }
          function syncNode(cur,next){
            if(cur.nodeType!==next.nodeType)return false;
            if(cur.nodeType===3||cur.nodeType===8){
              if(cur.nodeValue!==next.nodeValue)cur.nodeValue=next.nodeValue;
              return true;
            }
            if(cur.nodeType!==1||cur.tagName!==next.tagName||cur.namespaceURI!==next.namespaceURI)return false;
            var cAttrs=Array.prototype.slice.call(cur.attributes||[]);
            for(var a=0;a<cAttrs.length;a++){
              var cname=cAttrs[a].name;
              if(cname==="data-goat-executed")continue;
              if(!next.hasAttribute(cname))cur.removeAttribute(cname);
            }
            var nAttrs=Array.prototype.slice.call(next.attributes||[]);
            for(var b=0;b<nAttrs.length;b++){
              var nname=nAttrs[b].name,nval=nAttrs[b].value;
              if(!isFinal&&nname.toLowerCase().indexOf("on")===0)continue;
              if(cur.getAttribute(nname)!==nval)cur.setAttribute(nname,nval);
            }
            syncChildren(cur,next);
            return true;
          }
          function syncChildren(target,source){
            var src=Array.prototype.slice.call(source.childNodes);
            var curKids=Array.prototype.slice.call(target.childNodes);
            for(var k=0;k<src.length;k++){
              var nextChild=src[k],curChild=curKids[k];
              if(!curChild){
                target.appendChild(nextChild);
              }else if(!syncNode(curChild,nextChild)){
                target.replaceChild(nextChild,curChild);
              }
            }
            while(target.childNodes.length>src.length){
              target.removeChild(target.lastChild);
            }
          }
          syncChildren(root,tpl.content);
          if(\(activateScripts)&&scripts.length>0&&root.getAttribute("data-goat-executed")!=="1"){
            root.setAttribute("data-goat-executed","1");
            for(var j=0;j<scripts.length;j++){
              var en=scripts[j];
              if(en.type&&en.type!=="text/javascript"&&en.type!=="application/javascript"&&en.type!=="module")continue;
              var ex=document.createElement("script");
              if(en.type)ex.type=en.type;
              ex.textContent=en.text;
              root.appendChild(ex);
            }
          }
        })();
        """
    }

    /// Generates an MCP App JSON-RPC delivery script (tool result or host context update).
    public static func buildMcpAppDeliveryScript(jsonRPCObject: [String: Any]) -> String {
        let encoded = LiveHtmlSecurityPolicy.serializeJSONLiteral(jsonRPCObject)
        return """
        (function(){
          var msg=\(encoded);
          if(typeof window.__goatMcpAppReceive==="function"){window.__goatMcpAppReceive(msg);}
          else{window.postMessage(msg,"*");}
        })();
        """
    }
}

// MARK: - Bounded WebView LRU Pool Coordinator (Compatible with GoatWebViewLRUPolicy)

/// Main-actor observable coordinator wrapping `GoatWebViewLRUPolicy<String>` (`normal: 2 / memoryWarning: 1 / background: 0`)
/// and per-slot cached height retention so evicted WebViews preserve layout stability.
@MainActor
public final class LiveHtmlWebViewPoolCoordinator: ObservableObject {
    public static let shared = LiveHtmlWebViewPoolCoordinator()

    @Published public private(set) var activeSlotIDs: Set<String> = []
    @Published public private(set) var poolState: GoatWebViewPoolState = .normal

    private var policy: GoatWebViewLRUPolicy<String>
    private var cachedHeights: [String: CGFloat] = [:]
    private let maxCachedHeights = 256

    public init(state: GoatWebViewPoolState = .normal) {
        self.policy = GoatWebViewLRUPolicy<String>(state: state)
        self.poolState = state
    }

    @discardableResult
    public func acquire(slotID: String) -> Bool {
        _ = policy.touch(slotID)
        syncState()
        return activeSlotIDs.contains(slotID)
    }

    public func isActive(slotID: String) -> Bool {
        activeSlotIDs.contains(slotID)
    }

    @discardableResult
    public func transition(to newState: GoatWebViewPoolState) -> [String] {
        let evicted = policy.transition(to: newState)
        syncState()
        return evicted
    }

    public func recordHeight(_ height: CGFloat, for slotID: String) {
        let clamped = LiveHtmlSecurityPolicy.clampContentHeight(height)
        if cachedHeights.count >= maxCachedHeights, cachedHeights[slotID] == nil, let firstKey = cachedHeights.keys.first {
            cachedHeights.removeValue(forKey: firstKey)
        }
        cachedHeights[slotID] = clamped
    }

    public func cachedHeight(for slotID: String) -> CGFloat? {
        cachedHeights[slotID]
    }

    private func syncState() {
        poolState = policy.state
        activeSlotIDs = Set(policy.lruOrder)
    }
}

// MARK: - LiveHtmlWebView (SwiftUI Container)

/// Hardened `WKWebView` container supporting `live-html`, `svg`, `html.render`, and `McpApp` fragments/URIs.
/// Enforces strict CSP, content-rule installation prior to load, isolated `.defaultClient` bridge world,
/// RN `htmlRenderTheme` CSS variables (reload-free Light/Dark sync), dynamic `goatHeight` sizing,
/// fullscreen expand, external `https://` link delegation, and bounded LRU pool reuse (`GoatWebViewLRUPolicy`).
public struct LiveHtmlWebView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme

    public let fragment: String
    public let sourceURL: URL?
    public let mode: LiveHtmlRenderMode
    public let isFinal: Bool
    public let chromeStyle: LiveHtmlChromeStyle
    public let title: String?
    public let explicitSlotID: String?
    public let minHeight: CGFloat
    public let maxHeight: CGFloat
    public let fullscreen: Bool
    public let allowedFrameDomains: [String]
    public let mcpChannel: LiveHtmlMcpChannel?
    public let onOpenExternalURL: ((URL) -> Void)?
    public let onExpand: ((LiveHtmlExpandPayload) -> Void)?
    public let onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?

    @ObservedObject private var pool: LiveHtmlWebViewPoolCoordinator
    @State private var generatedSlotID: String = UUID().uuidString
    @State private var measuredHeight: CGFloat
    @State private var isReady: Bool = false
    @State private var didCrash: Bool = false
    @State private var reloadGeneration: Int = 0
    @State private var bridgeSecret: String = LiveHtmlSecurityPolicy.generateBridgeSecret()

    public init(
        fragment: String = "",
        sourceURL: URL? = nil,
        mode: LiveHtmlRenderMode = .liveHtml,
        isFinal: Bool = true,
        chromeStyle: LiveHtmlChromeStyle = .card,
        title: String? = nil,
        slotID: String? = nil,
        minHeight: CGFloat = LiveHtmlSecurityPolicy.minContentHeight,
        maxHeight: CGFloat = LiveHtmlSecurityPolicy.defaultMaxContentHeight,
        fullscreen: Bool = false,
        allowedFrameDomains: [String] = [],
        pool: LiveHtmlWebViewPoolCoordinator = .shared,
        mcpChannel: LiveHtmlMcpChannel? = nil,
        onOpenExternalURL: ((URL) -> Void)? = nil,
        onExpand: ((LiveHtmlExpandPayload) -> Void)? = nil,
        onMcpAppMessage: ((McpAppBridgeMessage) -> Void)? = nil
    ) {
        self.fragment = fragment
        self.sourceURL = sourceURL
        self.mode = mode
        self.isFinal = isFinal
        self.chromeStyle = chromeStyle
        self.title = title
        self.explicitSlotID = slotID
        self.minHeight = minHeight
        self.maxHeight = maxHeight
        self.fullscreen = fullscreen
        self.allowedFrameDomains = allowedFrameDomains
        self._pool = ObservedObject(wrappedValue: pool)
        self.mcpChannel = mcpChannel
        let cached = slotID.flatMap { pool.cachedHeight(for: $0) }
        let initial = cached ?? LiveHtmlSecurityPolicy.defaultInitialHeight
        self._measuredHeight = State(initialValue: LiveHtmlSecurityPolicy.clampContentHeight(initial, minHeight: minHeight, maxHeight: maxHeight))
        self.onOpenExternalURL = onOpenExternalURL
        self.onExpand = onExpand
        self.onMcpAppMessage = onMcpAppMessage
    }

    private var effectiveSlotID: String {
        if let explicitSlotID, !explicitSlotID.isEmpty {
            return explicitSlotID
        }
        return "\(mode.rawValue):\(generatedSlotID)"
    }

    public var body: some View {
        let slotKey = effectiveSlotID
        let isSlotActive = fullscreen || pool.isActive(slotID: slotKey)
        let displayTitle = title?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
            ? title!
            : mode.displayTitle
        let showCardChrome = !fullscreen && chromeStyle == .card

        let content = VStack(alignment: .leading, spacing: 0) {
            if showCardChrome {
                headerBar(displayTitle: displayTitle)
                Rectangle()
                    .fill(palette.hairlineColor)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
            }

            ZStack {
                if didCrash {
                    crashFallbackView(displayTitle: displayTitle)
                } else if !isSlotActive {
                    evictedPlaceholderView(displayTitle: displayTitle, slotKey: slotKey)
                } else {
                    #if canImport(WebKit)
                    HardenedWebViewRepresentable(
                        fragment: fragment,
                        sourceURL: sourceURL,
                        palette: palette,
                        colorScheme: colorScheme,
                        mode: mode,
                        isFinal: isFinal,
                        fullscreen: fullscreen,
                        bridgeSecret: bridgeSecret,
                        reloadGeneration: reloadGeneration,
                        allowedFrameDomains: allowedFrameDomains,
                        mcpChannel: mcpChannel,
                        onHeightChange: { rawHeight in
                            let clamped = LiveHtmlSecurityPolicy.clampContentHeight(
                                rawHeight,
                                minHeight: minHeight,
                                maxHeight: maxHeight
                            )
                            if abs(clamped - measuredHeight) >= 1 {
                                measuredHeight = clamped
                                pool.recordHeight(clamped, for: slotKey)
                            }
                        },
                        onReady: {
                            isReady = true
                        },
                        onOpenExternalURL: onOpenExternalURL,
                        onMcpAppMessage: { msg in
                            if case .sizeChanged(let h) = msg {
                                let clamped = LiveHtmlSecurityPolicy.clampContentHeight(h, minHeight: minHeight, maxHeight: maxHeight)
                                if abs(clamped - measuredHeight) >= 1 {
                                    measuredHeight = clamped
                                    pool.recordHeight(clamped, for: slotKey)
                                }
                            } else if case .openLink(let url) = msg {
                                onOpenExternalURL?(url)
                            }
                            onMcpAppMessage?(msg)
                        },
                        onProcessTerminated: {
                            didCrash = true
                        }
                    )
                    // Recreate WKWebView + WKWebViewConfiguration whenever mode/sourceURL/reloadGeneration changes
                    // so construction-only rules (static SVG vs interactive vs asset URI vs MCP relay) always match.
                    .id("\(mode.rawValue):\(sourceURL?.absoluteString ?? "inline"):\(reloadGeneration)")
                    .opacity(isReady ? 1.0 : 0.0)
                    .animation(.easeOut(duration: 0.14), value: isReady)

                    if !isReady {
                        ProgressView()
                            .tint(palette.primary.color)
                    }
                    #else
                    Text("WebKit rendering is unavailable on this platform.")
                        .font(.system(size: 13, weight: .regular))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(14)
                    #endif
                }
            }
            .frame(maxWidth: .infinity)
            .frame(height: fullscreen ? nil : measuredHeight)
            .frame(maxHeight: fullscreen ? .infinity : nil)
        }

        Group {
            if showCardChrome {
                content.goatCardStyle(palette, radius: GoatTokens.Radius.card)
            } else {
                content
            }
        }
        .onAppear {
            if !fullscreen {
                pool.acquire(slotID: slotKey)
            }
        }
        .onChange(of: slotKey) { _, newSlot in
            if !fullscreen {
                isReady = false
                pool.acquire(slotID: newSlot)
                if let cached = pool.cachedHeight(for: newSlot) {
                    measuredHeight = LiveHtmlSecurityPolicy.clampContentHeight(cached, minHeight: minHeight, maxHeight: maxHeight)
                }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(displayTitle) sandboxed visual")
    }

    private func headerBar(displayTitle: String) -> some View {
        HStack(spacing: 8) {
            Text(displayTitle)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            Spacer(minLength: 8)
            if let onExpand {
                Button {
                    onExpand(LiveHtmlExpandPayload(title: displayTitle, mode: mode, fragment: fragment, sourceURL: sourceURL))
                } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Expand \(displayTitle) fullscreen")
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, 4)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }

    private func evictedPlaceholderView(displayTitle: String, slotKey: String) -> some View {
        Button {
            isReady = false
            pool.acquire(slotID: slotKey)
        } label: {
            VStack(spacing: 4) {
                Text(displayTitle)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text("Tap to restore visual")
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Restore \(displayTitle)")
    }

    private func crashFallbackView(displayTitle: String) -> some View {
        VStack(spacing: 8) {
            Text("Unable to render \(displayTitle)")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
            Button {
                didCrash = false
                isReady = false
                bridgeSecret = LiveHtmlSecurityPolicy.generateBridgeSecret()
                reloadGeneration += 1
            } label: {
                Text("Reload")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
            }
            .buttonStyle(.plain)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

// MARK: - Platform WKWebView Representable (iOS & macOS)

#if canImport(WebKit)
private final class WeakScriptMessageHandler: NSObject, WKScriptMessageHandler {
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
private final class LiveHtmlWebViewCoordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
    var mode: LiveHtmlRenderMode
    var sourceURL: URL?
    var bridgeSecret: String
    var allowedFrameDomains: [String]
    var mcpChannel: LiveHtmlMcpChannel?
    var onHeightChange: (CGFloat) -> Void
    var onReady: () -> Void
    var onOpenExternalURL: ((URL) -> Void)?
    var onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?
    var onProcessTerminated: () -> Void

    private var rulesInstalled: Bool = false
    private var rulesFailed: Bool = false
    private var pendingLoadAction: (() -> Void)?
    private var didStartInitialLoad: Bool = false
    private var didFinishNavigation: Bool = false
    private var pendingFragmentPatch: (fragment: String, isFinal: Bool)?
    private var pendingThemeUpdate: (palette: GoatColorPalette, colorScheme: ColorScheme)?
    private var latestPalette: GoatColorPalette = .light
    private var latestColorScheme: ColorScheme = .light
    private var lastLoadedMode: LiveHtmlRenderMode?
    private var lastLoadedSourceURL: URL?
    private var lastLoadedGeneration: Int = -1
    private var lastFragment: String = ""
    private var lastIsFinal: Bool = true
    private var lastThemeSignature: String = ""

    init(
        mode: LiveHtmlRenderMode,
        sourceURL: URL?,
        bridgeSecret: String,
        allowedFrameDomains: [String],
        mcpChannel: LiveHtmlMcpChannel?,
        onHeightChange: @escaping (CGFloat) -> Void,
        onReady: @escaping () -> Void,
        onOpenExternalURL: ((URL) -> Void)?,
        onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?,
        onProcessTerminated: @escaping () -> Void
    ) {
        self.mode = mode
        self.sourceURL = sourceURL
        self.bridgeSecret = bridgeSecret
        self.allowedFrameDomains = allowedFrameDomains
        self.mcpChannel = mcpChannel
        self.onHeightChange = onHeightChange
        self.onReady = onReady
        self.onOpenExternalURL = onOpenExternalURL
        self.onMcpAppMessage = onMcpAppMessage
        self.onProcessTerminated = onProcessTerminated
    }

    /// Compiles and installs `GoatWebViewSecurity.blockExternalNetworkRuleListJSON` BEFORE any load executes.
    /// Fails closed if the content rule store is unavailable or rule compilation fails.
    func installContentRulesIfNeeded(on controller: WKUserContentController) {
        guard !rulesInstalled, !rulesFailed else { return }
        guard let store = WKContentRuleListStore.default() else {
            rulesFailed = true
            pendingLoadAction = nil
            onProcessTerminated()
            return
        }
        store.compileContentRuleList(
            forIdentifier: GoatWebViewSecurity.ruleListIdentifier,
            encodedContentRuleList: GoatWebViewSecurity.blockExternalNetworkRuleListJSON
        ) { [weak self] ruleList, error in
            Task { @MainActor [weak self] in
                guard let self else { return }
                guard error == nil, let ruleList else {
                    self.rulesFailed = true
                    self.pendingLoadAction = nil
                    self.onProcessTerminated()
                    return
                }
                controller.add(ruleList)
                self.rulesInstalled = true
                self.flushPendingLoad()
            }
        }
    }

    func markContentRulesReadyWithoutNetworkBlock() {
        rulesInstalled = true
        flushPendingLoad()
    }

    /// Synchronizes content and theme without reloading `WKWebView` when only theme or streaming fragment changes.
    /// Queues updates that arrive before `webView(_:didFinish:)` so early updates are never dropped.
    func sync(
        webView: WKWebView,
        fragment: String,
        sourceURL: URL?,
        palette: GoatColorPalette,
        colorScheme: ColorScheme,
        mode: LiveHtmlRenderMode,
        isFinal: Bool,
        fullscreen: Bool,
        reloadGeneration: Int
    ) {
        guard !rulesFailed else { return }
        latestPalette = palette
        latestColorScheme = colorScheme

        let themeSignature = "\(colorScheme == .dark ? "dark" : "light"):\(palette.screen.hexString):\(palette.card.hexString):\(palette.foreground.hexString):\(palette.focus.hexString)"
        let needsFullLoad = !didStartInitialLoad
            || lastLoadedMode != mode
            || lastLoadedSourceURL != sourceURL
            || lastLoadedGeneration != reloadGeneration

        if needsFullLoad {
            didFinishNavigation = false
            pendingFragmentPatch = nil
            pendingThemeUpdate = nil

            let capturedFragment = fragment
            let capturedSourceURL = sourceURL
            let capturedMode = mode
            let capturedIsFinal = isFinal
            let capturedPalette = palette
            let capturedScheme = colorScheme
            let capturedSecret = bridgeSecret
            let capturedFullscreen = fullscreen
            let capturedGeneration = reloadGeneration
            let capturedThemeSig = themeSignature

            let loadBlock: () -> Void = { [weak self, weak webView] in
                guard let self, let webView, !self.rulesFailed else { return }
                self.didStartInitialLoad = true
                self.lastLoadedMode = capturedMode
                self.lastLoadedSourceURL = capturedSourceURL
                self.lastLoadedGeneration = capturedGeneration
                self.lastFragment = capturedFragment
                self.lastIsFinal = capturedIsFinal
                self.lastThemeSignature = capturedThemeSig

                if (capturedMode == .htmlRender || capturedMode == .mcpApp),
                   let uri = capturedSourceURL {
                    guard LiveHtmlSecurityPolicy.isValidAssetSourceURL(uri) else {
                        self.onProcessTerminated()
                        return
                    }
                    webView.load(URLRequest(url: uri))
                } else {
                    // Load inert bootstrap shell first and funnel all content (initial + streaming + finalization)
                    // through the single DOM-reconciling patch path on `didFinish` so non-final frames never run
                    // scripts prematurely and finalized frames execute scripts strictly once while preserving DOM state.
                    self.pendingFragmentPatch = (capturedFragment, capturedIsFinal)
                    let shellDoc = LiveHtmlDocumentBuilder.buildDocument(
                        fragment: "",
                        mode: capturedMode,
                        palette: capturedPalette,
                        colorScheme: capturedScheme,
                        bridgeSecret: capturedSecret,
                        fullscreen: capturedFullscreen,
                        isFinal: false
                    )
                    webView.loadHTMLString(shellDoc, baseURL: URL(string: "about:blank"))
                }
            }

            if rulesInstalled {
                loadBlock()
            } else {
                pendingLoadAction = loadBlock
            }
            return
        }

        // Reload-free streaming fragment patch (queued if navigation is still in-flight).
        if (lastFragment != fragment || lastIsFinal != isFinal), sourceURL == nil {
            lastFragment = fragment
            lastIsFinal = isFinal
            if didFinishNavigation {
                let patchScript = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
                    fragment: fragment,
                    mode: mode,
                    isFinal: isFinal
                )
                webView.evaluateJavaScript(patchScript, in: nil, in: .defaultClient)
            } else {
                pendingFragmentPatch = (fragment, isFinal)
            }
        }

        // Reload-free Light/Dark theme synchronization (queued if navigation is still in-flight).
        if lastThemeSignature != themeSignature {
            lastThemeSignature = themeSignature
            if didFinishNavigation {
                let themeScript = LiveHtmlDocumentBuilder.buildThemeUpdateScript(palette: palette, colorScheme: colorScheme)
                webView.evaluateJavaScript(themeScript, in: nil, in: .defaultClient)
            } else {
                pendingThemeUpdate = (palette, colorScheme)
            }
        }
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        didFinishNavigation = true

        // Always sync initial theme into asset-backed `html.render` / `mcp-app` documents on load finish.
        if sourceURL != nil {
            let themeScript = LiveHtmlDocumentBuilder.buildThemeUpdateScript(
                palette: latestPalette,
                colorScheme: latestColorScheme
            )
            webView.evaluateJavaScript(themeScript, in: nil, in: .defaultClient)
            pendingThemeUpdate = nil
        }

        if let queuedPatch = pendingFragmentPatch, sourceURL == nil {
            pendingFragmentPatch = nil
            let patchScript = LiveHtmlDocumentBuilder.buildFragmentPatchScript(
                fragment: queuedPatch.fragment,
                mode: mode,
                isFinal: queuedPatch.isFinal
            )
            webView.evaluateJavaScript(patchScript, in: nil, in: .defaultClient)
        }

        if let queuedTheme = pendingThemeUpdate {
            pendingThemeUpdate = nil
            let themeScript = LiveHtmlDocumentBuilder.buildThemeUpdateScript(
                palette: queuedTheme.palette,
                colorScheme: queuedTheme.colorScheme
            )
            webView.evaluateJavaScript(themeScript, in: nil, in: .defaultClient)
        }
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: any Error) {
        handleNavigationFailure(error)
    }

    func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: any Error) {
        handleNavigationFailure(error)
    }

    private func handleNavigationFailure(_ error: any Error) {
        let nsError = error as NSError
        if nsError.domain == NSURLErrorDomain && nsError.code == NSURLErrorCancelled {
            return
        }
        onProcessTerminated()
    }

    private func flushPendingLoad() {
        guard let action = pendingLoadAction else { return }
        pendingLoadAction = nil
        action()
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) {
        guard let body = message.body as? [String: Any],
              let secret = body["secret"] as? String,
              LiveHtmlSecurityPolicy.constantTimeEqual(secret, bridgeSecret) else {
            return
        }

        switch message.name {
        case LiveHtmlSecurityPolicy.heightHandlerName:
            if let heightNumber = body["height"] as? NSNumber {
                onHeightChange(CGFloat(heightNumber.doubleValue))
            }
        case LiveHtmlSecurityPolicy.readyHandlerName:
            if (body["ready"] as? Bool) == true {
                onReady()
            }
        case LiveHtmlSecurityPolicy.openLinkHandlerName:
            if let href = body["href"] as? String,
               let url = URL(string: href),
               LiveHtmlSecurityPolicy.isSafeExternalHttpsURL(url) {
                onOpenExternalURL?(url)
            }
        case LiveHtmlSecurityPolicy.mcpAppHandlerName:
            if let payload = body["message"] as? [String: Any],
               let parsed = LiveHtmlSecurityPolicy.parseMcpAppMessage(payload) {
                onMcpAppMessage?(parsed)
            }
        default:
            break
        }
    }

    func webView(
        _ webView: WKWebView,
        decidePolicyFor navigationAction: WKNavigationAction,
        decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
    ) {
        let isMainFrame = navigationAction.targetFrame?.isMainFrame ?? true
        let isUserLink = navigationAction.navigationType == .linkActivated
        let decision = LiveHtmlSecurityPolicy.navigationDecision(
            for: navigationAction.request.url,
            isMainFrame: isMainFrame,
            isUserLinkActivated: isUserLink,
            mode: mode,
            sourceURL: sourceURL,
            allowedFrameDomains: allowedFrameDomains
        )
        switch decision {
        case .allow:
            decisionHandler(.allow)
        case .openExternal(let url):
            onOpenExternalURL?(url)
            decisionHandler(.cancel)
        case .block:
            decisionHandler(.cancel)
        }
    }

    func webView(
        _ webView: WKWebView,
        createWebViewWith configuration: WKWebViewConfiguration,
        for navigationAction: WKNavigationAction,
        windowFeatures: WKWindowFeatures
    ) -> WKWebView? {
        if navigationAction.navigationType == .linkActivated,
           let url = navigationAction.request.url,
           LiveHtmlSecurityPolicy.isSafeExternalHttpsURL(url) {
            onOpenExternalURL?(url)
        }
        return nil
    }

    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
        onProcessTerminated()
    }
}

@MainActor
private func makeHardenedConfiguration(
    coordinator: LiveHtmlWebViewCoordinator,
    bridgeSecret: String,
    mode: LiveHtmlRenderMode,
    sourceURL: URL?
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
private func cleanupHardenedWebView(_ webView: WKWebView, coordinator: LiveHtmlWebViewCoordinator) {
    coordinator.mcpChannel?.attach(nil)
    let controller = webView.configuration.userContentController
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.heightHandlerName, contentWorld: .defaultClient)
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.readyHandlerName, contentWorld: .defaultClient)
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.openLinkHandlerName, contentWorld: .defaultClient)
    controller.removeScriptMessageHandler(forName: LiveHtmlSecurityPolicy.mcpAppHandlerName, contentWorld: .defaultClient)
    controller.removeAllUserScripts()
    webView.navigationDelegate = nil
    webView.uiDelegate = nil
    webView.stopLoading()
}

#if canImport(UIKit)
private struct HardenedWebViewRepresentable: UIViewRepresentable {
    let fragment: String
    let sourceURL: URL?
    let palette: GoatColorPalette
    let colorScheme: ColorScheme
    let mode: LiveHtmlRenderMode
    let isFinal: Bool
    let fullscreen: Bool
    let bridgeSecret: String
    let reloadGeneration: Int
    let allowedFrameDomains: [String]
    let mcpChannel: LiveHtmlMcpChannel?
    let onHeightChange: (CGFloat) -> Void
    let onReady: () -> Void
    let onOpenExternalURL: ((URL) -> Void)?
    let onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?
    let onProcessTerminated: () -> Void

    func makeCoordinator() -> LiveHtmlWebViewCoordinator {
        LiveHtmlWebViewCoordinator(
            mode: mode,
            sourceURL: sourceURL,
            bridgeSecret: bridgeSecret,
            allowedFrameDomains: allowedFrameDomains,
            mcpChannel: mcpChannel,
            onHeightChange: onHeightChange,
            onReady: onReady,
            onOpenExternalURL: onOpenExternalURL,
            onMcpAppMessage: onMcpAppMessage,
            onProcessTerminated: onProcessTerminated
        )
    }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = makeHardenedConfiguration(
            coordinator: context.coordinator,
            bridgeSecret: bridgeSecret,
            mode: mode,
            sourceURL: sourceURL
        )
        configuration.allowsInlineMediaPlayback = true

        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = context.coordinator
        webView.uiDelegate = context.coordinator
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.backgroundColor = .clear
        webView.scrollView.bounces = fullscreen
        webView.allowsBackForwardNavigationGestures = false
        mcpChannel?.attach { [weak webView] script in
            webView?.evaluateJavaScript(script, in: nil, in: .page)
        }
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.mode = mode
        coordinator.sourceURL = sourceURL
        coordinator.bridgeSecret = bridgeSecret
        coordinator.allowedFrameDomains = allowedFrameDomains
        coordinator.mcpChannel = mcpChannel
        coordinator.onHeightChange = onHeightChange
        coordinator.onReady = onReady
        coordinator.onOpenExternalURL = onOpenExternalURL
        coordinator.onMcpAppMessage = onMcpAppMessage
        coordinator.onProcessTerminated = onProcessTerminated

        coordinator.sync(
            webView: webView,
            fragment: fragment,
            sourceURL: sourceURL,
            palette: palette,
            colorScheme: colorScheme,
            mode: mode,
            isFinal: isFinal,
            fullscreen: fullscreen,
            reloadGeneration: reloadGeneration
        )
    }

    static func dismantleUIView(_ webView: WKWebView, coordinator: LiveHtmlWebViewCoordinator) {
        cleanupHardenedWebView(webView, coordinator: coordinator)
    }
}
#elseif canImport(AppKit)
private struct HardenedWebViewRepresentable: NSViewRepresentable {
    let fragment: String
    let sourceURL: URL?
    let palette: GoatColorPalette
    let colorScheme: ColorScheme
    let mode: LiveHtmlRenderMode
    let isFinal: Bool
    let fullscreen: Bool
    let bridgeSecret: String
    let reloadGeneration: Int
    let allowedFrameDomains: [String]
    let mcpChannel: LiveHtmlMcpChannel?
    let onHeightChange: (CGFloat) -> Void
    let onReady: () -> Void
    let onOpenExternalURL: ((URL) -> Void)?
    let onMcpAppMessage: ((McpAppBridgeMessage) -> Void)?
    let onProcessTerminated: () -> Void

    func makeCoordinator() -> LiveHtmlWebViewCoordinator {
        LiveHtmlWebViewCoordinator(
            mode: mode,
            sourceURL: sourceURL,
            bridgeSecret: bridgeSecret,
            allowedFrameDomains: allowedFrameDomains,
            mcpChannel: mcpChannel,
            onHeightChange: onHeightChange,
            onReady: onReady,
            onOpenExternalURL: onOpenExternalURL,
            onMcpAppMessage: onMcpAppMessage,
            onProcessTerminated: onProcessTerminated
        )
    }

    func makeNSView(context: Context) -> WKWebView {
        let configuration = makeHardenedConfiguration(
            coordinator: context.coordinator,
            bridgeSecret: bridgeSecret,
            mode: mode,
            sourceURL: sourceURL
        )

        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.navigationDelegate = context.coordinator
        webView.uiDelegate = context.coordinator
        webView.setValue(false, forKey: "drawsBackground")
        mcpChannel?.attach { [weak webView] script in
            webView?.evaluateJavaScript(script, in: nil, in: .page)
        }
        return webView
    }

    func updateNSView(_ webView: WKWebView, context: Context) {
        let coordinator = context.coordinator
        coordinator.mode = mode
        coordinator.sourceURL = sourceURL
        coordinator.bridgeSecret = bridgeSecret
        coordinator.allowedFrameDomains = allowedFrameDomains
        coordinator.mcpChannel = mcpChannel
        coordinator.onHeightChange = onHeightChange
        coordinator.onReady = onReady
        coordinator.onOpenExternalURL = onOpenExternalURL
        coordinator.onMcpAppMessage = onMcpAppMessage
        coordinator.onProcessTerminated = onProcessTerminated

        coordinator.sync(
            webView: webView,
            fragment: fragment,
            sourceURL: sourceURL,
            palette: palette,
            colorScheme: colorScheme,
            mode: mode,
            isFinal: isFinal,
            fullscreen: fullscreen,
            reloadGeneration: reloadGeneration
        )
    }

    static func dismantleNSView(_ webView: WKWebView, coordinator: LiveHtmlWebViewCoordinator) {
        cleanupHardenedWebView(webView, coordinator: coordinator)
    }
}
#endif
#endif
