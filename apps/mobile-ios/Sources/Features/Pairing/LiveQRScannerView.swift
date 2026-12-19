import CryptoKit
import Foundation
import SwiftUI
#if canImport(AVFoundation)
@preconcurrency import AVFoundation
#endif
#if canImport(UIKit) && !os(macOS)
import UIKit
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
    private static let penEnvelopeHeaderBytes: Int = 86
    private static let penBase64URLMaxChars: Int = ((penEnvelopeV2MaxBytes * 4) + 2) / 3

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

    private static let pairingCredentialKeys: Set<String> = [
        "pen",
        "token",
        "code",
        "pairing_token",
    ]

    private static let knownDiagnosticQueryKeys: Set<String> = [
        "pen",
        "host",
        "token",
        "code",
        "pairing_token",
        "relay",
        "channel",
    ]

    private static let base64URLCharacters = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-"
    )

    private static let hostCharacters = CharacterSet(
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

    private static func normalizedAllowedRelaySet(
        explicit: Set<String>?,
        channel: GoatPenChannel
    ) -> Set<String> {
        let source = explicit ?? compiledRelayOrigins(for: channel)
        return Set(source.compactMap { normalizedPenRelayOrigin($0) })
    }

    private static func validateGoatScheme(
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

    private static func validateHTTPSPairingLink(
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

    private static func validateDecodedQuerySafety(_ queryItems: [URLQueryItem]) -> String? {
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

    private static func validateExplicitCredentialParams(_ queryItems: [URLQueryItem]) -> String? {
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

    private struct PenEnvelopeValidationFailure: Error {
        let reason: String
    }

    private struct DecodedPenEnvelopeSummary {
        let routePreview: PairingRoutePreview
    }

    /// Decodes and validates a Pen pairing binary envelope against `packages/pen-protocol/src/client/pairing.ts:273-364`.
    private static func decodeAndValidatePenEnvelope(
        _ base64URL: String,
        allowedPenRelays: Set<String>,
        now: Date
    ) -> Result<DecodedPenEnvelopeSummary, PenEnvelopeValidationFailure> {
        guard let data = decodeUnpaddedBase64URL(base64URL) else {
            return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR payload is not valid base64url."))
        }
        let bytes = Array(data)
        guard bytes.count >= penEnvelopeMinBytes, bytes.count <= penEnvelopeV2MaxBytes else {
            return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR envelope must be 88 to 293 bytes."))
        }

        let version = bytes[0]
        guard version == 1 || version == 2 else {
            return .failure(PenEnvelopeValidationFailure(reason: "Unsupported pairing QR version."))
        }
        if version == 1 && bytes.count > penEnvelopeV1MaxBytes {
            return .failure(PenEnvelopeValidationFailure(reason: "Version 1 pairing QR envelope exceeds 216 bytes."))
        }

        // Bytes 17..<49: 32-byte server Noise static public key (must not be all zeros).
        let serverNoisePub = bytes[17..<49]
        guard !serverNoisePub.allSatisfy({ $0 == 0 }) else {
            return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR carries a zero server key."))
        }

        // Bytes 81..<85: big-endian UInt32 expiresAt (Unix seconds) with 60s skew tolerance (pairing.ts:309, 361-362).
        let expiresAtSeconds = (UInt32(bytes[81]) << 24)
            | (UInt32(bytes[82]) << 16)
            | (UInt32(bytes[83]) << 8)
            | UInt32(bytes[84])
        guard now.timeIntervalSince1970 <= Double(expiresAtSeconds) + penEnvelopeExpirySkewSeconds else {
            return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR code has expired."))
        }

        let relayCount = Int(bytes[85])
        guard relayCount <= 2, !(version == 1 && relayCount < 1) else {
            return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR has an invalid relay count."))
        }

        var at = penEnvelopeHeaderBytes
        var seenRelays: Set<String> = []
        for _ in 0..<relayCount {
            guard at < bytes.count else {
                return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR ends inside relay list."))
            }
            let length = Int(bytes[at])
            guard (1...64).contains(length), at + 1 + length <= bytes.count else {
                return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR contains an invalid relay length."))
            }
            let rawSlice = bytes[(at + 1)..<(at + 1 + length)]
            at += 1 + length
            guard rawSlice.allSatisfy({ (0x21...0x7E).contains($0) }),
                  let relayText = String(bytes: rawSlice, encoding: .ascii),
                  let normalizedOrigin = normalizedPenRelayOrigin(relayText) else {
                return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR contains an invalid relay URL."))
            }
            guard seenRelays.insert(normalizedOrigin).inserted else {
                return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR names a duplicate relay."))
            }
            guard allowedPenRelays.contains(normalizedOrigin) else {
                return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR names a relay not allowed for this build."))
            }
        }

        var directHasTailscale = false
        var directHasLAN = false
        if version == 2 {
            guard at < bytes.count else {
                return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR ends before direct address count."))
            }
            let directCount = Int(bytes[at])
            at += 1
            guard directCount <= penEnvelopeMaxDirectAddresses else {
                return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR exceeds maximum direct addresses."))
            }
            guard relayCount > 0 || directCount > 0 else {
                return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR names neither relays nor direct addresses."))
            }

            var seenDirect: Set<String> = []
            for _ in 0..<directCount {
                guard at < bytes.count else {
                    return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR ends inside direct address."))
                }
                let family = bytes[at]
                guard family == 4 || family == 6 else {
                    return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR direct address has invalid IP family."))
                }
                let addrLength = family == 4 ? 4 : 16
                guard at + 1 + addrLength + 2 <= bytes.count else {
                    return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR ends inside direct address."))
                }
                let ipBytes = Array(bytes[(at + 1)..<(at + 1 + addrLength)])
                let port = (UInt16(bytes[at + 1 + addrLength]) << 8) | UInt16(bytes[at + 1 + addrLength + 1])
                at += 1 + addrLength + 2
                guard port > 0 else {
                    return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR direct address has port 0."))
                }
                guard let routeClass = classifyAllowedPenDirectIP(family: family, bytes: ipBytes) else {
                    return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR direct address is not a private or Tailscale IP."))
                }
                let directKey = "\(family):\(ipBytes.map { String(format: "%02x", $0) }.joined()):\(port)"
                guard seenDirect.insert(directKey).inserted else {
                    return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR names a duplicate direct address."))
                }
                if routeClass == .tailscaleDirect {
                    directHasTailscale = true
                } else {
                    directHasLAN = true
                }
            }
        }

        guard at == bytes.count else {
            return .failure(PenEnvelopeValidationFailure(reason: "Pairing QR contains unexpected trailing bytes."))
        }

        let routePreview: PairingRoutePreview
        if directHasTailscale {
            routePreview = PairingRoutePreview(
                routeKind: .tailscaleDirect,
                detailText: "Direct encrypted peer route over Tailscale"
            )
        } else if directHasLAN {
            routePreview = PairingRoutePreview(
                routeKind: .directLAN,
                detailText: "Low-latency local network route"
            )
        } else {
            routePreview = PairingRoutePreview(
                routeKind: .penRelay,
                detailText: "End-to-end encrypted Pen 2 relay fallback"
            )
        }
        return .success(DecodedPenEnvelopeSummary(routePreview: routePreview))
    }

    private static func decodeUnpaddedBase64URL(_ text: String) -> Data? {
        guard !text.isEmpty, text.count % 4 != 1 else { return nil }
        guard text.unicodeScalars.allSatisfy({ base64URLCharacters.contains($0) }) else { return nil }
        var standard = text
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let remainder = standard.count % 4
        if remainder > 0 {
            standard += String(repeating: "=", count: 4 - remainder)
        }
        return Data(base64Encoded: standard)
    }

    private static func normalizedPenRelayOrigin(_ rawURL: String) -> String? {
        guard let components = URLComponents(string: rawURL),
              let scheme = components.scheme?.lowercased(),
              scheme == "https" || scheme == "wss",
              let host = components.host?.lowercased(),
              !host.isEmpty,
              components.user == nil,
              components.password == nil,
              components.query == nil,
              components.fragment == nil,
              components.path.isEmpty || components.path == "/" else {
            return nil
        }
        if let port = components.port, port != 443 {
            return nil
        }
        return "wss://\(host)"
    }

    private static func classifyAllowedPenDirectIP(family: UInt8, bytes: [UInt8]) -> ConnectionRouteKind? {
        if family == 4 && bytes.count == 4 {
            let b0 = bytes[0]
            let b1 = bytes[1]
            if b0 == 100 && (64...127).contains(b1) {
                return .tailscaleDirect
            }
            if b0 == 10 || (b0 == 192 && b1 == 168) || (b0 == 172 && (16...31).contains(b1)) {
                return .directLAN
            }
            return nil
        }
        if family == 6 && bytes.count == 16 {
            // Unique local IPv6 fc00::/7; Tailscale IPv6 uses fd7a:115c:a1e0::/48.
            guard (bytes[0] & 0xFE) == 0xFC else { return nil }
            if bytes[0] == 0xFD && bytes[1] == 0x7A && bytes[2] == 0x11 && bytes[3] == 0x5C && bytes[4] == 0xA1 && bytes[5] == 0xE0 {
                return .tailscaleDirect
            }
            return .directLAN
        }
        return nil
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

        // Strictly allowlist fixed schema key names only — NEVER echo arbitrary query names!
        let knownKeys = Array(
            Set(queryItems.map { $0.name.lowercased() }.filter { knownDiagnosticQueryKeys.contains($0) })
        ).sorted()
        let unrecognizedCount = queryItems.filter { !knownDiagnosticQueryKeys.contains($0.name.lowercased()) }.count
        let knownDescriptor = knownKeys.isEmpty ? "none" : knownKeys.joined(separator: ",")
        let rawSummary = "scheme=\(scheme) route=\(routePreview.routeKind.rawValue) knownKeys=[\(knownDescriptor)] extraParams=\(unrecognizedCount) payload=\(DiagnosticsRedactor.redactionMarker)"
        let safeSummary = DiagnosticsRedactor.redact(rawSummary)

        return ValidatedQRPairingPayload(
            rawPayload: rawPayload,
            scheme: scheme,
            routePreview: routePreview,
            deduplicationKey: fingerprint,
            redactedSummary: safeSummary
        )
    }

    private static func queryItemValue(named name: String, in items: [URLQueryItem]) -> String? {
        items.first { $0.name.caseInsensitiveCompare(name) == .orderedSame }?.value
    }

    private static func containsControlCharacters(_ value: String) -> Bool {
        value.unicodeScalars.contains { scalar in
            scalar.value < 0x20 || scalar.value == 0x7F
        }
    }

    private static func containsPercentEncodedControlCharacters(_ value: String) -> Bool {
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

    /// Strict host/IP-based route inference so substring spoofing (e.g. `100.attacker.com`) never misclassifies.
    private static func inferStrictRoute(forEndpointHost rawEndpoint: String?) -> PairingRoutePreview {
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

    private static func isTrustedPairingHost(_ host: String, additionalAllowedHTTPSHosts: Set<String>) -> Bool {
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

    private static func parseIPv4Octets(_ host: String) -> [Int]? {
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

    private static func isPrivateLANIPv4(_ host: String) -> Bool {
        guard let octets = parseIPv4Octets(host) else { return false }
        if octets[0] == 10 { return true }
        if octets[0] == 192 && octets[1] == 168 { return true }
        if octets[0] == 172 && (16...31).contains(octets[1]) { return true }
        if octets[0] == 127 { return true }
        return false
    }

    private static func isTailscaleIPv4(_ host: String) -> Bool {
        guard let octets = parseIPv4Octets(host) else { return false }
        return octets[0] == 100 && (64...127).contains(octets[1])
    }
}

/// Camera permission and hardware availability state for `LiveQRScannerView`.
public enum QRCameraPermissionState: String, Sendable, Equatable {
    case notDetermined
    case authorized
    case denied
    case restricted
    case unavailable

    public var requiresSettingsDeepLink: Bool {
        self == .denied || self == .restricted
    }

    public var prefersManualFallback: Bool {
        self == .unavailable || self == .denied || self == .restricted
    }
}

/// Outcome of feeding a decoded QR string into `LiveQRScannerState`.
public enum QRScanDecision: Sendable, Equatable {
    case accepted(ValidatedQRPairingPayload)
    case ignoredAlreadyLatched
    case ignoredDuplicate
    case rejected(String)
}

/// Pure single-fire scan latch and duplicate frame deduplicator for live QR camera scanning.
public struct LiveQRScannerState: Sendable, Equatable {
    public let cooldownInterval: TimeInterval
    public let allowedSchemes: Set<String>
    public let allowedHTTPSHosts: Set<String>
    public let penChannel: GoatPenChannel
    public let allowedPenRelays: Set<String>?

    public private(set) var isLatched: Bool = false
    public private(set) var lastAcceptedFingerprint: String?
    public private(set) var lastAcceptedAt: Date?
    public private(set) var lastAcceptedSummary: String?
    public private(set) var lastRejectionReason: String?
    public private(set) var acceptedCount: Int = 0
    public private(set) var ignoredDuplicateCount: Int = 0

    public init(
        cooldownInterval: TimeInterval = 2.5,
        allowedSchemes: Set<String> = [],
        allowedHTTPSHosts: Set<String> = [],
        penChannel: GoatPenChannel = .release,
        allowedPenRelays: Set<String>? = nil
    ) {
        self.cooldownInterval = max(0, cooldownInterval)
        self.allowedSchemes = allowedSchemes
        self.allowedHTTPSHosts = allowedHTTPSHosts
        self.penChannel = penChannel
        self.allowedPenRelays = allowedPenRelays
    }

    public mutating func processScannedString(_ rawValue: String, now: Date = Date()) -> QRScanDecision {
        if isLatched {
            ignoredDuplicateCount += 1
            return .ignoredAlreadyLatched
        }

        switch QRPairingPayloadValidator.validate(
            rawValue,
            additionalAllowedSchemes: allowedSchemes,
            additionalAllowedHTTPSHosts: allowedHTTPSHosts,
            penChannel: penChannel,
            allowedPenRelays: allowedPenRelays,
            now: now
        ) {
        case .invalid(let reason):
            lastRejectionReason = reason
            return .rejected(reason)

        case .valid(let payload):
            if let previousKey = lastAcceptedFingerprint,
               previousKey == payload.deduplicationKey,
               let previousDate = lastAcceptedAt,
               now.timeIntervalSince(previousDate) < cooldownInterval {
                ignoredDuplicateCount += 1
                return .ignoredDuplicate
            }

            isLatched = true
            lastAcceptedFingerprint = payload.deduplicationKey
            lastAcceptedAt = now
            lastAcceptedSummary = payload.redactedSummary
            lastRejectionReason = nil
            acceptedCount += 1
            return .accepted(payload)
        }
    }

    /// Re-arms the scanner after a completed or dismissed pairing attempt.
    public mutating func armForRescan(clearHistory: Bool = false) {
        isLatched = false
        lastRejectionReason = nil
        if clearHistory {
            lastAcceptedFingerprint = nil
            lastAcceptedAt = nil
            lastAcceptedSummary = nil
        }
    }
}

/// Native iOS `AVCaptureSession` + `AVCaptureMetadataOutput` QR pairing scanner with:
/// - Fail-closed pairing URL validation & zero token logging
/// - Single-fire scan deduplication
/// - Info.plist `NSCameraUsageDescription` TCC crash guard (falls back gracefully when key is absent)
/// - Camera permission denied state with Settings deep-link
/// - Graceful Simulator / macOS fallback to paste/manual entry
/// - Crisp Recessed Precision monochrome corner brackets (`PHIL-01..07`)
public struct LiveQRScannerView: View {
    @Environment(\.goatPalette) private var palette
    private let obsidian = GoatColorPalette.dark

    public let identity: GoatAppIdentity
    public let onScannedPayload: (ValidatedQRPairingPayload) -> Void
    public let onRequestManualEntry: (() -> Void)?

    @State private var scannerState: LiveQRScannerState
    @State private var permissionState: QRCameraPermissionState
    @State private var manualFallbackInput: String = ""
    @State private var manualFallbackError: String?
    @State private var showManualFallbackEditor: Bool = false

    public init(
        identity: GoatAppIdentity = .current(),
        allowedHTTPSHosts: Set<String> = [],
        initialPermissionState: QRCameraPermissionState? = nil,
        onScannedPayload: @escaping (ValidatedQRPairingPayload) -> Void,
        onRequestManualEntry: (() -> Void)? = nil
    ) {
        self.identity = identity
        self.onScannedPayload = onScannedPayload
        self.onRequestManualEntry = onRequestManualEntry
        self._scannerState = State(
            initialValue: LiveQRScannerState(
                allowedSchemes: [identity.urlScheme],
                allowedHTTPSHosts: allowedHTTPSHosts,
                penChannel: identity.penChannel
            )
        )
        self._permissionState = State(
            initialValue: initialPermissionState ?? Self.resolveHardwarePermissionState()
        )
    }

    /// Checks whether `NSCameraUsageDescription` is present and non-empty in the app Info.plist.
    /// Prevents iOS TCC SIGABRT crashes when the host bundle has not yet declared camera usage.
    public nonisolated static func hasCameraUsageDescription(
        in infoDictionary: [String: Any]? = Bundle.main.infoDictionary
    ) -> Bool {
        guard let raw = infoDictionary?["NSCameraUsageDescription"] as? String else {
            return false
        }
        return !raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public var body: some View {
        let effectivePermission: QRCameraPermissionState =
            (permissionState == .authorized && !Self.hasCameraUsageDescription())
            ? .unavailable
            : permissionState

        VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
            if showManualFallbackEditor || effectivePermission == .unavailable {
                manualFallbackCard
            } else {
                switch effectivePermission {
                case .authorized:
                    liveScannerCard
                case .notDetermined:
                    permissionRequestCard
                case .denied, .restricted:
                    permissionDeniedCard
                case .unavailable:
                    manualFallbackCard
                }
            }
        }
        .task {
            if permissionState == .notDetermined {
                await requestCameraAccessIfSupported()
            }
        }
        #if canImport(UIKit) && !os(macOS)
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.willEnterForegroundNotification)) { _ in
            let refreshed = Self.resolveHardwarePermissionState()
            if refreshed != permissionState {
                permissionState = refreshed
            }
        }
        #endif
    }

    // MARK: - Live Viewfinder Card

    private var liveScannerCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            ZStack {
                #if canImport(UIKit) && canImport(AVFoundation) && !os(macOS)
                QRCapturePreviewRepresentable(isRunning: !scannerState.isLatched) { raw in
                    handleCameraScan(raw)
                }
                #else
                obsidian.screen.color
                #endif

                QRViewfinderBracketOverlay(isCaptured: scannerState.isLatched)
            }
            .frame(maxWidth: .infinity)
            .frame(height: 280)
            .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(scannerState.isLatched ? "Pairing QR code captured" : "QR code camera viewfinder")

            if scannerState.isLatched {
                HStack(spacing: 10) {
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(palette.statusOnline.color)
                    Text("Pairing QR captured")
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                    GoatSecondaryButton("Scan again", systemImage: "qrcode.viewfinder") {
                        scannerState.armForRescan()
                    }
                }
            } else if let rejection = scannerState.lastRejectionReason {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.circle")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.danger.color)
                    Text(rejection)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                }
            } else {
                Text("Align the desktop pairing QR from Settings -> Mobile Pairing inside the frame.")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            HStack {
                GoatSecondaryButton(
                    "Paste pairing link instead",
                    systemImage: "keyboard",
                    isFullWidth: true
                ) {
                    if let onRequestManualEntry {
                        onRequestManualEntry()
                    } else {
                        showManualFallbackEditor = true
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
    }

    // MARK: - Permission States

    private var permissionRequestCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: "camera.viewfinder")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                Text("Camera access needed for QR pairing")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
            }
            Text("GOAT 2 uses the camera solely to read one-time pairing links. Scanned tokens are never logged.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            HStack(spacing: 10) {
                GoatPrimaryButton("Allow camera", systemImage: "camera", isFullWidth: true) {
                    Task { await requestCameraAccessIfSupported() }
                }
                GoatSecondaryButton("Manual entry") {
                    if let onRequestManualEntry {
                        onRequestManualEntry()
                    } else {
                        showManualFallbackEditor = true
                    }
                }
            }
        }
        .padding(18)
        .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
    }

    private var permissionDeniedCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: "camera.fill")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(palette.warning.color)
                Text("Camera access is turned off")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
            }
            Text("Enable Camera permission in iOS Settings to scan pairing QR codes, or paste your pairing link below.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            HStack(spacing: 10) {
                GoatPrimaryButton("Open Settings", systemImage: "gear", isFullWidth: true) {
                    openSystemSettings()
                }
                GoatSecondaryButton("Paste link") {
                    if let onRequestManualEntry {
                        onRequestManualEntry()
                    } else {
                        showManualFallbackEditor = true
                    }
                }
            }
        }
        .padding(18)
        .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
    }

    // MARK: - Simulator / macOS Graceful Fallback

    private var manualFallbackCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: "qrcode")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                Text(permissionState == .unavailable ? "Camera unavailable — paste pairing link" : "Enter pairing link")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
            }

            Text("Copy the pairing URL from Settings -> Mobile Pairing on your computer. Tokens stay redacted in logs.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            TextField("\(identity.urlScheme)://pair?pen=...", text: $manualFallbackInput)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .padding(12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .onChange(of: manualFallbackInput) { _, _ in
                    manualFallbackError = nil
                    if scannerState.isLatched {
                        scannerState.armForRescan()
                    }
                }
                .accessibilityLabel("Pairing link input")

            if let manualFallbackError {
                Text(manualFallbackError)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }

            HStack(spacing: 10) {
                GoatPrimaryButton(
                    scannerState.isLatched ? "Pairing link captured" : "Verify pairing link",
                    systemImage: "checkmark",
                    isFullWidth: true,
                    isDisabled: scannerState.isLatched || manualFallbackInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                ) {
                    submitManualFallback()
                }
                if permissionState == .authorized {
                    GoatSecondaryButton("Camera") {
                        showManualFallbackEditor = false
                        manualFallbackError = nil
                    }
                }
            }
        }
        .padding(18)
        .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
    }

    // MARK: - Actions

    private func handleCameraScan(_ raw: String) {
        switch scannerState.processScannedString(raw) {
        case .accepted(let payload):
            onScannedPayload(payload)
        case .ignoredAlreadyLatched, .ignoredDuplicate, .rejected:
            break
        }
    }

    private func submitManualFallback() {
        switch scannerState.processScannedString(manualFallbackInput) {
        case .accepted(let payload):
            manualFallbackError = nil
            onScannedPayload(payload)
        case .rejected(let reason):
            manualFallbackError = reason
        case .ignoredAlreadyLatched, .ignoredDuplicate:
            break
        }
    }

    private func requestCameraAccessIfSupported() async {
        #if canImport(UIKit) && canImport(AVFoundation) && !os(macOS)
        #if targetEnvironment(simulator)
        permissionState = .unavailable
        #else
        guard Self.hasCameraUsageDescription(),
              AVCaptureDevice.default(for: .video) != nil else {
            permissionState = .unavailable
            return
        }
        let granted = await AVCaptureDevice.requestAccess(for: .video)
        permissionState = granted ? .authorized : .denied
        #endif
        #else
        permissionState = .unavailable
        #endif
    }

    private func openSystemSettings() {
        #if canImport(UIKit) && !os(macOS)
        guard let url = URL(string: UIApplication.openSettingsURLString) else { return }
        UIApplication.shared.open(url)
        #endif
    }

    public nonisolated static func resolveHardwarePermissionState(
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary
    ) -> QRCameraPermissionState {
        #if canImport(UIKit) && canImport(AVFoundation) && !os(macOS)
        #if targetEnvironment(simulator)
        return .unavailable
        #else
        guard hasCameraUsageDescription(in: infoDictionary),
              AVCaptureDevice.default(for: .video) != nil else {
            return .unavailable
        }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            return .authorized
        case .notDetermined:
            return .notDetermined
        case .denied:
            return .denied
        case .restricted:
            return .restricted
        @unknown default:
            return .denied
        }
        #endif
        #else
        return .unavailable
        #endif
    }
}

public typealias LiveQRScanner = LiveQRScannerView

/// Crisp monochrome corner-bracket viewfinder overlay (`PHIL-03` Tactile Monochrome, zero glow/gradients).
private struct QRViewfinderBracketOverlay: View {
    private let obsidian = GoatColorPalette.dark
    let isCaptured: Bool

    var body: some View {
        GeometryReader { proxy in
            let side = min(proxy.size.width, proxy.size.height) * 0.68
            let bracketColor = isCaptured ? obsidian.statusOnline.color : obsidian.foreground.color

            ZStack {
                obsidian.screen.color.opacity(0.45)
                    .mask(
                        Rectangle()
                            .overlay(
                                RoundedRectangle(cornerRadius: 18, style: .continuous)
                                    .frame(width: side, height: side)
                                    .blendMode(.destinationOut)
                            )
                            .compositingGroup()
                    )

                QRCornerBracketsShape(cornerLength: 24, cornerRadius: 16)
                    .stroke(
                        bracketColor,
                        style: StrokeStyle(lineWidth: 2.5, lineCap: .round, lineJoin: .round)
                    )
                    .frame(width: side, height: side)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .allowsHitTesting(false)
    }
}

private struct QRCornerBracketsShape: Shape {
    let cornerLength: CGFloat
    let cornerRadius: CGFloat

    func path(in rect: CGRect) -> Path {
        var path = Path()
        let r = min(cornerRadius, rect.width / 4, rect.height / 4)
        let l = min(cornerLength, rect.width / 3, rect.height / 3)

        // Top-left
        path.move(to: CGPoint(x: rect.minX, y: rect.minY + l))
        path.addLine(to: CGPoint(x: rect.minX, y: rect.minY + r))
        path.addQuadCurve(
            to: CGPoint(x: rect.minX + r, y: rect.minY),
            control: CGPoint(x: rect.minX, y: rect.minY)
        )
        path.addLine(to: CGPoint(x: rect.minX + l, y: rect.minY))

        // Top-right
        path.move(to: CGPoint(x: rect.maxX - l, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX - r, y: rect.minY))
        path.addQuadCurve(
            to: CGPoint(x: rect.maxX, y: rect.minY + r),
            control: CGPoint(x: rect.maxX, y: rect.minY)
        )
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.minY + l))

        // Bottom-right
        path.move(to: CGPoint(x: rect.maxX, y: rect.maxY - l))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY - r))
        path.addQuadCurve(
            to: CGPoint(x: rect.maxX - r, y: rect.maxY),
            control: CGPoint(x: rect.maxX, y: rect.maxY)
        )
        path.addLine(to: CGPoint(x: rect.maxX - l, y: rect.maxY))

        // Bottom-left
        path.move(to: CGPoint(x: rect.minX + l, y: rect.maxY))
        path.addLine(to: CGPoint(x: rect.minX + r, y: rect.maxY))
        path.addQuadCurve(
            to: CGPoint(x: rect.minX, y: rect.maxY - r),
            control: CGPoint(x: rect.minX, y: rect.maxY)
        )
        path.addLine(to: CGPoint(x: rect.minX, y: rect.maxY - l))

        return path
    }
}

#if canImport(UIKit) && canImport(AVFoundation) && !os(macOS)
private struct QRCapturePreviewRepresentable: UIViewRepresentable {
    let isRunning: Bool
    let onDetectedQRCode: @MainActor (String) -> Void

    func makeCoordinator() -> Coordinator {
        Coordinator(onDetectedQRCode: onDetectedQRCode)
    }

    func makeUIView(context: Context) -> QRCaptureContainerView {
        let view = QRCaptureContainerView()
        context.coordinator.attachPreview(to: view)
        context.coordinator.configureSession()
        context.coordinator.setRunning(isRunning)
        return view
    }

    func updateUIView(_ uiView: QRCaptureContainerView, context: Context) {
        context.coordinator.onDetectedQRCode = onDetectedQRCode
        context.coordinator.setRunning(isRunning)
    }

    static func dismantleUIView(_ uiView: QRCaptureContainerView, coordinator: Coordinator) {
        coordinator.stopAndTearDown()
    }

    final class Coordinator: NSObject, AVCaptureMetadataOutputObjectsDelegate, @unchecked Sendable {
        private let session = AVCaptureSession()
        private let sessionQueue = DispatchQueue(label: "si.goat.goat2.qr-capture-session", qos: .userInitiated)
        private let lock = NSLock()
        private var isConfigured = false
        private var isActive = true
        private var metadataOutput: AVCaptureMetadataOutput?
        private var _onDetectedQRCode: @MainActor (String) -> Void

        var onDetectedQRCode: @MainActor (String) -> Void {
            get { lock.withLock { _onDetectedQRCode } }
            set { lock.withLock { _onDetectedQRCode = newValue } }
        }

        private var isStillActive: Bool {
            lock.withLock { isActive }
        }

        init(onDetectedQRCode: @escaping @MainActor (String) -> Void) {
            self._onDetectedQRCode = onDetectedQRCode
            super.init()
        }

        @MainActor
        func attachPreview(to container: QRCaptureContainerView) {
            container.attachSession(session)
        }

        func configureSession() {
            sessionQueue.async { [weak self] in
                self?.configureSessionOnQueue()
            }
        }

        private func configureSessionOnQueue() {
            let shouldConfigure = lock.withLock { () -> Bool in
                guard !isConfigured, isActive else { return false }
                isConfigured = true
                return true
            }
            guard shouldConfigure else { return }

            session.beginConfiguration()
            defer { session.commitConfiguration() }

            guard LiveQRScannerView.hasCameraUsageDescription(),
                  let device = AVCaptureDevice.default(for: .video),
                  let input = try? AVCaptureDeviceInput(device: device),
                  session.canAddInput(input) else {
                return
            }
            session.addInput(input)

            let output = AVCaptureMetadataOutput()
            guard session.canAddOutput(output) else { return }
            session.addOutput(output)
            output.setMetadataObjectsDelegate(self, queue: sessionQueue)
            if output.availableMetadataObjectTypes.contains(.qr) {
                output.metadataObjectTypes = [.qr]
            }
            lock.withLock {
                metadataOutput = output
            }
        }

        func setRunning(_ shouldRun: Bool) {
            sessionQueue.async { [weak self] in
                self?.setRunningOnQueue(shouldRun)
            }
        }

        private func setRunningOnQueue(_ shouldRun: Bool) {
            if shouldRun && isStillActive {
                if !session.isRunning {
                    session.startRunning()
                }
            } else if session.isRunning {
                session.stopRunning()
            }
        }

        func stopAndTearDown() {
            lock.withLock {
                isActive = false
            }
            sessionQueue.async {
                self.performTeardownOnQueue()
            }
        }

        private func performTeardownOnQueue() {
            let output = lock.withLock { () -> AVCaptureMetadataOutput? in
                let current = metadataOutput
                metadataOutput = nil
                return current
            }
            output?.setMetadataObjectsDelegate(nil, queue: nil)
            if session.isRunning {
                session.stopRunning()
            }
        }

        func metadataOutput(
            _ output: AVCaptureMetadataOutput,
            didOutput metadataObjects: [AVMetadataObject],
            from connection: AVCaptureConnection
        ) {
            guard isStillActive else { return }
            guard let readable = metadataObjects.first as? AVMetadataMachineReadableCodeObject,
                  readable.type == .qr,
                  let stringValue = readable.stringValue,
                  !stringValue.isEmpty else {
                return
            }
            Task { @MainActor [weak self] in
                guard let self, self.isStillActive else { return }
                self.onDetectedQRCode(stringValue)
            }
        }
    }
}

private final class QRCaptureContainerView: UIView {
    override class var layerClass: AnyClass {
        AVCaptureVideoPreviewLayer.self
    }

    private var previewLayer: AVCaptureVideoPreviewLayer? {
        layer as? AVCaptureVideoPreviewLayer
    }

    func attachSession(_ session: AVCaptureSession) {
        backgroundColor = UIColor(red: 0x0B / 255.0, green: 0x0B / 255.0, blue: 0x0D / 255.0, alpha: 1.0)
        previewLayer?.session = session
        previewLayer?.videoGravity = .resizeAspectFill
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        previewLayer?.frame = bounds
    }
}
#endif
