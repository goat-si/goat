import CryptoKit
import Foundation


/// Validated QR pairing payload carrying raw value for connection handoff ONLY while
/// redacting all descriptions, debug output, and diagnostic summaries so pairing tokens never leak.
public struct ValidatedQRPairingPayload: Sendable, Equatable, Hashable, CustomStringConvertible, CustomDebugStringConvertible {
    public let rawPayload: String
    public let scheme: String
    public let routePreview: PairingRoutePreview
    /// SHA-256 hex digest of the canonical invite key (never contains raw token bytes).
    public let deduplicationKey: String
    /// Safe diagnostic summary built strictly from fixed schema tokens (zero user-controlled strings).
    public let redactedSummary: String

    public init(
        rawPayload: String,
        scheme: String,
        routePreview: PairingRoutePreview,
        deduplicationKey: String,
        redactedSummary: String
    ) {
        self.rawPayload = rawPayload
        self.scheme = scheme
        self.routePreview = routePreview
        self.deduplicationKey = deduplicationKey
        self.redactedSummary = redactedSummary
    }

    public var description: String { redactedSummary }
    public var debugDescription: String { redactedSummary }

    public func hash(into hasher: inout Hasher) {
        hasher.combine(rawPayload)
        hasher.combine(scheme)
        hasher.combine(routePreview.routeKind.rawValue)
        hasher.combine(routePreview.detailText)
        hasher.combine(deduplicationKey)
        hasher.combine(redactedSummary)
    }
}

/// Result of validating a raw QR string against GOAT 2 pairing URL security rules.
public enum QRPairingValidationResult: Sendable, Equatable {
    case valid(ValidatedQRPairingPayload)
    case invalid(reason: String)
}

/// Fail-closed QR pairing payload validator and secret-free diagnostic summarizer.
///
/// Security invariants:
/// - Bounds raw UTF-8 byte length BEFORE trimming or parsing (rejects oversized padded inputs).
/// - Accepts only allowlisted `goat*://` pairing links and trusted `https://` pairing links.
/// - Rejects `http://`, `javascript:`, `file:`, `data:`, embedded userinfo credentials, raw or
///   percent-encoded control chars, duplicate credential params, whitespace-only tokens,
///   malformed Pen invites, arbitrary domains, and missing/empty pairing parameters.
/// - NEVER echoes raw scanned payloads, query names, query values, or fragments into error
///   messages, summaries, descriptions, or deduplication keys.
public enum QRPairingPayloadValidator {
    public static let maxPayloadUTF8Bytes: Int = 4_096
    /// Pen QR binary wire bounds synced to `packages/pen-protocol/src/client/pairing.ts`
    /// and compiled relays synced to `pen/internal/relays/{release,dev}.txt`.
    public static let penEnvelopeMinBytes: Int = 88
    public static let penEnvelopeV1MaxBytes: Int = 216
    public static let penEnvelopeV2MaxBytes: Int = 293
    public static let penEnvelopeMaxDirectAddresses: Int = 4
    public static let penEnvelopeExpirySkewSeconds: TimeInterval = 60
    static let penEnvelopeHeaderBytes: Int = 86
    static let penBase64URLMaxChars: Int = ((penEnvelopeV2MaxBytes * 4) + 2) / 3

    /// Compiled Pen relay origins per build channel (synced to `pen/internal/relays/{release,dev}.txt`).
    public static func compiledRelayOrigins(for channel: GoatPenChannel) -> Set<String> {
        switch channel {
        case .release, .dev:
            return [
                "wss://158-180-76-7.sslip.io",
                "wss://goat2-pen-relay.pos090001.workers.dev",
                "wss://pen-relay.pos090001.workers.dev",
            ]
        }
    }

    public static let defaultAllowedSchemes: Set<String> = [
        "goat",
        "goat-dev",
        "goat-preview",
        "goat2",
        "goat2-dev",
        "goat2-preview",
        "goat2-native",
        "goat2-native-dev",
    ]

    public static let defaultAllowedHTTPSDomains: Set<String> = [
        "goat.si",
        "goat2.app",
    ]

    static let pairingCredentialKeys: Set<String> = [
        "pen",
        "token",
        "code",
        "pairing_token",
    ]

    static let knownDiagnosticQueryKeys: Set<String> = [
        "pen",
        "host",
        "token",
        "code",
        "pairing_token",
        "relay",
        "channel",
    ]

    static let base64URLCharacters = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-"
    )

    static let hostCharacters = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.-:[]"
    )

    public static func validate(
        _ rawInput: String,
        additionalAllowedSchemes: Set<String> = [],
        additionalAllowedHTTPSHosts: Set<String> = [],
        penChannel: GoatPenChannel = .release,
        allowedPenRelays: Set<String>? = nil,
        now: Date = Date()
    ) -> QRPairingValidationResult {
        // Bound raw input BEFORE trimming so huge whitespace-padded strings fail closed in O(1).
        guard rawInput.utf8.count <= maxPayloadUTF8Bytes else {
            return .invalid(reason: "QR payload exceeds the maximum allowed size.")
        }

        let trimmed = rawInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return .invalid(reason: "QR code is empty.")
        }
        guard !containsControlCharacters(trimmed), !containsPercentEncodedControlCharacters(trimmed) else {
            return .invalid(reason: "QR payload contains unsupported control characters.")
        }
        guard let components = URLComponents(string: trimmed),
              let rawScheme = components.scheme?.lowercased(),
              !rawScheme.isEmpty else {
            return .invalid(reason: "QR code is not a valid GOAT 2 pairing link.")
        }
        guard components.user == nil, components.password == nil else {
            return .invalid(reason: "Pairing links with embedded credentials are not allowed.")
        }

        let allowedSchemes = defaultAllowedSchemes.union(
            additionalAllowedSchemes.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        )
        let queryItems = components.queryItems ?? []

        if let decodedControlError = validateDecodedQuerySafety(queryItems) {
            return .invalid(reason: decodedControlError)
        }

        let resolvedRelays = normalizedAllowedRelaySet(
            explicit: allowedPenRelays,
            channel: penChannel
        )

        if allowedSchemes.contains(rawScheme) {
            return validateGoatScheme(
                trimmed: trimmed,
                scheme: rawScheme,
                components: components,
                queryItems: queryItems,
                allowedPenRelays: resolvedRelays,
                now: now
            )
        }

        if rawScheme == "https" {
            let extraHosts = Set(
                additionalAllowedHTTPSHosts.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
            )
            return validateHTTPSPairingLink(
                trimmed: trimmed,
                components: components,
                queryItems: queryItems,
                additionalAllowedHTTPSHosts: extraHosts,
                allowedPenRelays: resolvedRelays,
                now: now
            )
        }

        return .invalid(
            reason: "Unsupported QR code scheme. Scan a GOAT 2 pairing QR from Settings -> Mobile Pairing."
        )
    }

    static func normalizedAllowedRelaySet(
        explicit: Set<String>?,
        channel: GoatPenChannel
    ) -> Set<String> {
        let source = explicit ?? compiledRelayOrigins(for: channel)
        return Set(source.compactMap { normalizedPenRelayOrigin($0) })
    }

    static func validateGoatScheme(
        trimmed: String,
        scheme: String,
        components: URLComponents,
        queryItems: [URLQueryItem],
        allowedPenRelays: Set<String>,
        now: Date
    ) -> QRPairingValidationResult {
        let host = (components.host ?? "").lowercased()
        let path = components.path
        let loweredPath = path.lowercased()
        let isPairAction = host == "pair"
            || (host.isEmpty && (loweredPath == "/pair" || loweredPath.hasPrefix("/pair/")))
        guard isPairAction else {
            return .invalid(reason: "QR code is not a GOAT 2 pairing link.")
        }

        if let paramError = validateExplicitCredentialParams(queryItems) {
            return .invalid(reason: paramError)
        }

        let penItems = queryItems.filter { $0.name.lowercased() == "pen" }
        let penValue = penItems.first?.value

        // Strict Pen QR contract (matching packages/pen-protocol/src/client/pairing.ts):
        // when `?pen=` is used on a GOAT custom scheme, forbid extra query params, extra path segments, or fragments.
        var parsedPenRoute: PairingRoutePreview?
        if let penValue {
            let normalizedPath = path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            let validPenPath = (host == "pair" && normalizedPath.isEmpty)
                || (host.isEmpty && normalizedPath.lowercased() == "pair")
            guard validPenPath, queryItems.count == 1, components.fragment == nil else {
                return .invalid(reason: "Pen pairing QR link contains unexpected extra parameters or path segments.")
            }
            switch decodeAndValidatePenEnvelope(penValue, allowedPenRelays: allowedPenRelays, now: now) {
            case .success(let decoded):
                parsedPenRoute = decoded.routePreview
            case .failure(let error):
                return .invalid(reason: error.reason)
            }
        }

        let hostParam = queryItemValue(named: "host", in: queryItems)
        if let hostParam {
            guard isValidPairingEndpointHost(hostParam) else {
                return .invalid(reason: "Pairing QR link contains an invalid host parameter.")
            }
        }

        let hasCredentialParam = queryItems.contains { item in
            let name = item.name.lowercased()
            guard pairingCredentialKeys.contains(name) else { return false }
            guard let value = item.value, !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                return false
            }
            return true
        }

        let pathSegments = path.split(separator: "/").map(String.init)
        let pathHostTarget: String?
        if host == "pair" {
            pathHostTarget = pathSegments.count == 1 ? pathSegments[0] : nil
            if pathSegments.count > 1 {
                return .invalid(reason: "Pairing QR link contains an unexpected path.")
            }
        } else if pathSegments.count == 2 && pathSegments[0].lowercased() == "pair" {
            pathHostTarget = pathSegments[1]
        } else if pathSegments.count > 2 {
            return .invalid(reason: "Pairing QR link contains an unexpected path.")
        } else {
            pathHostTarget = nil
        }

        if let pathHostTarget, !isValidPairingEndpointHost(pathHostTarget) {
            return .invalid(reason: "Pairing QR link contains an invalid target host.")
        }

        guard hasCredentialParam || (hostParam != nil) || (pathHostTarget != nil) else {
            return .invalid(reason: "Pairing QR link is missing pairing details.")
        }

        let routeHost = hostParam ?? pathHostTarget
        let routePreview = parsedPenRoute ?? inferStrictRoute(forEndpointHost: routeHost)
        let canonicalKey = penValue.map { "pen:\($0)" } ?? trimmed

        return .valid(
            buildValidatedPayload(
                rawPayload: trimmed,
                scheme: scheme,
                routePreview: routePreview,
                canonicalDeduplicationInput: canonicalKey,
                queryItems: queryItems
            )
        )
    }

    static func validateHTTPSPairingLink(
        trimmed: String,
        components: URLComponents,
        queryItems: [URLQueryItem],
        additionalAllowedHTTPSHosts: Set<String>,
        allowedPenRelays: Set<String>,
        now: Date
    ) -> QRPairingValidationResult {
        guard let host = components.host?.lowercased(), !host.isEmpty else {
            return .invalid(reason: "HTTPS pairing link is missing a host.")
        }
        guard isTrustedPairingHost(host, additionalAllowedHTTPSHosts: additionalAllowedHTTPSHosts) else {
            return .invalid(reason: "QR link host is not a trusted GOAT 2 pairing domain.")
        }

        let normalizedPath = components.path.lowercased()
        let hasPairingPath = normalizedPath == "/pair"
            || normalizedPath == "/mobile/pair"
            || normalizedPath.hasPrefix("/pair/")
        guard hasPairingPath else {
            return .invalid(reason: "HTTPS QR link does not target a GOAT 2 pairing endpoint.")
        }

        if let paramError = validateExplicitCredentialParams(queryItems) {
            return .invalid(reason: paramError)
        }

        let hasCredentialParam = queryItems.contains { item in
            let name = item.name.lowercased()
            guard pairingCredentialKeys.contains(name) else { return false }
            guard let value = item.value, !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                return false
            }
            return true
        }
        guard hasCredentialParam else {
            return .invalid(reason: "HTTPS pairing link is missing a pairing credential.")
        }

        let penValue = queryItemValue(named: "pen", in: queryItems)
        var parsedPenRoute: PairingRoutePreview?
        if let penValue {
            switch decodeAndValidatePenEnvelope(penValue, allowedPenRelays: allowedPenRelays, now: now) {
            case .success(let decoded):
                parsedPenRoute = decoded.routePreview
            case .failure(let error):
                return .invalid(reason: error.reason)
            }
        }

        let routeHostHint = components.port.map { "\(host):\($0)" } ?? host
        let routePreview = parsedPenRoute ?? inferStrictRoute(forEndpointHost: routeHostHint)
        let canonicalKey = penValue.map { "pen:\($0)" } ?? trimmed

        return .valid(
            buildValidatedPayload(
                rawPayload: trimmed,
                scheme: "https",
                routePreview: routePreview,
                canonicalDeduplicationInput: canonicalKey,
                queryItems: queryItems
            )
        )
    }

    static func validateDecodedQuerySafety(_ queryItems: [URLQueryItem]) -> String? {
        for item in queryItems {
            if containsControlCharacters(item.name) {
                return "QR payload contains unsupported control characters."
            }
            if let value = item.value, containsControlCharacters(value) {
                return "QR payload contains unsupported control characters."
            }
        }
        return nil
    }

    static func validateExplicitCredentialParams(_ queryItems: [URLQueryItem]) -> String? {
        var seenCredentialKeys: Set<String> = []
        for item in queryItems {
            let key = item.name.lowercased()
            guard pairingCredentialKeys.contains(key) else { continue }
            guard seenCredentialKeys.insert(key).inserted else {
                return "Pairing QR link contains duplicate credential parameters."
            }
            guard let value = item.value,
                  !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  !value.contains(where: { $0.isWhitespace }) else {
                return "Pairing QR link contains an empty or malformed credential parameter."
            }
            if key == "pen" {
                let isBase64URL = value.unicodeScalars.allSatisfy { base64URLCharacters.contains($0) }
                let validLength = value.count <= penBase64URLMaxChars && (value.count % 4 != 1)
                if !isBase64URL || !validLength {
                    return "Pairing QR payload contains an invalid Pen invite payload."
                }
            }
        }
        return nil
    }


    static func queryItemValue(named name: String, in items: [URLQueryItem]) -> String? {
        items.first { $0.name.caseInsensitiveCompare(name) == .orderedSame }?.value
    }

    static func containsControlCharacters(_ value: String) -> Bool {
        value.unicodeScalars.contains { scalar in
            scalar.value < 0x20 || scalar.value == 0x7F
        }
    }

    static func containsPercentEncodedControlCharacters(_ value: String) -> Bool {
        let utf8 = Array(value.utf8)
        var i = 0
        while i + 2 < utf8.count {
            if utf8[i] == UInt8(ascii: "%"),
               let hi = hexNibble(utf8[i + 1]),
               let lo = hexNibble(utf8[i + 2]) {
                let decoded = (hi << 4) | lo
                if decoded < 0x20 || decoded == 0x7F {
                    return true
                }
                i += 3
                continue
            }
            i += 1
        }
        return false
    }

    static func hexNibble(_ byte: UInt8) -> UInt8? {
        switch byte {
        case UInt8(ascii: "0")...UInt8(ascii: "9"): return byte - UInt8(ascii: "0")
        case UInt8(ascii: "a")...UInt8(ascii: "f"): return byte - UInt8(ascii: "a") + 10
        case UInt8(ascii: "A")...UInt8(ascii: "F"): return byte - UInt8(ascii: "A") + 10
        default: return nil
        }
    }

    static func isValidPairingEndpointHost(_ rawHost: String) -> Bool {
        let trimmed = rawHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 255 else { return false }
        guard trimmed.unicodeScalars.allSatisfy({ hostCharacters.contains($0) }) else { return false }
        let hostOnly = stripPort(from: trimmed)
        guard !hostOnly.isEmpty, !hostOnly.hasPrefix("."), !hostOnly.hasSuffix("."), !hostOnly.contains("..") else {
            return false
        }
        if let port = extractPort(from: trimmed) {
            guard (1...65535).contains(port) else { return false }
        }
        return true
    }

    static func stripPort(from endpoint: String) -> String {
        if endpoint.hasPrefix("["), let close = endpoint.firstIndex(of: "]") {
            return String(endpoint[endpoint.index(after: endpoint.startIndex)..<close]).lowercased()
        }
        if let colon = endpoint.lastIndex(of: ":"), endpoint.firstIndex(of: ":") == colon {
            return String(endpoint[..<colon]).lowercased()
        }
        return endpoint.lowercased()
    }

    static func extractPort(from endpoint: String) -> Int? {
        if endpoint.hasPrefix("["), let close = endpoint.firstIndex(of: "]") {
            let remainder = endpoint[endpoint.index(after: close)...]
            guard remainder.hasPrefix(":") else { return nil }
            return Int(remainder.dropFirst()) ?? -1
        }
        if let colon = endpoint.lastIndex(of: ":"), endpoint.firstIndex(of: ":") == colon {
            return Int(endpoint[endpoint.index(after: colon)...]) ?? -1
        }
        return nil
    }

    /// Strict host/IP-based route inference so substring spoofing (e.g. `100.attacker.com`) never misclassifies.
    static func inferStrictRoute(forEndpointHost rawEndpoint: String?) -> PairingRoutePreview {
        guard let rawEndpoint, !rawEndpoint.isEmpty else {
            return PairingRoutePreview(
                routeKind: .penRelay,
                detailText: "End-to-end encrypted Pen 2 relay fallback"
            )
        }
        let host = stripPort(from: rawEndpoint)
        if host.hasSuffix(".ts.net") || isTailscaleIPv4(host) {
            return PairingRoutePreview(
                routeKind: .tailscaleDirect,
                detailText: "Direct encrypted peer route over Tailscale"
            )
        }
        if host == "localhost" || host.hasSuffix(".local") || isPrivateLANIPv4(host) {
            return PairingRoutePreview(
                routeKind: .directLAN,
                detailText: "Low-latency local network route"
            )
        }
        return PairingRoutePreview(
            routeKind: .penRelay,
            detailText: "End-to-end encrypted Pen 2 relay fallback"
        )
    }

    static func isTrustedPairingHost(_ host: String, additionalAllowedHTTPSHosts: Set<String>) -> Bool {
        if additionalAllowedHTTPSHosts.contains(host) {
            return true
        }
        for domain in defaultAllowedHTTPSDomains {
            if host == domain || host.hasSuffix(".\(domain)") {
                return true
            }
        }
        if host == "localhost" || host.hasSuffix(".local") || host.hasSuffix(".ts.net") {
            return true
        }
        return isPrivateLANIPv4(host) || isTailscaleIPv4(host)
    }

    static func parseIPv4Octets(_ host: String) -> [Int]? {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count == 4 else { return nil }
        var octets: [Int] = []
        octets.reserveCapacity(4)
        for part in parts {
            guard !part.isEmpty, part.allSatisfy(\.isNumber), let value = Int(part), (0...255).contains(value) else {
                return nil
            }
            octets.append(value)
        }
        return octets
    }

    static func isPrivateLANIPv4(_ host: String) -> Bool {
        guard let octets = parseIPv4Octets(host) else { return false }
        if octets[0] == 10 { return true }
        if octets[0] == 192 && octets[1] == 168 { return true }
        if octets[0] == 172 && (16...31).contains(octets[1]) { return true }
        if octets[0] == 127 { return true }
        return false
    }

    static func isTailscaleIPv4(_ host: String) -> Bool {
        guard let octets = parseIPv4Octets(host) else { return false }
        return octets[0] == 100 && (64...127).contains(octets[1])
    }
}
