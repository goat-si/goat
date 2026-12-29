import Foundation

/// Decoded Pen v1/v2 binary pairing QR matching `packages/pen-protocol/src/client/pairing.ts`.
public struct ParsedPenQrPayload: Sendable, Equatable, Hashable {
    public let version: Int
    public let nodeID: String
    public let serverNoisePubB64: String
    public let secretB64: String
    public let expiresAtUnixSeconds: UInt32
    public let relays: [String]
    public let direct: [String]

    public init(
        version: Int,
        nodeID: String,
        serverNoisePubB64: String,
        secretB64: String,
        expiresAtUnixSeconds: UInt32,
        relays: [String],
        direct: [String]
    ) {
        self.version = version
        self.nodeID = nodeID
        self.serverNoisePubB64 = serverNoisePubB64
        self.secretB64 = secretB64
        self.expiresAtUnixSeconds = expiresAtUnixSeconds
        self.relays = relays
        self.direct = direct
    }

    public var inferredRouteKind: ConnectionRouteKind {
        if direct.contains(where: {
            let lower = $0.lowercased()
            return lower.hasPrefix("100.") || lower.hasPrefix("[fd7a:") || lower.hasPrefix("fd7a:") || lower.contains(".ts.net")
        }) {
            return .tailscaleDirect
        }
        if !direct.isEmpty {
            return .directLAN
        }
        return .penRelay
    }
}

/// Validated pairing payload parsed from a QR scan, deep link, or manual pairing code.
public enum ParsedPairingInput: Sendable, Equatable, Hashable {
    case penQR(ParsedPenQrPayload)
    case pairingURI(targetURL: String, token: String?)
    case manualCode(code: String)
}

/// Strict parser and validator for Pen v1/v2 binary QR links, pairing URIs, and manual codes.
/// Mirrors `packages/pen-protocol/src/client/pairing.ts` and Android `PairingLinkParser.kt`.
public enum PairingLinkParser {
    public static let defaultPenRelays: [String] = [
        "wss://158-180-76-7.sslip.io",
        "wss://goat2-pen-relay.pos090001.workers.dev",
        "wss://pen-relay.pos090001.workers.dev",
    ]

    public static let acceptedPairLinkSchemes: Set<String> = [
        "goat2",
        "goat2-dev",
        "goat2-preview",
        "goat2-native",
        "goat2-native-dev",
        "goat",
        "goat-dev",
        "goat-preview",
    ]

    private static let headLength = 86
    private static let qrMinBytes = 88
    private static let qrV1MaxBytes = 216
    private static let qrV2MaxBytes = 86 + 2 * 65 + 1 + 4 * 19
    private static let qrMaxDirect = 4
    private static let qrSkewSeconds: Int64 = 60
    private static let base32Alphabet = Array("abcdefghijklmnopqrstuvwxyz234567")

    /// Parses any raw pairing input (QR payload, deep link, HTTPS/LAN URL, or manual code).
    public static func parse(
        _ raw: String,
        compiledRelays: [String] = defaultPenRelays,
        nowUnixSeconds: Int64 = Int64(Date().timeIntervalSince1970)
    ) throws -> ParsedPairingInput {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing input cannot be empty.")
        }
        guard !containsControlOrBackslash(trimmed) else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing input contains disallowed control or escape characters.")
        }

        if let qr = try parsePenQrLinkIfPresent(trimmed, compiledRelays: compiledRelays, nowUnixSeconds: nowUnixSeconds) {
            return .penQR(qr)
        }

        if let schemeRange = trimmed.range(of: "://") {
            let scheme = String(trimmed[..<schemeRange.lowerBound]).lowercased()
            if acceptedPairLinkSchemes.contains(scheme) {
                return try parseCustomSchemeLink(
                    trimmed,
                    compiledRelays: compiledRelays,
                    nowUnixSeconds: nowUnixSeconds
                )
            }
            if scheme == "https" || scheme == "http" {
                let validated = try validateTargetHTTPURL(trimmed)
                let token = extractToken(from: trimmed)
                return .pairingURI(targetURL: validated, token: token)
            }
            throw GoatCoreError.invalidPairingInput(reason: "Unsupported pairing URL scheme '\(scheme)'.")
        }

        // Reject raw schemes like `javascript:`, `file:`, `data:` that lack `://`.
        if trimmed.contains(":") && !trimmed.contains(" ") {
            let prefix = trimmed.split(separator: ":", maxSplits: 1).first.map(String.init)?.lowercased() ?? ""
            if ["javascript", "file", "data", "tel", "mailto", "vbscript"].contains(prefix) {
                throw GoatCoreError.invalidPairingInput(reason: "Unsupported pairing scheme '\(prefix):'.")
            }
        }

        // Manual ticket / code fallback (alphanumeric, dashes, underscores, base64url chars).
        let compact = trimmed.replacingOccurrences(of: " ", with: "")
        guard compact.count >= 6, compact.count <= 256 else {
            throw GoatCoreError.invalidPairingInput(reason: "Enter a valid pairing code or link.")
        }
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_"))
        guard compact.unicodeScalars.allSatisfy({ allowed.contains($0) }) else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing code contains invalid characters.")
        }
        return .manualCode(code: compact)
    }

    /// Non-throwing convenience wrapper used by deep-link routing checks.
    public static func tryParse(
        _ raw: String,
        compiledRelays: [String] = defaultPenRelays,
        nowUnixSeconds: Int64 = Int64(Date().timeIntervalSince1970)
    ) -> ParsedPairingInput? {
        try? parse(raw, compiledRelays: compiledRelays, nowUnixSeconds: nowUnixSeconds)
    }

    /// Decodes raw Pen QR v1/v2 binary bytes (or `scheme://pair?pen=<base64url>`).
    public static func decodePenQrBytes(
        _ bytes: Data,
        compiledRelays: [String] = defaultPenRelays,
        nowUnixSeconds: Int64 = Int64(Date().timeIntervalSince1970)
    ) throws -> ParsedPenQrPayload {
        guard bytes.count >= qrMinBytes && bytes.count <= qrV2MaxBytes else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing QR length must be between 88 and 293 bytes.")
        }
        let raw = [UInt8](bytes)
        let version = Int(raw[0])
        guard version == 1 || version == 2 else {
            throw GoatCoreError.invalidPairingInput(reason: "Unsupported pairing QR version \(version).")
        }
        if version == 1 && raw.count > qrV1MaxBytes {
            throw GoatCoreError.invalidPairingInput(reason: "Version 1 pairing QR exceeds 216 bytes.")
        }

        let nodeID = encodeBase32(Array(raw[1..<17]))
        guard LegacyExpoSecureStoreKeys.isValidPenNodeID(nodeID) else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing QR contains an invalid node identifier.")
        }
        let serverNoisePub = Array(raw[17..<49])
        guard serverNoisePub.contains(where: { $0 != 0 }) else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing QR server key cannot be all zero.")
        }
        let secret = Array(raw[49..<81])
        let expiresAt: UInt32 = (UInt32(raw[81]) << 24)
            | (UInt32(raw[82]) << 16)
            | (UInt32(raw[83]) << 8)
            | UInt32(raw[84])
        let relayCount = Int(raw[85])
        if relayCount > 2 || (version == 1 && relayCount < 1) {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing QR relay count \(relayCount) is invalid for v\(version).")
        }

        // Fail closed when the compiled relay allowlist is empty (matches pairing.ts:329).
        let allowedOrigins = Set(compiledRelays.compactMap(normalizeRelayOrigin))
        var relays: [String] = []
        var offset = headLength
        for _ in 0..<relayCount {
            guard offset < raw.count else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing QR ended before relay length.")
            }
            let len = Int(raw[offset])
            offset += 1
            guard len >= 1 && len <= 64, offset + len <= raw.count else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing QR relay URL length is invalid.")
            }
            let slice = raw[offset..<(offset + len)]
            offset += len
            guard slice.allSatisfy({ $0 >= 0x21 && $0 <= 0x7E }),
                  let text = String(bytes: slice, encoding: .ascii),
                  let origin = normalizeRelayOrigin(text) else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing QR relay URL must be https or wss on port 443.")
            }
            guard !relays.contains(origin) else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing QR lists duplicate relay \(origin).")
            }
            guard allowedOrigins.contains(origin) else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing QR relay \(origin) is not in the compiled allowlist.")
            }
            relays.append(origin)
        }

        var direct: [String] = []
        if version == 2 {
            guard offset < raw.count else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing QR ended before direct address count.")
            }
            let directCount = Int(raw[offset])
            offset += 1
            guard directCount <= qrMaxDirect else {
                throw GoatCoreError.invalidPairingInput(reason: "Pairing QR lists more than 4 direct addresses.")
            }
            for _ in 0..<directCount {
                guard offset < raw.count else {
                    throw GoatCoreError.invalidPairingInput(reason: "Pairing QR ended inside direct address.")
                }
                let family = raw[offset]
                offset += 1
                guard family == 4 || family == 6 else {
                    throw GoatCoreError.invalidPairingInput(reason: "Direct address family must be IPv4 (4) or IPv6 (6).")
                }
                let size = family == 4 ? 4 : 16
                guard offset + size + 2 <= raw.count else {
                    throw GoatCoreError.invalidPairingInput(reason: "Pairing QR ended inside direct address payload.")
                }
                let ip = Array(raw[offset..<(offset + size)])
                let port = (Int(raw[offset + size]) << 8) | Int(raw[offset + size + 1])
                offset += size + 2
                guard isPrivateOrTailscaleIP(ip) else {
                    throw GoatCoreError.invalidPairingInput(reason: "Direct address must be RFC 1918, Tailscale CGNAT, or IPv6 ULA.")
                }
                guard port >= 1 && port <= 65535 else {
                    throw GoatCoreError.invalidPairingInput(reason: "Direct address port must be 1..65535.")
                }
                let formatted = formatDirectAddress(ip: ip, port: port)
                guard !direct.contains(formatted) else {
                    throw GoatCoreError.invalidPairingInput(reason: "Pairing QR lists duplicate direct address \(formatted).")
                }
                direct.append(formatted)
            }
        }

        guard offset == raw.count else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing QR contains unexpected trailing bytes.")
        }
        if nowUnixSeconds > Int64(expiresAt) + qrSkewSeconds {
            throw GoatCoreError.invalidPairingInput(reason: "This pairing QR code has expired. Generate a new QR on your host.")
        }

        return ParsedPenQrPayload(
            version: version,
            nodeID: nodeID,
            serverNoisePubB64: encodeBase64URL(Data(serverNoisePub)),
            secretB64: encodeBase64URL(Data(secret)),
            expiresAtUnixSeconds: expiresAt,
            relays: relays,
            direct: direct
        )
    }

    /// Normalizes `https://<host>` or `wss://<host>` on port 443 with no path/query/userinfo.
    public static func normalizeRelayOrigin(_ url: String) -> String? {
        guard !containsControlOrBackslash(url),
              let components = URLComponents(string: url),
              let scheme = components.scheme?.lowercased(),
              scheme == "https" || scheme == "wss",
              components.user == nil,
              components.password == nil,
              components.query == nil,
              components.fragment == nil,
              components.path.isEmpty || components.path == "/",
              let host = components.host?.lowercased(),
              isValidHostname(host) else {
            return nil
        }
        if let port = components.port, port != 443 {
            return nil
        }
        return "wss://\(host)"
    }

    // MARK: - Private Parsing Helpers

    private static func parsePenQrLinkIfPresent(
        _ raw: String,
        compiledRelays: [String],
        nowUnixSeconds: Int64
    ) throws -> ParsedPenQrPayload? {
        guard let components = URLComponents(string: raw),
              let scheme = components.scheme?.lowercased(),
              acceptedPairLinkSchemes.contains(scheme) else {
            return nil
        }
        let host = components.host?.lowercased() ?? ""
        let path = components.path.trimmingCharacters(in: CharacterSet(charactersIn: "/")).lowercased()
        guard host == "pair" || path == "pair" else {
            return nil
        }
        let params = mergedQueryAndFragmentParams(from: components)
        guard let penParam = params["pen"] ?? params["p"], !penParam.isEmpty else {
            return nil
        }
        guard let decoded = decodeBase64URL(penParam) else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing link contains malformed base64url Pen payload.")
        }
        // Only treat as binary Pen QR when length >= 88 or when `pen` looks like a binary QR payload;
        // short opaque tokens (e.g. `pen=token_abc`) fall through to custom pairing URI handling.
        if decoded.count >= qrMinBytes {
            return try decodePenQrBytes(decoded, compiledRelays: compiledRelays, nowUnixSeconds: nowUnixSeconds)
        }
        if penParam.count >= 110 {
            return try decodePenQrBytes(decoded, compiledRelays: compiledRelays, nowUnixSeconds: nowUnixSeconds)
        }
        return nil
    }

    private static func parseCustomSchemeLink(
        _ raw: String,
        compiledRelays: [String],
        nowUnixSeconds: Int64
    ) throws -> ParsedPairingInput {
        guard let components = URLComponents(string: raw) else {
            throw GoatCoreError.invalidPairingInput(reason: "Malformed pairing link.")
        }
        guard components.user == nil && components.password == nil else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing links cannot include embedded credentials.")
        }
        let params = mergedQueryAndFragmentParams(from: components)

        // Depth-1 unwrap of `url=` target parameter with full re-validation (prevents scheme smuggling).
        if let nestedURL = params["url"], !nestedURL.isEmpty {
            guard !containsControlOrBackslash(nestedURL) else {
                throw GoatCoreError.invalidPairingInput(reason: "Unwrapped pairing URL contains disallowed characters.")
            }
            let validated = try validateTargetHTTPURL(nestedURL)
            let token = params["token"] ?? params["code"] ?? extractToken(from: validated)
            return .pairingURI(targetURL: validated, token: token)
        }

        if let penToken = params["pen"] ?? params["token"] ?? params["code"], !penToken.isEmpty {
            if let decoded = decodeBase64URL(penToken), decoded.count >= qrMinBytes {
                let qr = try decodePenQrBytes(decoded, compiledRelays: compiledRelays, nowUnixSeconds: nowUnixSeconds)
                return .penQR(qr)
            }
            return .pairingURI(targetURL: raw, token: penToken)
        }

        throw GoatCoreError.invalidPairingInput(reason: "Pairing link is missing a valid Pen payload, target URL, or token.")
    }

    private static func validateTargetHTTPURL(_ raw: String) throws -> String {
        guard !containsControlOrBackslash(raw),
              let components = URLComponents(string: raw),
              let scheme = components.scheme?.lowercased(),
              scheme == "https" || scheme == "http",
              let host = components.host?.lowercased(),
              !host.isEmpty else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing URL must use https or a local/Tailscale http host.")
        }
        guard components.user == nil && components.password == nil else {
            throw GoatCoreError.invalidPairingInput(reason: "Pairing URL cannot contain embedded username or password.")
        }
        if scheme == "http" && !isAllowedCleartextHost(host) {
            throw GoatCoreError.invalidPairingInput(reason: "Cleartext http pairing is only permitted for localhost, RFC 1918 LAN, or Tailscale hosts.")
        }
        return raw
    }

    private static func isAllowedCleartextHost(_ host: String) -> Bool {
        let clean = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]")).lowercased()
        if clean == "localhost" || clean == "127.0.0.1" || clean == "::1" || clean.hasSuffix(".local") || clean.hasSuffix(".ts.net") {
            return true
        }
        let ipv4Parts = clean.split(separator: ".")
        if ipv4Parts.count == 4, let octets = parseIPv4Octets(ipv4Parts) {
            return isPrivateOrTailscaleIP(octets)
        }
        // Require ':' for IPv6 ULA check so public hostnames like `fd-evil.com` are rejected!
        if clean.contains(":"), let firstHex = clean.split(separator: ":").first,
           let value = UInt16(firstHex, radix: 16), (value & 0xFE00) == 0xFC00 {
            return true
        }
        return false
    }

    private static func mergedQueryAndFragmentParams(from components: URLComponents) -> [String: String] {
        var params: [String: String] = [:]
        for item in components.queryItems ?? [] {
            if let value = item.value, params[item.name] == nil {
                params[item.name] = value
            }
        }
        // Use percentEncodedFragment so encoded delimiters inside fragment values stay intact.
        if let encodedFragment = components.percentEncodedFragment, !encodedFragment.isEmpty {
            var holder = URLComponents()
            holder.percentEncodedQuery = encodedFragment
            for item in holder.queryItems ?? [] {
                if let value = item.value, params[item.name] == nil {
                    params[item.name] = value
                }
            }
        }
        return params
    }

    private static func extractToken(from urlString: String) -> String? {
        guard let components = URLComponents(string: urlString) else { return nil }
        let params = mergedQueryAndFragmentParams(from: components)
        return params["token"] ?? params["code"]
    }

    private static func containsControlOrBackslash(_ text: String) -> Bool {
        for scalar in text.unicodeScalars {
            if scalar.value < 0x20 || scalar.value == 0x7F || scalar == "\\" {
                return true
            }
        }
        return false
    }

    private static func isValidHostname(_ host: String) -> Bool {
        guard !host.isEmpty, host.count <= 253 else { return false }
        let labels = host.split(separator: ".", omittingEmptySubsequences: false)
        for label in labels {
            guard !label.isEmpty, label.count <= 63 else { return false }
            guard let first = label.first, let last = label.last,
                  first.isASCII && (first.isLetter || first.isNumber),
                  last.isASCII && (last.isLetter || last.isNumber) else {
                return false
            }
            if !label.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }) {
                return false
            }
        }
        return true
    }

    private static func parseIPv4Octets(_ parts: [Substring]) -> [UInt8]? {
        var out: [UInt8] = []
        out.reserveCapacity(4)
        for part in parts {
            guard let val = UInt8(part) else { return nil }
            out.append(val)
        }
        return out
    }

    private static func isPrivateOrTailscaleIP(_ ip: [UInt8]) -> Bool {
        if ip.count == 16 {
            return (ip[0] & 0xFE) == 0xFC
        }
        guard ip.count == 4 else { return false }
        let a = ip[0]
        let b = ip[1]
        return a == 10
            || (a == 172 && (b & 0xF0) == 16)
            || (a == 192 && b == 168)
            || (a == 100 && (b & 0xC0) == 64)
    }

    private static func formatDirectAddress(ip: [UInt8], port: Int) -> String {
        if ip.count == 4 {
            return "\(ip[0]).\(ip[1]).\(ip[2]).\(ip[3]):\(port)"
        }
        var groups: [UInt16] = []
        groups.reserveCapacity(8)
        for idx in stride(from: 0, to: 16, by: 2) {
            groups.append((UInt16(ip[idx]) << 8) | UInt16(ip[idx + 1]))
        }
        var bestStart = -1
        var bestLen = 1
        var i = 0
        while i < 8 {
            if groups[i] != 0 { i += 1; continue }
            var j = i
            while j < 8 && groups[j] == 0 { j += 1 }
            if j - i > bestLen {
                bestStart = i
                bestLen = j - i
            }
            i = j
        }
        let hex: (ArraySlice<UInt16>) -> String = { slice in
            slice.map { String($0, radix: 16) }.joined(separator: ":")
        }
        let text: String
        if bestStart < 0 {
            text = hex(groups[...])
        } else {
            text = hex(groups[0..<bestStart]) + "::" + hex(groups[(bestStart + bestLen)...])
        }
        return "[\(text)]:\(port)"
    }

    private static func encodeBase32(_ bytes: [UInt8]) -> String {
        var out = ""
        out.reserveCapacity((bytes.count * 8 + 4) / 5)
        var bits = 0
        var value = 0
        for byte in bytes {
            value = (value << 8) | Int(byte)
            bits += 8
            while bits >= 5 {
                bits -= 5
                out.append(base32Alphabet[(value >> bits) & 31])
            }
            value &= (1 << bits) - 1
        }
        if bits > 0 {
            out.append(base32Alphabet[(value << (5 - bits)) & 31])
        }
        return out
    }

    public static func encodeBase64URL(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    public static func decodeBase64URL(_ text: String) -> Data? {
        guard !text.isEmpty else { return nil }
        var standard = text.replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let remainder = standard.count % 4
        if remainder == 1 { return nil }
        if remainder > 0 {
            standard.append(String(repeating: "=", count: 4 - remainder))
        }
        return Data(base64Encoded: standard)
    }
}
