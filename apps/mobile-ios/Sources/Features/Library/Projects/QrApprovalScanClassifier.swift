import Foundation

// RN: packages/shared/src/qrApproval.ts:4-20
public enum QrApprovalScanCopy {
    public static let scheme = "goat2-approve:"
    public static let meshPath = "mesh/v1"
    public static let webPath = "web/v1"
    public static let meshMinTTLSec: Int64 = 60
    public static let meshMaxTTLSec: Int64 = 120
    public static let meshDefaultTTLSec: Int64 = 90
    public static let meshMaxParseTTLSec: Int64 = 125
    public static let webMinTTLSec: Int64 = 1
    public static let webMaxTTLSec: Int64 = 60
    public static let webDefaultTTLSec: Int64 = 60
    public static let webMaxParseTTLSec: Int64 = 65
    public static let tempWebSessionScope = "temporary_web_session"
    public static let allowedOrigins = ["https://app.trygoat.ai", "https://nightly.app.trygoat.ai"]
}

public struct QrTempWebOriginOptions: Sendable, Equatable {
    public var allowLoopbackForTests: Bool
    public init(allowLoopbackForTests: Bool = false) { self.allowLoopbackForTests = allowLoopbackForTests }
}

public enum TempWebOriginValidation: Sendable, Equatable {
    case allowed(String)
    case rejected(String)
    public var ok: Bool { if case .allowed = self { return true }; return false }
}

// RN: packages/shared/src/qrApproval.ts:100-116 mesh fields c, p, m, a, r, e.
public struct QrMeshJoinQrPayload: Sendable, Equatable, Codable {
    public var joinChallenge: String
    public var newDevicePubKeyHash: String
    public var targetMeshId: String
    public var approverNodeId: String
    public var requestId: String
    public var expSec: Int64
    public var raw: String
}

// RN: packages/shared/src/qrApproval.ts:133-148 web fields s, n, p, o, e.
public struct QrTempWebQrPayload: Sendable, Equatable, Codable {
    public var qrSessionId: String
    public var nonce: String
    public var webPubKeyHash: String
    public var origin: String
    public var expSec: Int64
    public var raw: String
}

public enum QrApprovalParsedPayload: Sendable, Equatable, Codable {
    case meshJoin(QrMeshJoinQrPayload)
    case tempWeb(QrTempWebQrPayload)
}

public enum QrMeshJoinParseResult: Sendable, Equatable {
    case payload(QrMeshJoinQrPayload)
    case expired(reason: String, expSec: Int64)
    case invalid(String)
    public var ok: Bool { if case .payload = self { return true }; return false }
}

public enum QrTempWebParseResult: Sendable, Equatable {
    case payload(QrTempWebQrPayload)
    case expired(reason: String, expSec: Int64)
    case invalid(String)
    public var ok: Bool { if case .payload = self { return true }; return false }
}

// RN: packages/shared/src/qrApproval.ts:139-148. null is notApprovalQR.
public enum QrApprovalScanResult: Sendable, Equatable {
    case approval(QrApprovalRequest)
    case expired(target: QrApprovalKind, expSec: Int64, reason: String)
    case invalid(String)
    case notApprovalQR
}

private let forbiddenSecretKeys: Set<String> = [
    "token", "jwt", "assertion", "secret", "psk", "roomkey", "verifycode", "code", "numbermatch",
    "oauthtoken", "privatekey", "signseed", "seed", "password", "passcode", "otp", "pin",
]
private let meshKeys = ["c", "p", "m", "a", "r", "e"]
private let webKeys = ["s", "n", "p", "o", "e"]
private let maxSafeInteger: Int64 = 9_007_199_254_740_991

private enum SplitOutcome {
    case ok(String, [(String, String)])
    case bad(String)
}


// RN: packages/shared/src/qrApproval.ts:363-381
public func isBlockedExternalApprovalDeepLink(_ raw: String) -> Bool {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.isEmpty { return false }
    if trimmed.lowercased().hasPrefix(QrApprovalScanCopy.scheme) { return true }
    return trimmed.firstMatch(of: externalApprovalPattern()) != nil
}

// RN: packages/shared/src/qrApproval.ts:388-424
public func validateTempWebOrigin(
    _ origin: String,
    options: QrTempWebOriginOptions = QrTempWebOriginOptions()
) -> TempWebOriginValidation {
    if origin.isEmpty { return .rejected("Origin must be a non-empty string") }
    if containsWhitespaceOrControl(origin) {
        return .rejected("Origin must not contain whitespace or control characters")
    }
    if origin.contains("@") || origin.contains("?") || origin.contains("#") || origin.contains("\\") {
        return .rejected("Origin must not contain userinfo, query, fragment, or backslash")
    }
    if QrApprovalScanCopy.allowedOrigins.contains(origin) { return .allowed(origin) }
    if options.allowLoopbackForTests, let match = origin.wholeMatch(of: loopbackOriginPattern()) {
        if let portText = match.output.1 {
            guard let port = Int(portText), (1...65535).contains(port) else {
                return .rejected("Loopback origin port must be within 1..=65535")
            }
        }
        return .allowed(origin)
    }
    return .rejected("Origin \"\(origin)\" is not in the allowed HTTPS origin allowlist")
}

public func isAllowedTempWebOrigin(
    _ origin: String,
    options: QrTempWebOriginOptions = QrTempWebOriginOptions()
) -> Bool {
    validateTempWebOrigin(origin, options: options).ok
}

// RN: packages/shared/src/qrApproval.ts:479-541
public func parseMeshJoinQrUri(_ raw: String, nowMs: Int64) -> QrMeshJoinParseResult {
    guard nowMs >= 0 else { return .invalid("nowMs must be a non-negative finite number") }
    let nowSec = nowMs / 1000
    let split: (trimmed: String, params: [(String, String)])
    switch splitApproveUri(raw, expectedPath: QrApprovalScanCopy.meshPath) {
    case .ok(let trimmed, let params): split = (trimmed, params)
    case .bad(let reason): return .invalid(reason)
    }
    if let keyError = validateKeys(split.params, allowed: meshKeys) { return .invalid(keyError) }
    let params = split.params
    guard let joinChallenge = value(params, "c"), matchesBase64URL22(joinChallenge) else {
        return .invalid("Invalid joinChallenge (c) format")
    }
    guard let pub = value(params, "p"), matchesBase64URL43(pub) else {
        return .invalid("Invalid newDevicePubKeyHash (p) format")
    }
    guard let mesh = value(params, "m"), matchesSafeID(mesh) else {
        return .invalid("Invalid targetMeshId (m) format")
    }
    guard let approver = value(params, "a"), matchesSafeID(approver) else {
        return .invalid("Invalid approverNodeId (a) format")
    }
    guard let requestID = value(params, "r"), matchesBase64URL12to64(requestID) else {
        return .invalid("Invalid requestId (r) format")
    }
    guard let expSec = parseExpSeconds(value(params, "e")) else { return .invalid("Invalid expiry (e) timestamp") }
    if nowSec >= expSec {
        return .expired(reason: "Mesh-join QR code has expired", expSec: expSec)
    }
    if expSec - nowSec > QrApprovalScanCopy.meshMaxParseTTLSec {
        return .invalid("Mesh-join QR expiry exceeds maximum \(QrApprovalScanCopy.meshMaxParseTTLSec)s window")
    }
    return .payload(QrMeshJoinQrPayload(
        joinChallenge: joinChallenge, newDevicePubKeyHash: pub, targetMeshId: mesh,
        approverNodeId: approver, requestId: requestID, expSec: expSec, raw: split.trimmed
    ))
}

// RN: packages/shared/src/qrApproval.ts:604-672
public func parseTempWebQrUri(
    _ raw: String,
    nowMs: Int64,
    options: QrTempWebOriginOptions = QrTempWebOriginOptions()
) -> QrTempWebParseResult {
    guard nowMs >= 0 else { return .invalid("nowMs must be a non-negative finite number") }
    let nowSec = nowMs / 1000
    let split: (trimmed: String, params: [(String, String)])
    switch splitApproveUri(raw, expectedPath: QrApprovalScanCopy.webPath) {
    case .ok(let trimmed, let params): split = (trimmed, params)
    case .bad(let reason): return .invalid(reason)
    }
    if let keyError = validateKeys(split.params, allowed: webKeys) { return .invalid(keyError) }
    let params = split.params
    guard let session = value(params, "s"), matchesBase64URL12to64(session) else {
        return .invalid("Invalid qrSessionId (s) format")
    }
    guard let nonce = value(params, "n"), matchesBase64URL22(nonce) else {
        return .invalid("Invalid nonce (n) format")
    }
    guard let pub = value(params, "p"), matchesBase64URL43(pub) else {
        return .invalid("Invalid webPubKeyHash (p) format")
    }
    guard let origin = value(params, "o") else { return .invalid("Missing origin (o)") }
    let originCheck = validateTempWebOrigin(origin, options: options)
    let allowedOrigin: String
    switch originCheck {
    case .allowed(let origin):
        allowedOrigin = origin
    case .rejected(let reason):
        return .invalid(reason)
    }
    guard let expSec = parseExpSeconds(value(params, "e")) else { return .invalid("Invalid expiry (e) timestamp") }
    if nowSec >= expSec { return .expired(reason: "Temporary web QR code has expired", expSec: expSec) }
    if expSec - nowSec > QrApprovalScanCopy.webMaxParseTTLSec {
        return .invalid("Temporary web QR expiry exceeds maximum \(QrApprovalScanCopy.webMaxParseTTLSec)s window")
    }
    return .payload(QrTempWebQrPayload(
        qrSessionId: session, nonce: nonce, webPubKeyHash: pub, origin: allowedOrigin, expSec: expSec, raw: split.trimmed
    ))
}

// RN: packages/shared/src/qrApproval.ts:678-737
public func classifyQrApprovalScan(_ raw: String, nowMs: Int64) -> QrApprovalScanResult {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.isEmpty { return .notApprovalQR }
    let scheme: String
    let rest: Substring
    if let colon = trimmed.firstIndex(of: ":"), colon != trimmed.startIndex {
        scheme = trimmed[trimmed.startIndex...colon].lowercased()
        rest = trimmed[trimmed.index(after: colon)...]
    } else {
        scheme = ""
        rest = Substring(trimmed)
    }
    if scheme != QrApprovalScanCopy.scheme { return externalOrNot(trimmed) }
    if rest.hasPrefix("//") { return .invalid("QR URI must use opaque path without // authority") }
    let path = String(rest.split(separator: "?", maxSplits: 1, omittingEmptySubsequences: false).first ?? rest)
    if path == QrApprovalScanCopy.meshPath {
        switch parseMeshJoinQrUri(trimmed, nowMs: nowMs) {
        case .payload(let payload): return .approval(meshRequest(payload))
        case .expired(let reason, let exp): return .expired(target: .meshJoin, expSec: exp, reason: reason)
        case .invalid(let reason): return .invalid(reason)
        }
    }
    if path == QrApprovalScanCopy.webPath {
        switch parseTempWebQrUri(trimmed, nowMs: nowMs) {
        case .payload(let payload): return .approval(webRequest(payload))
        case .expired(let reason, let exp): return .expired(target: .tempWeb, expSec: exp, reason: reason)
        case .invalid(let reason): return .invalid(reason)
        }
    }
    return .invalid("Unsupported approval QR target \"\(path)\"")
}

private func externalOrNot(_ trimmed: String) -> QrApprovalScanResult {
    if isBlockedExternalApprovalDeepLink(trimmed) {
        return .invalid("External deep-link approval URLs are not allowed; scan the in-app QR code")
    }
    return .notApprovalQR
}

private func meshRequest(_ payload: QrMeshJoinQrPayload) -> QrApprovalRequest {
    QrApprovalRequest(
        kind: .meshJoin,
        challengeID: payload.requestId,
        approverNodeID: payload.approverNodeId,
        payloadExpiresAtMs: expiresMs(payload.expSec),
        parsedPayload: .meshJoin(payload)
    )
}

private func webRequest(_ payload: QrTempWebQrPayload) -> QrApprovalRequest {
    QrApprovalRequest(
        kind: .tempWeb,
        challengeID: payload.qrSessionId,
        approverNodeID: nil,
        payloadExpiresAtMs: expiresMs(payload.expSec),
        parsedPayload: .tempWeb(payload)
    )
}

private func expiresMs(_ expSec: Int64) -> Int64 {
    let product = expSec.multipliedReportingOverflow(by: 1000)
    return product.overflow ? Int64.max : product.partialValue
}

// RN: packages/shared/src/qrApproval.ts:241-328
private func splitApproveUri(_ raw: String, expectedPath: String) -> SplitOutcome {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.isEmpty { return .bad("QR payload is empty") }
    if containsWhitespaceOrControl(trimmed) { return .bad("QR URI must not contain whitespace or control characters") }
    if trimmed.contains("#") { return .bad("QR URI must not contain a fragment") }
    guard let colon = trimmed.firstIndex(of: ":"), colon != trimmed.startIndex else {
        return .bad("QR URI is missing scheme")
    }
    if trimmed[trimmed.startIndex...colon].lowercased() != QrApprovalScanCopy.scheme {
        return .bad("QR URI scheme must be \(QrApprovalScanCopy.scheme)")
    }
    let rest = trimmed[trimmed.index(after: colon)...]
    if rest.hasPrefix("//") { return .bad("QR URI must use opaque path without // authority") }
    guard let queryMark = rest.firstIndex(of: "?") else { return .bad("QR URI is missing query parameters") }
    let path = String(rest[..<queryMark])
    if path != expectedPath { return .bad("Unexpected QR URI path \"\(path)\"") }
    let query = rest[rest.index(after: queryMark)...]
    if query.isEmpty { return .bad("QR URI query string is empty") }
    var params: [(String, String)] = []
    var seen = Set<String>()
    for segment in query.split(separator: "&", omittingEmptySubsequences: false) {
        if segment.isEmpty { return .bad("QR URI contains an empty query segment") }
        guard let eq = segment.firstIndex(of: "="), eq != segment.startIndex else {
            return .bad("QR URI contains a malformed query parameter")
        }
        let rawKey = String(segment[..<eq])
        let rawValue = String(segment[segment.index(after: eq)...])
        if rawKey.contains("+") || rawValue.contains("+") {
            return .bad("QR URI must not contain unencoded '+' characters")
        }
        guard let key = rawKey.removingPercentEncoding, let value = rawValue.removingPercentEncoding else {
            return .bad("QR URI contains invalid percent-encoding")
        }
        if forbiddenSecretKeys.contains(normalizeParamKey(key)) {
            return .bad("Forbidden secret or verification parameter \"\(key)\" is not allowed in QR")
        }
        if seen.contains(key) { return .bad("Duplicate query parameter \"\(key)\"") }
        seen.insert(key)
        params.append((key, value))
    }
    return .ok(trimmed, params)
}

private func validateKeys(_ params: [(String, String)], allowed: [String]) -> String? {
    let allowedSet = Set(allowed)
    for (key, _) in params where !allowedSet.contains(key) {
        return "Unexpected query parameter \"\(key)\""
    }
    let present = Set(params.map(\.0))
    for key in allowed where !present.contains(key) {
        return "Missing required query parameter \"\(key)\""
    }
    return nil
}

private func value(_ params: [(String, String)], _ key: String) -> String? {
    params.first { $0.0 == key }?.1
}

private func parseExpSeconds(_ raw: String?) -> Int64? {
    guard let raw, matchesUnsigned(raw), let value = Int64(raw), value > 0, value <= maxSafeInteger else {
        return nil
    }
    return value
}

private func normalizeParamKey(_ key: String) -> String {
    String(key.lowercased().filter { $0 != "_" && $0 != "-" })
}

private func containsWhitespaceOrControl(_ value: String) -> Bool {
    value.unicodeScalars.contains { scalar in
        let unit = scalar.value
        if unit <= 0x1F || unit == 0x7F || unit == 0x20 || unit == 0xA0 || unit == 0x1680 { return true }
        if (0x2000...0x200A).contains(unit) { return true }
        return unit == 0x2028 || unit == 0x2029 || unit == 0x202F || unit == 0x205F || unit == 0x3000 || unit == 0xFEFF
    }
}

private func matchesBase64URL22(_ value: String) -> Bool { value.wholeMatch(of: /^[A-Za-z0-9_-]{22}$/) != nil }
private func matchesBase64URL43(_ value: String) -> Bool { value.wholeMatch(of: /^[A-Za-z0-9_-]{43}$/) != nil }
private func matchesBase64URL12to64(_ value: String) -> Bool { value.wholeMatch(of: /^[A-Za-z0-9_-]{12,64}$/) != nil }
private func matchesSafeID(_ value: String) -> Bool { value.wholeMatch(of: /^[A-Za-z0-9._-]{1,128}$/) != nil }
private func matchesUnsigned(_ value: String) -> Bool { value.wholeMatch(of: /^(?:0|[1-9][0-9]*)$/) != nil }

private func loopbackOriginPattern() -> Swift.Regex<(Substring, Substring?)> {
    /^https?:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::([1-9][0-9]{0,4}))?$/
}

private func externalApprovalPattern() -> Swift.Regex<Substring> {
    /^goat2[a-z0-9+.\-]*:\/\/+(?:[^\/?#]*\/--\/)?(?:approve|mesh-join|web-login)/.ignoresCase()
}
