import Foundation

/// The outer document owns the only frame and the isolated relay accepts messages from that frame alone.
enum ThreadMcpAppDocument {
    static func allowAttribute(_ permissions: GoatMcpAppPermissions?) -> String {
        guard let permissions else { return "" }
        var allowed: [String] = []
        if permissions.camera { allowed.append("camera") }
        if permissions.microphone { allowed.append("microphone") }
        if permissions.clipboardWrite { allowed.append("clipboard-write") }
        return allowed.joined(separator: "; ")
    }
    static func frameURL(_ asset: URL, dark: Bool) -> URL {
        guard let scheme = asset.scheme?.lowercased(), scheme == "http" || scheme == "https" else { return asset }
        let pieces = asset.absoluteString.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false)
        let prefix = String(pieces[0])
        let separator = prefix.contains("?") ? "&" : "?"
        let fragment = pieces.count == 2 ? "#\(pieces[1])" : ""
        return URL(string: "\(prefix)\(separator)goat-color-scheme=\(dark ? "dark" : "light")\(fragment)") ?? asset
    }
    /// The outer blank document or the exact minted asset, fragments aside; the asset itself must be safe to load
    /// (RN `shouldAllowMcpAppNavigation` and `parseHttpUrl`, `McpAppWebView.tsx:85-98,120-144`).
    static func allowsNavigation(_ url: URL, asset: URL, allowsInlineDocument: Bool = false) -> Bool {
        if withoutFragment(url) == "about:blank" { return true }
        guard acceptsAsset(asset, allowsInlineDocument: allowsInlineDocument) else { return false }
        return withoutFragment(url) == withoutFragment(asset)
    }

    /// A minted app URL: http(s) with a host and no credentials or control characters. Only the demo client may hand over an
    /// inline `data:text/html;base64,` document.
    static func acceptsAsset(_ asset: URL, allowsInlineDocument: Bool) -> Bool {
        let raw = asset.absoluteString
        if allowsInlineDocument, raw.hasPrefix("data:text/html;base64,") { return true }
        guard !raw.isEmpty, !raw.unicodeScalars.contains(where: { $0.value <= 0x1f || $0.value == 0x7f }),
              let parts = URLComponents(url: asset, resolvingAgainstBaseURL: false),
              let scheme = parts.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = parts.host, !host.isEmpty, parts.user == nil, parts.password == nil else { return false }
        return true
    }

    private static func withoutFragment(_ url: URL) -> String {
        String(url.absoluteString.split(separator: "#", maxSplits: 1, omittingEmptySubsequences: false).first ?? "")
    }

    /// A real JavaScript boolean `true` (WebKit bridges booleans and numbers to the same NSNumber).
    static func isTrue(_ value: Any?) -> Bool {
        guard let number = value as? NSNumber, CFGetTypeID(number) == CFBooleanGetTypeID() else { return false }
        return number.boolValue
    }

    /// This document's generation, as a JavaScript number (never a boolean).
    static func isGeneration(_ value: Any?, _ generation: Int) -> Bool {
        guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else { return false }
        return number.doubleValue == Double(generation)
    }

    /// The relay's secret, compared in constant time.
    static func hasSecret(_ value: Any?, _ secret: String) -> Bool {
        guard let sent = value as? String else { return false }
        return LiveHtmlSecurityPolicy.constantTimeEqual(sent, secret)
    }

    /// The app's message as the relay sent it: JSON text within the host's limit, passed on as its UTF-8 bytes without being
    /// decoded and encoded again on the main actor (independent review P1-5).
    static func accept(_ envelope: [String: Any], secret: String, generation: Int) -> Data? {
        guard hasSecret(envelope["secret"], secret), isGeneration(envelope["generation"], generation), isTrue(envelope["source"]),
              let json = envelope["json"] as? String,
              json.utf8.count <= ThreadMcpAppHost.maxMessageBytes else { return nil }
        return Data(json.utf8)
    }

    private static func jsonString(_ value: String) -> String {
        let data = try! JSONSerialization.data(withJSONObject: [value])
        let encoded = String(decoding: data, as: UTF8.self)
        return String(encoded.dropFirst().dropLast()).replacingOccurrences(of: "<", with: "\\u003c")
    }

    static func html(permissions: GoatMcpAppPermissions? = nil) -> String {
        let allow = allowAttribute(permissions)
        return """
        <!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1">
        <style>html,body{margin:0;width:100%;height:100%;overflow:hidden}iframe{border:0;width:100%;height:100%}</style></head>
        <body><iframe id="app" sandbox="allow-scripts allow-forms" allow="\(allow)"></iframe></body></html>
        """
    }

    static func relay(secret: String, generation: Int, asset: URL) -> String {
        let secretValue = jsonString(secret)
        let source = jsonString(asset.absoluteString)
        return """
        (() => {
          const secret = \(secretValue), generation = \(generation), limit = \(ThreadMcpAppHost.maxMessageBytes);
          const maxId = \(ThreadMcpAppHost.maxRequestIDLength);
          const relay = body => window.webkit.messageHandlers.mcpRelay.postMessage(Object.assign({secret,generation,source:true}, body));
          // A request's id goes back only when it is short; a missing or oversized one is answered as null, never echoed.
          const isRequest = data => !!(data && typeof data === 'object' && typeof data.method === 'string' && 'id' in data);
          const requestId = data => (typeof data.id === 'string' && data.id.length <= maxId) ||
            (typeof data.id === 'number' && isFinite(data.id)) ? data.id : null;
          let loads = 0, live = true;
          const frame = document.getElementById('app');
          if (!frame) return;
          frame.addEventListener('load', () => {
            if (!live) return;
            if (++loads === 1) { relay({loaded:true}); return; }
            live = false;
            relay({navigated:true});
          });
          window.addEventListener('message', event => {
            if (!live || event.source !== frame.contentWindow) return;
            const active = !!(navigator.userActivation && navigator.userActivation.isActive && document.activeElement === frame);
            let json;
            try { json = JSON.stringify(event.data); } catch (_) { json = undefined; }
            const request = isRequest(event.data);
            if (typeof json !== 'string') { if (request) relay({rejected:'not-json', id: requestId(event.data)}); return; }
            // Over the host's limit the message never leaves the page; only its id goes back for the error reply.
            if (json.length > limit / 3 && new TextEncoder().encode(json).byteLength > limit) {
              if (request) relay({rejected:'too-large', id: requestId(event.data)});
              return;
            }
            relay({active, json});
          });
          window.__goatMcpPost = message => { if (live && frame.contentWindow) frame.contentWindow.postMessage(message, '*'); };
          frame.src = \(source);
        })();
        """
    }
}
