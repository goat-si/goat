import CryptoKit
import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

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
/// Delegates Pen v1/v2 invite decoding to `PairingLinkParser.parse`,
/// resolves compiled relay origins via Rust `pen_compiled_relays` (`pen_transport_ffi`),
/// and scrubs diagnostic summaries via `DiagnosticsRedactor` (`wire_redact_diagnostics_text`).
/// NEVER echoes raw scanned payloads, untrusted relay hosts, IPs, query names, values, or fragments.
public enum QRPairingPayloadValidator {
    public static let maxPayloadUTF8Bytes: Int = 4_096
    public static let penEnvelopeMinBytes: Int = 88
    public static let penEnvelopeV1MaxBytes: Int = 216
    public static let penEnvelopeV2MaxBytes: Int = 293
    public static let penEnvelopeMaxDirectAddresses: Int = 4
    public static let penEnvelopeExpirySkewSeconds: TimeInterval = 60
    private static let penBase64URLMaxChars: Int = ((penEnvelopeV2MaxBytes * 4) + 2) / 3

    /// Compiled Pen relay origins per build channel (sourced from Rust `pen_compiled_relays` when linked).
    public static func compiledRelayOrigins(for channel: GoatPenChannel) -> Set<String> {
        #if canImport(GoatClientCore)
        let rustChannel: PenChannel = channel == .dev ? .dev : .release
        let rawRelays = GoatClientCore.penCompiledRelays(channel: rustChannel)
        let normalized = Set(rawRelays.compactMap(PairingLinkParser.normalizeRelayOrigin))
        if !normalized.isEmpty { return normalized }
        #endif
        return Set(PairingLinkParser.defaultPenRelays.compactMap(PairingLinkParser.normalizeRelayOrigin))
    }

    public static let defaultAllowedSchemes: Set<String> = PairingLinkParser.acceptedPairLinkSchemes
    public static let defaultAllowedHTTPSDomains: Set<String> = ["goat.si", "goat2.app"]

    private static let pairingCredentialKeys: Set<String> = ["pen", "token", "code", "pairing_token"]
    private static let knownDiagnosticQueryKeys: Set<String> = ["pen", "host", "token", "code", "pairing_token", "relay", "channel"]
    private static let base64URLCharacters = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-")
    private static let hostCharacters = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789.-:[]")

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
            return .invalid(reason: GoatL10n.sourceText("QR payload exceeds the maximum allowed size."))
        }
        let trimmed = rawInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return .invalid(reason: GoatL10n.sourceText("QR code is empty."))
        }
        guard !containsControlCharacters(trimmed), !containsPercentEncodedControlCharacters(trimmed) else {
            return .invalid(reason: GoatL10n.sourceText("QR payload contains unsupported control characters."))
        }
        guard let components = URLComponents(string: trimmed),
              let rawScheme = components.scheme?.lowercased(),
              !rawScheme.isEmpty else {
            return .invalid(reason: GoatL10n.sourceText("QR code is not a valid GOAT 2 pairing link."))
        }
        guard components.user == nil, components.password == nil else {
            return .invalid(reason: GoatL10n.sourceText("Pairing links with embedded credentials are not allowed."))
        }

        let queryItems = components.queryItems ?? []
        if queryItems.contains(where: { containsControlCharacters($0.name) || ($0.value.map(containsControlCharacters) ?? false) }) {
            return .invalid(reason: GoatL10n.sourceText("QR payload contains unsupported control characters."))
        }

        let allowedSchemes = defaultAllowedSchemes.union(
            additionalAllowedSchemes.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        )
        let relayList = Array(
            Set((allowedPenRelays ?? compiledRelayOrigins(for: penChannel)).compactMap(PairingLinkParser.normalizeRelayOrigin))
        )

        if allowedSchemes.contains(rawScheme) {
            return validateGoatScheme(
                trimmed: trimmed,
                scheme: rawScheme,
                components: components,
                queryItems: queryItems,
                allowedPenRelays: relayList,
                now: now
            )
        }
        if rawScheme == "https" {
            let extraHosts = Set(additionalAllowedHTTPSHosts.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
            return validateHTTPSPairingLink(
                trimmed: trimmed,
                components: components,
                queryItems: queryItems,
                additionalAllowedHTTPSHosts: extraHosts,
                allowedPenRelays: relayList,
                now: now
            )
        }
        return .invalid(reason: GoatL10n.sourceText("Unsupported QR code scheme. Scan a GOAT 2 pairing QR from Settings -> Mobile Pairing."))
    }

    private static func validateGoatScheme(
        trimmed: String,
        scheme: String,
        components: URLComponents,
        queryItems: [URLQueryItem],
        allowedPenRelays: [String],
        now: Date
    ) -> QRPairingValidationResult {
        let host = (components.host ?? "").lowercased()
        let path = components.path
        let loweredPath = path.lowercased()
        guard host == "pair" || (host.isEmpty && (loweredPath == "/pair" || loweredPath.hasPrefix("/pair/"))) else {
            return .invalid(reason: GoatL10n.sourceText("QR code is not a GOAT 2 pairing link."))
        }
        if let paramError = validateExplicitCredentialParams(queryItems) {
            return .invalid(reason: paramError)
        }

        let penValue = queryItemValue(named: "pen", in: queryItems)
        var parsedPenRoute: PairingRoutePreview?
        if let penValue {
            let normalizedPath = path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            let validPenPath = (host == "pair" && normalizedPath.isEmpty)
                || (host.isEmpty && normalizedPath.lowercased() == "pair")
            guard validPenPath, queryItems.count == 1, components.fragment == nil else {
                return .invalid(reason: GoatL10n.sourceText("Pen pairing QR link contains unexpected extra parameters or path segments."))
            }
            switch decodePenRoute(penValue, allowedPenRelays: allowedPenRelays, now: now) {
            case .success(let route): parsedPenRoute = route
            case .failure(let error): return .invalid(reason: error.reason)
            }
        }

        let hostParam = queryItemValue(named: "host", in: queryItems)
        if let hostParam, !isValidPairingEndpointHost(hostParam) {
            return .invalid(reason: GoatL10n.sourceText("Pairing QR link contains an invalid host parameter."))
        }

        let pathSegments = path.split(separator: "/").map(String.init)
        let pathHostTarget: String?
        if host == "pair" {
            guard pathSegments.count <= 1 else { return .invalid(reason: GoatL10n.sourceText("Pairing QR link contains an unexpected path.")) }
            pathHostTarget = pathSegments.first
        } else if pathSegments.count == 2 && pathSegments[0].lowercased() == "pair" {
            pathHostTarget = pathSegments[1]
        } else if pathSegments.count > 2 {
            return .invalid(reason: GoatL10n.sourceText("Pairing QR link contains an unexpected path."))
        } else {
            pathHostTarget = nil
        }
        if let pathHostTarget, !isValidPairingEndpointHost(pathHostTarget) {
            return .invalid(reason: GoatL10n.sourceText("Pairing QR link contains an invalid target host."))
        }

        guard hasNonEmptyCredentialParam(queryItems) || hostParam != nil || pathHostTarget != nil else {
            return .invalid(reason: GoatL10n.sourceText("Pairing QR link is missing pairing details."))
        }
        return .valid(buildValidatedPayload(
            rawPayload: trimmed,
            scheme: scheme,
            routePreview: parsedPenRoute ?? inferStrictRoute(forEndpointHost: hostParam ?? pathHostTarget),
            canonicalDeduplicationInput: penValue.map { "pen:\($0)" } ?? trimmed,
            queryItems: queryItems
        ))
    }

    private static func validateHTTPSPairingLink(
        trimmed: String,
        components: URLComponents,
        queryItems: [URLQueryItem],
        additionalAllowedHTTPSHosts: Set<String>,
        allowedPenRelays: [String],
        now: Date
    ) -> QRPairingValidationResult {
        guard let host = components.host?.lowercased(), !host.isEmpty else {
            return .invalid(reason: GoatL10n.sourceText("HTTPS pairing link is missing a host."))
        }
        guard isTrustedPairingHost(host, additionalAllowedHTTPSHosts: additionalAllowedHTTPSHosts) else {
            return .invalid(reason: GoatL10n.sourceText("QR link host is not a trusted GOAT 2 pairing domain."))
        }
        let normalizedPath = components.path.lowercased()
        guard normalizedPath == "/pair" || normalizedPath == "/mobile/pair" || normalizedPath.hasPrefix("/pair/") else {
            return .invalid(reason: GoatL10n.sourceText("HTTPS QR link does not target a GOAT 2 pairing endpoint."))
        }
        if let paramError = validateExplicitCredentialParams(queryItems) {
            return .invalid(reason: paramError)
        }
        guard hasNonEmptyCredentialParam(queryItems) else {
            return .invalid(reason: GoatL10n.sourceText("HTTPS pairing link is missing a pairing credential."))
        }

        let penValue = queryItemValue(named: "pen", in: queryItems)
        var parsedPenRoute: PairingRoutePreview?
        if let penValue {
            switch decodePenRoute(penValue, allowedPenRelays: allowedPenRelays, now: now) {
            case .success(let route): parsedPenRoute = route
            case .failure(let error): return .invalid(reason: error.reason)
            }
        }
        let routeHostHint = components.port.map { "\(host):\($0)" } ?? host
        return .valid(buildValidatedPayload(
            rawPayload: trimmed,
            scheme: "https",
            routePreview: parsedPenRoute ?? inferStrictRoute(forEndpointHost: routeHostHint),
            canonicalDeduplicationInput: penValue.map { "pen:\($0)" } ?? trimmed,
            queryItems: queryItems
        ))
    }

    private struct PenValidationError: Error { let reason: String }

    private static func decodePenRoute(
        _ base64URL: String,
        allowedPenRelays: [String],
        now: Date
    ) -> Result<PairingRoutePreview, PenValidationError> {
        guard !base64URL.isEmpty,
              base64URL.count % 4 != 1,
              base64URL.unicodeScalars.allSatisfy({ base64URLCharacters.contains($0) }) else {
            return .failure(PenValidationError(reason: GoatL10n.sourceText("Pairing QR payload is not valid base64url.")))
        }
        let timestamp = now.timeIntervalSince1970
        guard timestamp.isFinite, timestamp <= Double(Int64.max / 2) else {
            return .failure(PenValidationError(reason: GoatL10n.sourceText("Pairing QR code has expired.")))
        }
        let nowSeconds = timestamp <= 0 ? Int64(0) : Int64(ceil(timestamp))
        let parsed: ParsedPairingInput
        do {
            parsed = try PairingLinkParser.parse(
                base64URL,
                compiledRelays: allowedPenRelays,
                nowUnixSeconds: nowSeconds,
                allowRawQrBase64: true
            )
        } catch {
            // Fixed constant error text only — NEVER forward untrusted relays or direct IPs from parser errors.
            let description = error.englishDescription.lowercased()
            if description.contains("has expired") {
                return .failure(PenValidationError(reason: GoatL10n.sourceText("Pairing QR code has expired.")))
            }
            return .failure(PenValidationError(reason: GoatL10n.sourceText("Pairing QR payload contains an invalid or disallowed Pen invite.")))
        }
        // Text that is too short for an invite comes back as a manual code.
        guard case .penQR(let invite) = parsed else {
            return .failure(PenValidationError(reason: GoatL10n.sourceText("Pairing QR payload contains an invalid or disallowed Pen invite.")))
        }
        guard !invite.relays.isEmpty || !invite.direct.isEmpty else {
            return .failure(PenValidationError(reason: GoatL10n.sourceText("Pairing QR names neither relays nor direct addresses.")))
        }
        let detailText = switch invite.routeKind {
        case .tailscaleDirect: "Direct encrypted peer route over Tailscale"
        case .directLAN: "Low-latency local network route"
        case .penRelay: "End-to-end encrypted Pen 2 relay fallback"
        }
        return .success(PairingRoutePreview(routeKind: invite.routeKind, detailText: detailText))
    }

    private static func hasNonEmptyCredentialParam(_ queryItems: [URLQueryItem]) -> Bool {
        queryItems.contains { item in
            pairingCredentialKeys.contains(item.name.lowercased())
                && !(item.value?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        }
    }

    private static func validateExplicitCredentialParams(_ queryItems: [URLQueryItem]) -> String? {
        var seen: Set<String> = []
        for item in queryItems {
            let key = item.name.lowercased()
            guard pairingCredentialKeys.contains(key) else { continue }
            guard seen.insert(key).inserted else {
                return GoatL10n.sourceText("Pairing QR link contains duplicate credential parameters.")
            }
            guard let value = item.value,
                  !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  !value.contains(where: { $0.isWhitespace }) else {
                return GoatL10n.sourceText("Pairing QR link contains an empty or malformed credential parameter.")
            }
            if key == "pen" {
                let isBase64URL = value.unicodeScalars.allSatisfy { base64URLCharacters.contains($0) }
                if !isBase64URL || value.count > penBase64URLMaxChars || value.count % 4 == 1 {
                    return GoatL10n.sourceText("Pairing QR payload contains an invalid Pen invite payload.")
                }
            }
        }
        return nil
    }

    private static func queryItemValue(named name: String, in items: [URLQueryItem]) -> String? {
        items.first { $0.name.caseInsensitiveCompare(name) == .orderedSame }?.value
    }

    private static func containsControlCharacters(_ value: String) -> Bool {
        value.unicodeScalars.contains { $0.value < 0x20 || $0.value == 0x7F }
    }

    private static func containsPercentEncodedControlCharacters(_ value: String) -> Bool {
        let utf8 = Array(value.utf8)
        var i = 0
        while i + 2 < utf8.count {
            if utf8[i] == UInt8(ascii: "%"),
               let hi = hexNibble(utf8[i + 1]),
               let lo = hexNibble(utf8[i + 2]) {
                let decoded = (hi << 4) | lo
                if decoded < 0x20 || decoded == 0x7F { return true }
                i += 3
                continue
            }
            i += 1
        }
        return false
    }

    private static func hexNibble(_ byte: UInt8) -> UInt8? {
        switch byte {
        case UInt8(ascii: "0")...UInt8(ascii: "9"): return byte - UInt8(ascii: "0")
        case UInt8(ascii: "a")...UInt8(ascii: "f"): return byte - UInt8(ascii: "a") + 10
        case UInt8(ascii: "A")...UInt8(ascii: "F"): return byte - UInt8(ascii: "A") + 10
        default: return nil
        }
    }

    private static func isValidPairingEndpointHost(_ rawHost: String) -> Bool {
        let trimmed = rawHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 255,
              trimmed.unicodeScalars.allSatisfy({ hostCharacters.contains($0) }) else { return false }
        let hostOnly = stripPort(from: trimmed)
        guard !hostOnly.isEmpty, !hostOnly.hasPrefix("."), !hostOnly.hasSuffix("."), !hostOnly.contains("..") else {
            return false
        }
        if let port = extractPort(from: trimmed), !(1...65535).contains(port) { return false }
        return true
    }

    private static func stripPort(from endpoint: String) -> String {
        if endpoint.hasPrefix("["), let close = endpoint.firstIndex(of: "]") {
            return String(endpoint[endpoint.index(after: endpoint.startIndex)..<close]).lowercased()
        }
        if let colon = endpoint.lastIndex(of: ":"), endpoint.firstIndex(of: ":") == colon {
            return String(endpoint[..<colon]).lowercased()
        }
        return endpoint.lowercased()
    }

    private static func extractPort(from endpoint: String) -> Int? {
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

    private static func inferStrictRoute(forEndpointHost rawEndpoint: String?) -> PairingRoutePreview {
        guard let rawEndpoint, !rawEndpoint.isEmpty else {
            return PairingRoutePreview(routeKind: .penRelay, detailText: "End-to-end encrypted Pen 2 relay fallback")
        }
        let host = stripPort(from: rawEndpoint)
        if TailnetHost.isTailnet(host) || TailnetHost.isSharedAddressSpace(host) {
            return PairingRoutePreview(routeKind: .tailscaleDirect, detailText: "Direct encrypted peer route over Tailscale")
        }
        if host == "localhost" || host.hasSuffix(".local") || TailnetHost.isPrivateLANIPv4(host) {
            return PairingRoutePreview(routeKind: .directLAN, detailText: "Low-latency local network route")
        }
        return PairingRoutePreview(routeKind: .penRelay, detailText: "End-to-end encrypted Pen 2 relay fallback")
    }

    private static func isTrustedPairingHost(_ host: String, additionalAllowedHTTPSHosts: Set<String>) -> Bool {
        if additionalAllowedHTTPSHosts.contains(host) { return true }
        if defaultAllowedHTTPSDomains.contains(where: { host == $0 || host.hasSuffix(".\($0)") }) { return true }
        if host == "localhost" || host.hasSuffix(".local") || TailnetHost.isTailnet(host) { return true }
        return TailnetHost.isPrivateLANIPv4(host) || TailnetHost.isSharedAddressSpace(host)
    }

    private static func buildValidatedPayload(
        rawPayload: String,
        scheme: String,
        routePreview: PairingRoutePreview,
        canonicalDeduplicationInput: String,
        queryItems: [URLQueryItem]
    ) -> ValidatedQRPairingPayload {
        let digest = SHA256.hash(data: Data(canonicalDeduplicationInput.utf8))
        let fingerprint = digest.prefix(16).map { String(format: "%02x", $0) }.joined()
        let knownKeys = Array(
            Set(queryItems.map { $0.name.lowercased() }.filter { knownDiagnosticQueryKeys.contains($0) })
        ).sorted()
        let unrecognizedCount = queryItems.filter { !knownDiagnosticQueryKeys.contains($0.name.lowercased()) }.count
        let knownDescriptor = knownKeys.isEmpty ? "none" : knownKeys.joined(separator: ",")
        let rawSummary = "scheme=\(scheme) route=\(routePreview.routeKind.rawValue) knownKeys=[\(knownDescriptor)] extraParams=\(unrecognizedCount) payload=\(DiagnosticsRedactor.redactionMarker)"
        return ValidatedQRPairingPayload(
            rawPayload: rawPayload,
            scheme: scheme,
            routePreview: routePreview,
            deduplicationKey: fingerprint,
            redactedSummary: DiagnosticsRedactor.redact(rawSummary)
        )
    }
}
