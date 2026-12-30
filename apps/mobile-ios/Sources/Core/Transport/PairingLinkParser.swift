import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The invite of a Pen pairing QR, v1 or v2.
public struct ParsedPenQrPayload: Sendable, Equatable, Hashable {
    public let version: Int
    public let nodeID: String
    public let serverNoisePubB64: String
    public let secretB64: String
    public let expiresAtUnixSeconds: UInt32
    public let relays: [String]
    public let direct: [String]
    public let routeKind: ConnectionRouteKind

    public init(
        version: Int,
        nodeID: String,
        serverNoisePubB64: String,
        secretB64: String,
        expiresAtUnixSeconds: UInt32,
        relays: [String],
        direct: [String],
        routeKind: ConnectionRouteKind = .penRelay
    ) {
        self.version = version
        self.nodeID = nodeID
        self.serverNoisePubB64 = serverNoisePubB64
        self.secretB64 = secretB64
        self.expiresAtUnixSeconds = expiresAtUnixSeconds
        self.relays = relays
        self.direct = direct
        self.routeKind = routeKind
    }
}

/// Validated pairing payload parsed from a QR scan, deep link, or manual pairing code.
public enum ParsedPairingInput: Sendable, Equatable, Hashable {
    case penQR(ParsedPenQrPayload)
    case pairingURI(targetURL: String, token: String?)
    case manualCode(code: String)
}

/// Pairing links, invites and codes, read only by Rust (`link_parser.rs`). A build without the core refuses every input.
public enum PairingLinkParser {
    public static let defaultPenRelays: [String] = [
        "wss://158-180-76-7.sslip.io",
        "wss://goat2-pen-relay.pos090001.workers.dev",
        "wss://pen-relay.pos090001.workers.dev",
    ]

    /// The app schemes that deep links and scans route to pairing.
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

    /// A pasted link may end in a line break, which Rust would refuse as a control character.
    public static func parse(
        _ raw: String,
        compiledRelays: [String] = defaultPenRelays,
        nowUnixSeconds: Int64 = Int64(Date().timeIntervalSince1970),
        allowRawQrBase64: Bool = false
    ) throws -> ParsedPairingInput {
        #if canImport(GoatClientCore)
        let options: [String: Any] = [
            "compiledRelays": compiledRelays, "nowUnixSeconds": nowUnixSeconds, "allowRawQrBase64": allowRawQrBase64,
        ]
        do {
            return try decode(GoatClientCore.parsePairingLinkJson(
                rawInput: raw.trimmingCharacters(in: .whitespacesAndNewlines),
                optionsJson: LiveGoatCoreClientProjections.encodeJSON(options)
            ))
        } catch PenServiceError.Failed(_, let detail) {
            throw GoatCoreError.invalidPairingInput(reason: detail)
        }
        #else
        throw GoatCoreError.invalidPairingInput(reason: "Pairing links need the Rust core.")
        #endif
    }

    public static func tryParse(_ raw: String) -> ParsedPairingInput? { try? parse(raw) }

    private static func decode(_ json: String) throws -> ParsedPairingInput {
        let root = LiveGoatCoreClientProjections.parseJSONObject(json) ?? [:]
        switch root["kind"] as? String {
        case "pen_qr":
            if let qr = root["penQr"] as? [String: Any],
               let version = LiveGoatCoreClientProjections.uint64Value(qr["version"]),
               let nodeID = qr["nodeId"] as? String,
               let serverNoisePubB64 = qr["serverNoisePubB64"] as? String,
               let secretB64 = qr["secretB64"] as? String,
               let expiresAt = LiveGoatCoreClientProjections.uint64Value(qr["expiresAtUnixSeconds"]).flatMap({ UInt32(exactly: $0) }) {
                let routeKind: ConnectionRouteKind = switch root["routeKind"] as? String {
                case "tailscale_direct": .tailscaleDirect
                case "direct_lan": .directLAN
                default: .penRelay
                }
                return .penQR(ParsedPenQrPayload(
                    version: Int(version), nodeID: nodeID, serverNoisePubB64: serverNoisePubB64,
                    secretB64: secretB64, expiresAtUnixSeconds: expiresAt,
                    relays: (qr["relays"] as? [String]) ?? [], direct: (qr["direct"] as? [String]) ?? [], routeKind: routeKind
                ))
            }
        case "pen_token_link", "direct_host_url":
            if let targetURL = root["targetUrl"] as? String { return .pairingURI(targetURL: targetURL, token: root["token"] as? String) }
        case "manual_code":
            if let code = root["code"] as? String { return .manualCode(code: code) }
        default: break
        }
        throw GoatCoreError.invalidPairingInput(reason: "Malformed pairing parser output.")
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
}
