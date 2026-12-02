import Foundation
import AuthenticationServices

@main struct ProtocolTests {
    static func main() throws {
        func check(_ value: Bool, _ message: String) {
            if !value { fatalError(message) }
        }
        let challengeData = Data(repeating: 7, count: 32)
        let challenge = encode64(challengeData)
        let userId = encode64(Data(repeating: 9, count: 16))

        func makeAssert(
            _ rp: String = "example.com",
            _ origin: String = "https://app.example.com",
            _ version: Int = 1
        ) throws -> Data {
            try JSONSerialization.data(withJSONObject: [
                "version": version,
                "payload": [
                    "version": 1,
                    "operation": "assert",
                    "request": [
                        "rpId": rp,
                        "origin": origin,
                        "challengeB64url": challenge,
                        "timeoutMs": 5000,
                    ],
                ],
            ])
        }

        func makeRegister(_ rp: String = "example.com", _ origin: String = "https://example.com") throws -> Data {
            try JSONSerialization.data(withJSONObject: [
                "version": 1,
                "payload": [
                    "version": 1,
                    "operation": "register",
                    "request": [
                        "rpId": rp,
                        "rpName": "Example",
                        "origin": origin,
                        "challengeB64url": challenge,
                        "userIdB64url": userId,
                        "userName": "alice@example.com",
                        "userDisplayName": "Alice",
                        "timeoutMs": 15000,
                    ],
                ],
            ])
        }

        func failure(_ data: Data) -> String {
            do {
                _ = try parseRequest(data)
                return "none"
            } catch let e as BridgeFailure {
                return e.code
            } catch {
                return "unexpected"
            }
        }

        check(try parseRequest(makeAssert()).rpId == "example.com", "valid assert request")
        check(try parseRequest(makeRegister()).operation == "register", "valid register request")
        check(failure(try makeAssert("example.com", "https://evil-example.com")) == "origin_rp_id_mismatch", "mismatch")
        for host in ["EXAMPLE.com", "example.com.", "127.0.0.1", "localhost", "-a.com"] {
            check(failure(try makeAssert(host)) == "invalid_request", "invalid host \(host)")
        }
        for origin in [
            "http://example.com",
            "https://user@example.com",
            "https://example.com/a",
            "https://example.com/a/..",
            "https://example.com?x",
        ] {
            check(failure(try makeAssert("example.com", origin)) == "invalid_request", "invalid origin \(origin)")
        }
        check(failure(try makeAssert("example.com", "https://example.com", 2)) == "protocol_mismatch", "version")
        check(failure(Data("not json".utf8)) == "invalid_request", "json")

        check(decode64(challenge, min: 32, max: 32) == challengeData, "base64 round trip")
        for bad in ["a", "AA=", "AB", "_/"] {
            check(decode64(bad, min: 1, max: 100) == nil, "noncanonical base64 \(bad)")
        }

        let validClientData = try JSONSerialization.data(withJSONObject: [
            "type": "webauthn.get",
            "challenge": challenge,
            "origin": "https://app.example.com",
        ])
        check(
            verifyClientDataJson(
                validClientData,
                expectedOperation: "assert",
                expectedOrigin: "https://app.example.com",
                expectedChallenge: challengeData
            ),
            "valid clientDataJSON"
        )
        check(
            !verifyClientDataJson(
                validClientData,
                expectedOperation: "register",
                expectedOrigin: "https://app.example.com",
                expectedChallenge: challengeData
            ),
            "reject wrong clientData type"
        )
        check(
            !verifyClientDataJson(
                validClientData,
                expectedOperation: "assert",
                expectedOrigin: "https://other.example.com",
                expectedChallenge: challengeData
            ),
            "reject wrong clientData origin"
        )

        let credId = Data([1, 2, 3, 4])
        check(verifyAllowedCredential(credId, allowedB64url: []), "empty allow list accepts")
        check(verifyAllowedCredential(credId, allowedB64url: [encode64(credId)]), "matching allow list accepts")
        check(!verifyAllowedCredential(credId, allowedB64url: [encode64(Data([9, 9]))]), "mismatched allow list rejects")

        check(
            mapAuthorizationError(NSError(domain: ASAuthorizationError.errorDomain, code: ASAuthorizationError.canceled.rawValue)).code == "user_cancelled",
            "cancel mapping"
        )
        check(
            mapAuthorizationError(NSError(domain: ASAuthorizationError.errorDomain, code: ASAuthorizationError.notInteractive.rawValue)).code == "human_presence_required",
            "presence mapping"
        )
        check(
            mapAuthorizationError(NSError(domain: ASAuthorizationError.errorDomain, code: ASAuthorizationError.notHandled.rawValue)).code == "credential_not_found",
            "notHandled mapping"
        )
        let underlyingConfigErr = NSError(
            domain: "WKErrorDomain",
            code: 8,
            userInfo: [
                NSLocalizedDescriptionKey: "Application identifier secret-token is not associated with domain example.com",
            ]
        )
        let wrappedErr = NSError(
            domain: ASAuthorizationError.errorDomain,
            code: ASAuthorizationError.failed.rawValue,
            userInfo: [NSUnderlyingErrorKey: underlyingConfigErr]
        )
        let mappedConfig = mapAuthorizationError(wrappedErr)
        check(mappedConfig.code == "bridge_unavailable", "underlying entitlement mapping")
        check(!mappedConfig.detail.contains("secret-token"), "entitlement detail never leaks raw system text")

        for code in ["timed_out", "user_cancelled"] {
            let envelope = errorEnvelope(BridgeFailure(code, "Passkey ceremony ended"))
            check((envelope["error"] as? [String: String])?["code"] == code, "error envelope")
        }
        print("ProtocolTests: all checks passed")
    }
}
