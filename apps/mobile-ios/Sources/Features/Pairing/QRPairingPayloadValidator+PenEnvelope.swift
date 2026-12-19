import CryptoKit
import Foundation

/// Pen invite envelope checks of the QR pairing validator (split from LiveQRScannerView.swift, no behavior change).
extension QRPairingPayloadValidator {
    struct PenEnvelopeValidationFailure: Error {
        let reason: String
    }

    struct DecodedPenEnvelopeSummary {
        let routePreview: PairingRoutePreview
    }

    /// Decodes and validates a Pen pairing binary envelope against `packages/pen-protocol/src/client/pairing.ts:273-364`.
    static func decodeAndValidatePenEnvelope(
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

    static func decodeUnpaddedBase64URL(_ text: String) -> Data? {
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

    static func normalizedPenRelayOrigin(_ rawURL: String) -> String? {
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

    static func classifyAllowedPenDirectIP(family: UInt8, bytes: [UInt8]) -> ConnectionRouteKind? {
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

    static func buildValidatedPayload(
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

}

