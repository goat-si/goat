import Foundation

public enum PenBuildChannel: String, Sendable, Equatable {
    case dev
    case release
}

public struct PenChannelMismatch: Sendable, Equatable {
    public let expectedChannel: PenBuildChannel
    public let scannedChannel: PenBuildChannel
    public let scannedScheme: String
}

public enum UnrecognizedPairingReason: String, Sendable, Equatable {
    /// A `goat2-approve:` QR or an external approval deep link. Lane 12C's classifier decides what it is;
    /// pairing never extracts a link from it (RN qrApproval.ts:681-704 runs before every other step).
    case approvalQR
    case notGoatQR
    case missingPenParam
    case nonPairingURL
}

/// A scanned or pasted pairing string (RN pairingClipboard.ts:21-47). Approval QRs are classified by
/// lane 12C's classifier before this runs; this type never represents them.
public enum ClassifiedPairingInput: Sendable, Equatable {
    case empty
    case penLink(payload: String, scheme: String, channelMismatch: PenChannelMismatch?)
    case hubLink(pairingURL: String, host: String, code: String)
    case sasCode(String)
    case unrecognized(UnrecognizedPairingReason)
}

/// Port of RN `classifyPairingInput` steps 1-5 (pairingClipboard.ts:162-265) and
/// `isPenPairingQrPayload` (penRelays.ts:14-20). Step 0 (approval QRs) is lane 12C's classifier.
public enum PairingInputClassifier {
    /// PAIR_LINK_SCHEMES + LEGACY_PAIR_LINK_SCHEMES (packages/pen-protocol/src/client/pairing.ts:14-24).
    public static let penSchemes: Set<String> = ["goat2", "goat2-dev", "goat2-preview", "goat", "goat-dev", "goat-preview"]
    /// App schemes whose `pair` URL wraps a GOAT 1 pairing URL (pairingClipboard.ts:51-59).
    static let hubWrapperSchemes: Set<String> = [
        "goat2", "goat2-dev", "goat2-preview", "goat", "goat-dev", "goat-preview", "t3code", "t3code-dev", "t3code-preview",
    ]
    static let pairingURLParam = "pairingUrl"

    private static let quoteOpen = "\"'“”‘’<(\\["
    private static let quoteClose = "\"'“”‘’>)\\],.;!"
    private static let bareSas = "^[0-9]{3} ?[0-9]{3}$"
    private static var bareWrappedPen: String { "^[\(quoteOpen)\\s]*([a-z0-9-]+)://pair\\?pen=([A-Za-z0-9_\\r\\n-]+)[\(quoteClose)\\s]*$" }
    private static let embeddedPen = "\\b([a-z0-9-]+)://pair\\?pen=([A-Za-z0-9_-]+)"
    private static let embeddedAppHub = "\\b([a-z0-9-]+)://pair\\?[^\\s\"'“”‘’<>)\\]]+"
    private static let embeddedHTTP = "\\bhttps?://[^\\s\"'“”‘’<>)\\]]+"

    public static func isPenPairingQrPayload(_ input: String) -> Bool {
        let trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let groups = Regex.match("^([a-z0-9-]+)://pair\\?pen=[A-Za-z0-9_-]+$", trimmed, caseInsensitive: false),
              let scheme = groups.first ?? nil else { return false }
        return penSchemes.contains(scheme)
    }

    /// RN `isBlockedExternalApprovalDeepLink` shape (qrApproval.ts:42-43,363-377): any `goat2-approve:` URI or a
    /// `goat2*://approve|mesh-join|web-login` deep link. Shape only; the payload is lane 12C's to parse.
    public static func isApprovalShaped(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.lowercased().hasPrefix("goat2-approve:") { return true }
        return Regex.match("^goat2[a-z0-9+.-]*://+(?:[^/?#]*/--/)?(?:approve|mesh-join|web-login)", trimmed, caseInsensitive: true) != nil
    }

    public static func penChannel(forScheme scheme: String) -> PenBuildChannel? {
        let normalized = scheme.lowercased()
        guard penSchemes.contains(normalized) else { return nil }
        return normalized == "goat2-dev" || normalized == "goat-dev" ? .dev : .release
    }

    /// The scheme a bare Pen payload is rebuilt with: the development app's for the dev channel, else production's
    /// (RN `penPairingLink.ts:29`, `MOBILE_APP_IDENTITY` in `mobileAppIdentity.ts:21-37`). It names the Pen channel
    /// the payload is checked against, so it is one of `penSchemes` whatever URL scheme this build registers.
    public static func canonicalScheme(for channel: PenBuildChannel?) -> String {
        channel == .dev ? "goat2-dev" : "goat2"
    }

    /// A native build registers its own URL scheme (`goat2-native`, `goat2-native-dev`; `GOAT_URL_SCHEME` in
    /// `Configs/*.xcconfig`), which is not a Pen scheme. A pair link on that scheme scanned, pasted or typed in the app
    /// is the same invite the OS would deliver, so its `pen` value is rewritten onto the Pen channel scheme, as the OS
    /// link is (`incomingPenPayload`, RN `penPairingLink.ts:18-34`). Only a whole link on this build's scheme is
    /// rewritten (optionally quoted or line-broken, as a bare Pen link may be); text or another URL that contains one,
    /// another build's scheme and Pen schemes pass through unchanged.
    public static func rewritingAppScheme(_ raw: String, appScheme: String?, currentChannel: PenBuildChannel?) -> String {
        guard let scheme = appScheme?.lowercased(), !scheme.isEmpty, !penSchemes.contains(scheme) else { return raw }
        let whole = "^([\(quoteOpen)\\s]*)" + NSRegularExpression.escapedPattern(for: scheme)
            + "(://pair\\?pen=[A-Za-z0-9_\\r\\n-]+[\(quoteClose)\\s]*)$"
        return raw.replacingOccurrences(
            of: whole, with: "$1" + canonicalScheme(for: currentChannel) + "$2", options: [.regularExpression, .caseInsensitive]
        )
    }

    public static func classify(_ raw: String, currentChannel: PenBuildChannel?) -> ClassifiedPairingInput {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return .empty }

        // 0. Approval QR shapes never reach Pen or hub extraction.
        if isApprovalShaped(trimmed) { return .unrecognized(.approvalQR) }

        // 1. Bare 6-digit verification code.
        if Regex.match(bareSas, trimmed, caseInsensitive: false) != nil {
            return .sasCode(trimmed.replacingOccurrences(of: " ", with: ""))
        }

        // 2. Bare Pen link, optionally quoted or line-broken.
        if let groups = Regex.match(bareWrappedPen, trimmed, caseInsensitive: true),
           let scheme = groups[0], let token = groups[1] {
            let compact = token.replacingOccurrences(of: "\r", with: "").replacingOccurrences(of: "\n", with: "")
            if let pen = penLink(scheme: scheme, token: compact, currentChannel: currentChannel) { return pen }
        }

        // 3. Pen link inside copied prose; another scheme never falls through to a hub dial.
        if let groups = Regex.match(embeddedPen, trimmed, caseInsensitive: true),
           let scheme = groups[0], let token = groups[1] {
            return penLink(scheme: scheme, token: token, currentChannel: currentChannel) ?? .unrecognized(.notGoatQR)
        }

        // 4. GOAT 1 hub pairing link, direct or embedded.
        if let hub = hubLink(trimmed) { return hub }
        if let embedded = Regex.matchedText(embeddedAppHub, trimmed), let hub = hubLink(embedded) { return hub }
        if let embedded = Regex.matchedText(embeddedHTTP, trimmed) {
            return hubLink(embedded) ?? .unrecognized(.nonPairingURL)
        }

        // 5. A GOAT pair link with no pen or pairingUrl, or another web link.
        if let url = PairingAddress.components(stripOuterDelimiters(trimmed)), let scheme = url.scheme?.lowercased() {
            if (penSchemes.contains(scheme) || hubWrapperSchemes.contains(scheme)) && url.host?.lowercased() == "pair" {
                return .unrecognized(.missingPenParam)
            }
            if scheme == "http" || scheme == "https" {
                return .unrecognized(.nonPairingURL)
            }
        }
        return .unrecognized(.notGoatQR)
    }

    /// A whole \`<this build's scheme>://pair\` link without a \`pen\` value: RN says such a \`goat2://pair\` link is incomplete
    /// (step 5 below, \`pairingErrorCopy.ts:41-44\`), so this build's own scheme gets the same answer. Another build's
    /// scheme and Pen schemes are not covered here.
    public static func isAppSchemePairLinkWithoutPen(_ raw: String, appScheme: String?) -> Bool {
        guard let scheme = appScheme?.lowercased(), !scheme.isEmpty, !penSchemes.contains(scheme),
              let url = PairingAddress.components(stripOuterDelimiters(raw)),
              url.scheme?.lowercased() == scheme, url.host?.lowercased() == "pair" else { return false }
        let pen = url.queryItems?.first { $0.name.lowercased() == "pen" }?.value ?? ""
        return pen.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    static func stripOuterDelimiters(_ raw: String) -> String {
        var text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let leading = Set("\"'“”‘’<([")
        let trailing = Set("\"'“”‘’>)],.;!")
        while let first = text.first, leading.contains(first) { text.removeFirst() }
        while let last = text.last, trailing.contains(last) { text.removeLast() }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func penLink(scheme rawScheme: String, token: String, currentChannel: PenBuildChannel?) -> ClassifiedPairingInput? {
        let scheme = rawScheme.lowercased()
        let payload = "\(scheme)://pair?pen=\(token)"
        guard isPenPairingQrPayload(payload) else { return nil }
        var mismatch: PenChannelMismatch?
        if let currentChannel, let scanned = penChannel(forScheme: scheme), scanned != currentChannel {
            mismatch = PenChannelMismatch(expectedChannel: currentChannel, scannedChannel: scanned, scannedScheme: scheme)
        }
        return .penLink(payload: payload, scheme: scheme, channelMismatch: mismatch)
    }

    /// RN `tryClassifyHubUrl` (pairingClipboard.ts:89-133).
    static func hubLink(_ candidate: String) -> ClassifiedPairingInput? {
        let cleaned = stripOuterDelimiters(candidate)
        guard !cleaned.isEmpty, let url = PairingAddress.components(cleaned), let scheme = url.scheme?.lowercased() else { return nil }
        if hubWrapperSchemes.contains(scheme) {
            let wrapped = PairingAddress.formValue(pairingURLParam, in: url.percentEncodedQuery)?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return wrapped.isEmpty ? nil : hubLink(wrapped)
        }
        guard scheme == "http" || scheme == "https" else { return nil }
        let parsed = PairingAddress.parse(cleaned)
        guard !parsed.host.isEmpty, !parsed.code.isEmpty else { return nil }
        return .hubLink(pairingURL: cleaned, host: parsed.host, code: parsed.code)
    }
}

/// GOAT 1 hub address and code helpers (RN features/connection/pairing.ts:46-97, shared/remote.ts:144-185).
public enum PairingAddress {
    /// A GOAT 2 computer pairs by QR or link; Address + Code is GOAT 1 only (pairing.ts:46-50).
    public static func looksLikeGoat2Pairing(host: String, code: String) -> Bool {
        if Regex.match("^[0-9]{3} ?[0-9]{3}$", code.trimmingCharacters(in: .whitespacesAndNewlines), caseInsensitive: false) != nil {
            return true
        }
        let head = host.trimmingCharacters(in: .whitespacesAndNewlines).split(whereSeparator: { $0 == "?" || $0 == "#" }).first.map(String.init) ?? ""
        let port = Regex.match(":([0-9]+)/?$", head, caseInsensitive: false)?.first ?? nil
        return port == "47021" || port == "47022"
    }

    /// The code always goes to the address shown: any query is dropped (pairing.ts:52-67).
    public static func build(host: String, code: String) -> String {
        let h = host.trimmingCharacters(in: .whitespacesAndNewlines)
        let c = code.trimmingCharacters(in: .whitespacesAndNewlines)
        if h.isEmpty { return "" }
        if c.isEmpty { return h }
        let withScheme = h.contains("://") ? h : "\(isIPLiteral(h) ? "http" : "https")://\(h)"
        guard var url = components(withScheme), url.host != nil else { return "\(h)#token=\(c)" }
        url.query = nil
        dropDefaultPort(&url)
        if url.path.isEmpty { url.path = "/" }
        url.percentEncodedFragment = "token=\(formEncode(c))"
        return url.string ?? "\(h)#token=\(c)"
    }

    /// Host and code of a pairing URL; a hosted request (`?host=…#token=…`) names its hub in `host`.
    public static func parse(_ raw: String) -> (host: String, code: String) {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return ("", "") }
        guard let url = components(trimmed), url.scheme != nil else { return (trimmed, "") }
        let hashToken = formValue("token", in: url.percentEncodedFragment)?.trimmingCharacters(in: .whitespaces) ?? ""
        let queryToken = formValue("token", in: url.percentEncodedQuery)?.trimmingCharacters(in: .whitespaces) ?? ""
        let hostedHost = formValue("host", in: url.percentEncodedQuery)?.trimmingCharacters(in: .whitespaces) ?? ""
        let token = hashToken.isEmpty ? queryToken : hashToken
        if !hostedHost.isEmpty && !token.isEmpty {
            return (hostedHost.hasSuffix("/") ? String(hostedHost.dropLast()) : hostedHost, token)
        }
        var origin = url
        origin.query = nil
        origin.fragment = nil
        origin.path = ""
        dropDefaultPort(&origin)
        let host = origin.string ?? trimmed
        return (host.hasSuffix("/") ? String(host.dropLast()) : host, token)
    }

    /// Parses like WHATWG `new URL`: an absolute URL with a scheme, else nil.
    static func components(_ raw: String) -> URLComponents? {
        guard Regex.match("^[A-Za-z][A-Za-z0-9+.-]*:", raw, caseInsensitive: false) != nil else { return nil }
        return URLComponents(string: raw)
    }

    /// First value of `name` in an application/x-www-form-urlencoded string, as `URLSearchParams.get` reads it
    /// (`+` is a space).
    static func formValue(_ name: String, in encoded: String?) -> String? {
        guard let encoded, !encoded.isEmpty else { return nil }
        for pair in encoded.split(separator: "&", omittingEmptySubsequences: true) {
            let parts = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
            let decode: (Substring) -> String = { part in
                String(part).replacingOccurrences(of: "+", with: " ").removingPercentEncoding ?? String(part)
            }
            if decode(parts[0]) == name { return parts.count > 1 ? decode(parts[1]) : "" }
        }
        return nil
    }

    /// WHATWG URL serialization omits the scheme's default port.
    static func dropDefaultPort(_ url: inout URLComponents) {
        switch (url.scheme?.lowercased(), url.port) {
        case ("https", 443), ("http", 80): url.port = nil
        default: break
        }
    }

    static func isIPLiteral(_ host: String) -> Bool {
        guard let parsed = URLComponents(string: "http://\(host)"), let hostname = parsed.host else { return false }
        let bare = hostname.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if bare.contains(":") { return true }
        let octets = bare.split(separator: ".", omittingEmptySubsequences: false)
        return octets.count == 4 && octets.allSatisfy { octet in
            (1...3).contains(octet.count) && octet.allSatisfy(\.isASCII) && octet.allSatisfy(\.isNumber) && (Int(octet) ?? 256) <= 255
        }
    }

    /// application/x-www-form-urlencoded, as `URLSearchParams.toString()` writes it.
    static func formEncode(_ value: String) -> String {
        let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789*-._ ")
        let encoded = value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
        return encoded.replacingOccurrences(of: " ", with: "+")
    }
}

/// Small NSRegularExpression helpers for the ported RN patterns.
enum Regex {
    /// Capture groups of the first match (empty array when the pattern has no groups), or nil when no match.
    static func match(_ pattern: String, _ text: String, caseInsensitive: Bool) -> [String?]? {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: caseInsensitive ? [.caseInsensitive] : []) else { return nil }
        let range = NSRange(text.startIndex..., in: text)
        guard let result = regex.firstMatch(in: text, range: range) else { return nil }
        return (0..<max(0, result.numberOfRanges - 1)).map { index in
            Range(result.range(at: index + 1), in: text).map { String(text[$0]) }
        }
    }

    static func matchedText(_ pattern: String, _ text: String) -> String? {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: [.caseInsensitive]),
              let result = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
              let range = Range(result.range, in: text) else { return nil }
        return String(text[range])
    }
}
