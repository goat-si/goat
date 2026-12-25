#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `links/approval_qr.rs` where the Rust core is not linked, which is only `swift test` on a Mac. The app never
// compiles this part. It has the generated names. `ApprovalQrVectorTests` replays the vectors of the Rust tests.

enum FfiApprovalQrTarget: Sendable, Equatable, Hashable { case meshJoin, tempWeb }

struct FfiMeshJoinQrPayload: Sendable, Equatable, Hashable {
    var joinChallenge, newDevicePubKeyHash, targetMeshId, approverNodeId, requestId: String
    var expSec: UInt64
    var raw: String
}

struct FfiTempWebQrPayload: Sendable, Equatable, Hashable {
    var qrSessionId, nonce, webPubKeyHash, origin: String
    var expSec: UInt64
    var raw: String
}

enum FfiApprovalQrScan: Sendable, Equatable, Hashable {
    case meshJoin(payload: FfiMeshJoinQrPayload), tempWeb(payload: FfiTempWebQrPayload)
    case expired(target: FfiApprovalQrTarget, expSec: UInt64, reason: String)
    case invalid(reason: String), notApprovalQr
}

func isBlockedApprovalDeepLink(raw: String) -> Bool {
    let text = raw.trimmingCharacters(in: ApprovalQrStandIn.spaces)
    let outside = #"^goat2[a-z0-9+.\-]*://+(?:[^/?#]*/--/)?(?:approve|mesh-join|web-login)"#
    return ApprovalQrStandIn.rest(text) != nil || text.range(of: outside, options: [.regularExpression, .caseInsensitive]) != nil
}

func approvalTempWebOriginRefusal(origin: String, allowLoopback: Bool) -> String? {
    if origin.isEmpty { return "Origin must be a non-empty string" }
    if ApprovalQrStandIn.hasSpaceOrControl(origin) { return "Origin must not contain whitespace or control characters" }
    if origin.contains(where: { "@?#\\".contains($0) }) { return "Origin must not contain userinfo, query, fragment, or backslash" }
    if ["https://app.trygoat.ai", "https://nightly.app.trygoat.ai"].contains(origin) { return nil }
    if allowLoopback, let port = ApprovalQrStandIn.loopbackPort(origin) {
        return port <= 65535 ? nil : "Loopback origin port must be within 1..=65535"
    }
    return "Origin \"\(origin)\" is not in the allowed HTTPS origin allowlist"
}

func classifyApprovalQrPayload(raw: String, nowMs: UInt64) -> FfiApprovalQrScan {
    let text = raw.trimmingCharacters(in: ApprovalQrStandIn.spaces)
    guard let rest = ApprovalQrStandIn.rest(text) else {
        guard isBlockedApprovalDeepLink(raw: text) else { return .notApprovalQr }
        return .invalid(reason: "External deep-link approval URLs are not allowed; scan the in-app QR code")
    }
    do {
        return try ApprovalQrStandIn.read(text, rest, nowSec: nowMs / 1000)
    } catch let refusal as ApprovalQrStandIn.Refusal {
        return refusal.scan
    } catch {
        return .invalid(reason: "QR payload could not be read")
    }
}

private enum ApprovalQrStandIn {
    struct Refusal: Error {
        var scan: FfiApprovalQrScan
        init(_ reason: String) { scan = .invalid(reason: reason) }
        init(expired scan: FfiApprovalQrScan) { self.scan = scan }
    }

    static let scheme = "goat2-approve:"
    static let spaces = CharacterSet.whitespacesAndNewlines.union(CharacterSet(charactersIn: "\u{FEFF}"))
    static let forbidden: Set<String> = [
        "token", "jwt", "assertion", "secret", "psk", "roomkey", "verifycode", "code", "numbermatch", "oauthtoken", "privatekey",
        "signseed", "seed", "password", "passcode", "otp", "pin",
    ]

    static func rest(_ text: String) -> String? {
        text.lowercased().hasPrefix(scheme) ? String(text.dropFirst(scheme.count)) : nil
    }

    static func matches(_ text: String, _ pattern: String) -> Bool {
        text.range(of: "^(?:" + pattern + ")$", options: .regularExpression) == text.startIndex..<text.endIndex
    }

    static func hasSpaceOrControl(_ text: String) -> Bool {
        text.unicodeScalars.contains { spaces.contains($0) || $0.value <= 0x1F || $0.value == 0x7F }
    }

    /// The port of an origin on this machine, 1 when it names none, or nil for any other origin.
    static func loopbackPort(_ origin: String) -> Int? {
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            for start in ["http://" + host, "https://" + host] where origin.hasPrefix(start) {
                let port = String(origin.dropFirst(start.count))
                if port.isEmpty { return 1 }
                return matches(port, ":[1-9][0-9]{0,4}") ? Int(port.dropFirst()) : nil
            }
        }
        return nil
    }

    static func read(_ raw: String, _ rest: String, nowSec: UInt64) throws -> FfiApprovalQrScan {
        if rest.hasPrefix("//") { throw Refusal("QR URI must use opaque path without // authority") }
        let path = String(rest.prefix { $0 != "?" }), safe = "[A-Za-z0-9._-]{1,128}"
        switch path {
        case "mesh/v1":
            let params = try Params(raw, rest, keys: ["c", "p", "m", "a", "r", "e"])
            return .meshJoin(payload: FfiMeshJoinQrPayload(
                joinChallenge: try params.take("c", "joinChallenge", "[A-Za-z0-9_-]{22}"),
                newDevicePubKeyHash: try params.take("p", "newDevicePubKeyHash", "[A-Za-z0-9_-]{43}"),
                targetMeshId: try params.take("m", "targetMeshId", safe),
                approverNodeId: try params.take("a", "approverNodeId", safe),
                requestId: try params.take("r", "requestId", "[A-Za-z0-9_-]{12,64}"),
                expSec: try params.expiry(nowSec, .meshJoin, "Mesh-join", 125), raw: raw))
        case "web/v1":
            let params = try Params(raw, rest, keys: ["s", "n", "p", "o", "e"])
            return .tempWeb(payload: FfiTempWebQrPayload(
                qrSessionId: try params.take("s", "qrSessionId", "[A-Za-z0-9_-]{12,64}"),
                nonce: try params.take("n", "nonce", "[A-Za-z0-9_-]{22}"),
                webPubKeyHash: try params.take("p", "webPubKeyHash", "[A-Za-z0-9_-]{43}"),
                origin: try params.origin(), expSec: try params.expiry(nowSec, .tempWeb, "Temporary web", 65), raw: raw))
        default: throw Refusal("Unsupported approval QR target \"\(path)\"")
        }
    }

    /// The decoded query, which holds exactly the keys its path allows.
    struct Params {
        var values: [String: String] = [:]

        init(_ raw: String, _ rest: String, keys: [String]) throws {
            if hasSpaceOrControl(raw) { throw Refusal("QR URI must not contain whitespace or control characters") }
            if raw.contains("#") { throw Refusal("QR URI must not contain a fragment") }
            guard let mark = rest.firstIndex(of: "?") else { throw Refusal("QR URI is missing query parameters") }
            let query = rest[rest.index(after: mark)...]
            if query.isEmpty { throw Refusal("QR URI query string is empty") }
            var order: [String] = []
            for segment in query.split(separator: "&", omittingEmptySubsequences: false) {
                if segment.isEmpty { throw Refusal("QR URI contains an empty query segment") }
                guard let equals = segment.firstIndex(of: "="), equals != segment.startIndex else {
                    throw Refusal("QR URI contains a malformed query parameter")
                }
                if segment.contains("+") { throw Refusal("QR URI must not contain unencoded '+' characters") }
                guard let key = String(segment[..<equals]).removingPercentEncoding,
                      let value = String(segment[segment.index(after: equals)...]).removingPercentEncoding
                else { throw Refusal("QR URI contains invalid percent-encoding") }
                if forbidden.contains(key.lowercased().filter { $0 != "_" && $0 != "-" }) {
                    throw Refusal("Forbidden secret or verification parameter \"\(key)\" is not allowed in QR")
                }
                if values[key] != nil { throw Refusal("Duplicate query parameter \"\(key)\"") }
                values[key] = value
                order.append(key)
            }
            if let extra = order.first(where: { !keys.contains($0) }) { throw Refusal("Unexpected query parameter \"\(extra)\"") }
            if let missing = keys.first(where: { values[$0] == nil }) { throw Refusal("Missing required query parameter \"\(missing)\"") }
        }

        func take(_ key: String, _ name: String, _ pattern: String) throws -> String {
            guard let value = values[key], matches(value, pattern) else { throw Refusal("Invalid \(name) (\(key)) format") }
            return value
        }

        func origin() throws -> String {
            let origin = values["o"] ?? ""
            if let refusal = approvalTempWebOriginRefusal(origin: origin, allowLoopback: false) { throw Refusal(refusal) }
            return origin
        }

        func expiry(_ nowSec: UInt64, _ target: FfiApprovalQrTarget, _ label: String, _ limit: UInt64) throws -> UInt64 {
            let text = values["e"] ?? ""
            guard matches(text, "[1-9][0-9]*"), let expSec = UInt64(text), expSec <= 9_007_199_254_740_991 else {
                throw Refusal("Invalid expiry (e) timestamp")
            }
            if nowSec >= expSec {
                throw Refusal(expired: .expired(target: target, expSec: expSec, reason: label + " QR code has expired"))
            }
            if expSec - nowSec > limit { throw Refusal("\(label) QR expiry exceeds maximum \(limit)s window") }
            return expSec
        }
    }
}
#endif
