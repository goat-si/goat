import Foundation
import AuthenticationServices
import CoreFoundation

struct BridgeFailure: Error {
    let code: String
    let detail: String
    init(_ code: String, _ detail: String) {
        self.code = code
        self.detail = detail
    }
}

func errorEnvelope(_ failure: BridgeFailure) -> [String: Any] {
    [
        "status": "error",
        "version": 1,
        "error": ["code": failure.code, "detail": failure.detail],
    ]
}

func encode64(_ data: Data) -> String {
    data.base64EncodedString()
        .replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
}

func decode64(_ value: Any?, min: Int, max: Int) -> Data? {
    guard
        let s = value as? String,
        !s.isEmpty,
        s.utf8.allSatisfy({
            (65...90).contains($0)
                || (97...122).contains($0)
                || (48...57).contains($0)
                || $0 == 45
                || $0 == 95
        }),
        s.count % 4 != 1
    else { return nil }
    let padded =
        s.replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
            + String(repeating: "=", count: (4 - s.count % 4) % 4)
    guard
        let data = Data(base64Encoded: padded),
        data.count >= min,
        data.count <= max,
        encode64(data) == s
    else { return nil }
    return data
}

func validHost(_ host: String) -> Bool {
    guard host.utf8.count <= 253, host == host.lowercased() else { return false }
    let labels = host.split(separator: ".", omittingEmptySubsequences: false)
    guard
        labels.count >= 2,
        let last = labels.last,
        !last.isEmpty,
        last.utf8.allSatisfy({ (97...122).contains($0) })
    else { return false }
    return labels.allSatisfy { label in
        !label.isEmpty
            && label.utf8.count <= 63
            && label.first != "-"
            && label.last != "-"
            && label.utf8.allSatisfy {
                (97...122).contains($0) || (48...57).contains($0) || $0 == 45
            }
    }
}

struct Ceremony {
    let operation: String
    let rpId: String
    let origin: String
    let challenge: Data
    let timeout: Int
    let request: [String: Any]
}

func parseRequest(_ data: Data) throws -> Ceremony {
    guard
        data.count <= 65536,
        let root = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
    else { throw BridgeFailure("invalid_request", "Invalid request") }
    guard
        let outer = root["version"] as? NSNumber,
        CFGetTypeID(outer) != CFBooleanGetTypeID(),
        outer.doubleValue == 1,
        let payload = root["payload"] as? [String: Any],
        let inner = payload["version"] as? NSNumber,
        CFGetTypeID(inner) != CFBooleanGetTypeID(),
        inner.doubleValue == 1
    else { throw BridgeFailure("protocol_mismatch", "Unsupported protocol version") }
    guard
        let op = payload["operation"] as? String,
        ["assert", "register"].contains(op),
        let r = payload["request"] as? [String: Any],
        let rp = r["rpId"] as? String,
        validHost(rp)
    else { throw BridgeFailure("invalid_request", "Invalid request") }
    guard
        let origin = r["origin"] as? String,
        origin == origin.trimmingCharacters(in: .whitespacesAndNewlines),
        origin.hasPrefix("https://"),
        !origin.contains("?") && !origin.contains("#") && !origin.contains("\\")
    else { throw BridgeFailure("invalid_request", "Invalid origin") }
    let afterScheme = String(origin.dropFirst("https://".count))
    if let firstSlash = afterScheme.firstIndex(of: "/"),
        afterScheme.index(after: firstSlash) != afterScheme.endIndex
    {
        throw BridgeFailure("invalid_request", "Invalid origin")
    }
    guard
        let url = URLComponents(string: origin),
        url.scheme == "https",
        url.user == nil,
        url.password == nil,
        url.query == nil,
        url.fragment == nil,
        (url.path == "" || url.path == "/"),
        let host = url.host?.lowercased(),
        validHost(host),
        let portOk = url.port.map({ $0 > 0 && $0 <= 65535 }) ?? Optional(true),
        portOk
    else { throw BridgeFailure("invalid_request", "Invalid origin") }
    guard host == rp || host.hasSuffix("." + rp) else {
        throw BridgeFailure("origin_rp_id_mismatch", "Origin does not match relying party")
    }
    guard
        let challenge = decode64(r["challengeB64url"], min: 16, max: 1024),
        let timeout = r["timeoutMs"] as? NSNumber,
        CFGetTypeID(timeout) != CFBooleanGetTypeID(),
        timeout.doubleValue.rounded() == timeout.doubleValue,
        (5000...300000).contains(timeout.intValue)
    else { throw BridgeFailure("invalid_request", "Invalid challenge or timeout") }
    for (key, values) in [
        ("userVerification", ["required", "preferred", "discouraged"]),
        ("residentKey", ["required", "preferred", "discouraged"]),
        ("attestation", ["none", "direct", "indirect"]),
    ] {
        if let v = r[key], !(v is String && values.contains(v as! String)) {
            throw BridgeFailure("invalid_request", "Invalid preference")
        }
    }
    if op == "assert", let v = r["allowCredentialIdsB64url"] {
        guard
            let ids = v as? [Any],
            ids.count <= 64,
            ids.allSatisfy({ decode64($0, min: 1, max: 1024) != nil })
        else { throw BridgeFailure("invalid_request", "Invalid credential identifiers") }
    }
    if op == "register" {
        guard decode64(r["userIdB64url"], min: 1, max: 64) != nil else {
            throw BridgeFailure("invalid_request", "Invalid user identifier")
        }
        for field in ["rpName", "userName", "userDisplayName"] {
            guard
                let s = r[field] as? String,
                !s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                s.utf16.count <= 256
            else { throw BridgeFailure("invalid_request", "Invalid registration fields") }
        }
    }
    return Ceremony(
        operation: op,
        rpId: rp,
        origin: origin,
        challenge: challenge,
        timeout: timeout.intValue,
        request: r
    )
}

func verifyClientDataJson(
    _ clientData: Data,
    expectedOperation: String,
    expectedOrigin: String,
    expectedChallenge: Data
) -> Bool {
    guard
        let data = (try? JSONSerialization.jsonObject(with: clientData)) as? [String: Any],
        let type = data["type"] as? String,
        let challenge = data["challenge"] as? String,
        let actual = data["origin"] as? String,
        let actualComponents = URLComponents(string: actual),
        let expectedComponents = URLComponents(string: expectedOrigin)
    else { return false }
    let expectedType = expectedOperation == "assert" ? "webauthn.get" : "webauthn.create"
    return type == expectedType
        && challenge == encode64(expectedChallenge)
        && actualComponents.scheme?.lowercased() == "https"
        && actualComponents.host?.lowercased() == expectedComponents.host?.lowercased()
        && (actualComponents.port ?? 443) == (expectedComponents.port ?? 443)
}

func verifyAllowedCredential(_ credentialId: Data, allowedB64url: [String]) -> Bool {
    if allowedB64url.isEmpty { return true }
    return allowedB64url.contains(encode64(credentialId))
}

private func collectErrorText(_ error: NSError, depth: Int = 0) -> String {
    if depth >= 4 { return "" }
    var parts: [String] = [error.localizedDescription]
    if let reason = error.localizedFailureReason { parts.append(reason) }
    if let debug = error.userInfo["NSDebugDescription"] as? String { parts.append(debug) }
    if let underlying = error.userInfo[NSUnderlyingErrorKey] as? NSError {
        parts.append(collectErrorText(underlying, depth: depth + 1))
    }
    return parts.joined(separator: " ").lowercased()
}

func mapAuthorizationError(_ error: NSError) -> BridgeFailure {
    // Inspect text only for classification; never return raw system descriptions, which may contain secrets.
    let text = collectErrorText(error)
    let configIndicators = [
        "entitlement",
        "associated domain",
        "provisioning",
        "code signing",
        "not associated",
        "application identifier",
        "webcredentials",
    ]
    if configIndicators.contains(where: text.contains) {
        return BridgeFailure(
            "bridge_unavailable",
            "macOS rejected the app passkey configuration or entitlement"
        )
    }
    if error.domain == ASAuthorizationError.errorDomain {
        switch error.code {
        case ASAuthorizationError.canceled.rawValue:
            return BridgeFailure("user_cancelled", "Passkey ceremony was cancelled")
        case ASAuthorizationError.notInteractive.rawValue:
            return BridgeFailure("human_presence_required", "User interaction is required")
        case ASAuthorizationError.notHandled.rawValue:
            return BridgeFailure("credential_not_found", "No credential was available")
        default:
            break
        }
    }
    return BridgeFailure("bridge_error", "macOS authorization failed")
}
