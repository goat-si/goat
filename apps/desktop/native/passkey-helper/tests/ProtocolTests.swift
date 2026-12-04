import Foundation
import AuthenticationServices

@main struct ProtocolTests {
    static func main() throws {
        func check(_ value: Bool, _ message: String) {
            if !value { fatalError(message) }
        }
        check(computePresentationAnchorFrame(screenVisibleFrame: NSRect(x: 100, y: 50, width: 1200, height: 800))
            == NSRect(x: 460, y: 330, width: 480, height: 240), "centered anchor")
        check(computePresentationAnchorFrame(screenVisibleFrame: NSRect(x: -50, y: 20, width: 200, height: 100))
            == NSRect(x: -50, y: 20, width: 200, height: 100), "small screen anchor")
        check(computePresentationAnchorFrame(screenVisibleFrame: .zero)
            == NSRect(x: 400, y: 280, width: 480, height: 240), "empty screen fallback")
        func snapshot(os: Int = 13, provider: Bool = true, controller: Bool = true,
                      signed: Bool = true, team: String? = "SECRET_TEAM",
                      entitlements: [String: Any] = ["com.apple.developer.web-browser.public-key-credential": true],
                      profile: Bool = true) -> ProbeRuntimeSnapshot {
            ProbeRuntimeSnapshot(osVersion: OperatingSystemVersion(majorVersion: os, minorVersion: 0, patchVersion: 0),
                hasPlatformProviderClass: provider, hasAuthorizationControllerClass: controller,
                isCodeSigned: signed, teamIdentifier: team, entitlements: entitlements, hasProvisioningProfile: profile)
        }
        func checkProbe(_ input: ProbeRuntimeSnapshot, _ expected: String?) {
            let result = evaluateProbe(input)
            let checks = result["checks"] as! [String: Bool]
            check(result["status"] as? String == "ok", "probe status")
            check(result["supportsAssertion"] as? Bool == (expected == nil), "assert capability")
            check(result["supportsRegistration"] as? Bool == (expected == nil), "registration capability")
            if let expected = expected {
                check(checks[expected] == false, "failed check \(expected)")
                let reason = result["unavailableReason"] as? String ?? ""
                check(!reason.isEmpty && !reason.contains("SECRET_TEAM") && !reason.contains("SECRET_ENTITLEMENT"), "safe reason")
            } else { check(result["unavailableReason"] is NSNull, "supported reason") }
        }
        checkProbe(snapshot(), nil)
        checkProbe(snapshot(entitlements: ["com.apple.developer.associated-domains": ["webcredentials:example.com"], "com.apple.application-identifier": "TEAM.app"]), nil)
        checkProbe(snapshot(os: 12), "osSupported")
        checkProbe(snapshot(provider: false), "authenticationServicesAvailable")
        checkProbe(snapshot(controller: false), "authenticationServicesAvailable")
        checkProbe(snapshot(signed: false), "signedWithTeam")
        checkProbe(snapshot(team: "   "), "signedWithTeam")
        checkProbe(snapshot(entitlements: ["secret": "SECRET_ENTITLEMENT"]), "passkeyEntitlementPresent")
        checkProbe(snapshot(entitlements: ["com.apple.developer.associated-domains": ["webcredentials:  "], "com.apple.application-identifier": "SECRET_ENTITLEMENT"]), "passkeyEntitlementPresent")
        checkProbe(snapshot(entitlements: ["com.apple.developer.associated-domains": ["webcredentials:example.com"], "com.apple.application-identifier": " "]), "passkeyEntitlementPresent")
        checkProbe(snapshot(profile: false), "provisioningProfilePresent")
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
        check(try parseRequest(makeAssert("example.com", "https://APP.EXAMPLE.COM/")).origin == "https://app.example.com", "canonical origin strips slash and lowercases host")
        check(try parseRequest(makeAssert("example.com", "https://app.example.com:443/")).origin == "https://app.example.com", "canonical origin omits default https port")
        check(try parseRequest(makeAssert("localhost", "http://localhost:80/")).origin == "http://localhost", "canonical origin omits default http port")
        check(try parseRequest(makeAssert("localhost", "http://localhost:3000/")).origin == "http://localhost:3000", "canonical origin preserves non-default port")
        check(try parseRequest(makeAssert("xn--bcher-kva.de", "https://XN--BCHER-KVA.DE/")).origin == "https://xn--bcher-kva.de", "canonical IDNA punycode origin")
        check(try parseRequest(makeRegister()).operation == "register", "valid register request")
        check(failure(try makeAssert("example.com", "https://evil-example.com")) == "origin_rp_id_mismatch", "mismatch")
        for host in ["EXAMPLE.com", "example.com.", "127.0.0.1", "::1", "-a.com", "co.uk", "com", "github.io", "foo.ck", "app.localhost"] {
            check(failure(try makeAssert(host)) == "invalid_request", "invalid host \(host)")
        }
        for (rp, origin) in [("www.ck", "https://www.ck"), ("localhost", "http://localhost:3000"), ("localhost", "https://localhost"), ("example.co.uk", "https://sub.example.co.uk"), ("user.github.io", "https://user.github.io"), ("xn--bcher-kva.de", "https://sub.xn--bcher-kva.de")] {
            check(failure(try makeAssert(rp, origin)) == "none", "valid \(rp) \(origin)")
        }
        for origin in ["https://app.localhost", "http://app.localhost:3000", "https://127.0.0.1", "https://[::1]"] {
            check(failure(try makeAssert("localhost", origin)) == "invalid_request", "invalid origin \(origin)")
        }
        check(failure(try makeAssert("localhost", "https://example.com")) == "origin_rp_id_mismatch", "localhost mismatch")
        for origin in [
            "http://example.com",
            "https://example.com:",
            "https://example.com:/",
            "https://example%2ecom",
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

        let localData = try JSONSerialization.data(withJSONObject: ["type": "webauthn.get", "challenge": challenge, "origin": "http://localhost:3000"])
        check(verifyClientDataJson(localData, expectedOperation: "assert", expectedOrigin: "http://localhost:3000", expectedChallenge: challengeData), "localhost client data")
        check(!verifyClientDataJson(localData, expectedOperation: "assert", expectedOrigin: "https://localhost:3000", expectedChallenge: challengeData), "localhost scheme mismatch")
        let idnaData = try JSONSerialization.data(withJSONObject: ["type": "webauthn.get", "challenge": challenge, "origin": "https://xn--bcher-kva.de", "crossOrigin": false])
        check(verifyClientDataJson(idnaData, expectedOperation: "assert", expectedOrigin: "https://xn--bcher-kva.de", expectedChallenge: challengeData), "IDNA punycode clientData with crossOrigin false")
        let crossOriginData = try JSONSerialization.data(withJSONObject: ["type": "webauthn.get", "challenge": challenge, "origin": "https://app.example.com", "crossOrigin": true])
        check(!verifyClientDataJson(crossOriginData, expectedOperation: "assert", expectedOrigin: "https://app.example.com", expectedChallenge: challengeData), "reject crossOrigin clientData")
        for badCrossOrigin in ["false", 0, 1, NSNull()] as [Any] {
            let badCross = try JSONSerialization.data(withJSONObject: ["type": "webauthn.get", "challenge": challenge, "origin": "https://app.example.com", "crossOrigin": badCrossOrigin])
            check(!verifyClientDataJson(badCross, expectedOperation: "assert", expectedOrigin: "https://app.example.com", expectedChallenge: challengeData), "reject non-boolean crossOrigin \(badCrossOrigin)")
        }
        for badClientOrigin in ["https://app.example.com:", "https://app.example%2ecom", "https://user@app.example.com", "https://app.example.com/path", "https://app.example.com?q=1", "https://app.example.com#frag"] {
            let badData = try JSONSerialization.data(withJSONObject: ["type": "webauthn.get", "challenge": challenge, "origin": badClientOrigin])
            check(!verifyClientDataJson(badData, expectedOperation: "assert", expectedOrigin: "https://app.example.com", expectedChallenge: challengeData), "reject non-origin clientData \(badClientOrigin)")
        }

        let credId = Data([1, 2, 3, 4])
        check(verifyAllowedCredential(credId, allowedB64url: []), "empty allow list accepts")
        check(verifyAllowedCredential(credId, allowedB64url: [encode64(credId)]), "matching allow list accepts")
        check(!verifyAllowedCredential(credId, allowedB64url: [encode64(Data([9, 9]))]), "mismatched allow list rejects")

        check(
            mapAuthorizationError(NSError(domain: ASAuthorizationError.errorDomain, code: ASAuthorizationError.canceled.rawValue)).code == "user_cancelled",
            "cancel mapping"
        )
        check(
            mapAuthorizationError(NSError(
                domain: ASAuthorizationError.errorDomain,
                code: ASAuthorizationError.canceled.rawValue,
                userInfo: [NSLocalizedDescriptionKey: "Canceled despite entitlement mention"]
            )).code == "user_cancelled",
            "cancel takes precedence over config text"
        )
        check(
            mapAuthorizationError(NSError(domain: ASAuthorizationError.errorDomain, code: ASAuthorizationError.notInteractive.rawValue)).code == "human_presence_required",
            "presence mapping"
        )
        check(
            mapAuthorizationError(NSError(domain: ASAuthorizationError.errorDomain, code: ASAuthorizationError.notHandled.rawValue)).code == "credential_not_found",
            "notHandled mapping"
        )
        let notConfigured = mapAuthorizationError(NSError(
            domain: ASAuthorizationError.errorDomain,
            code: 1010,
            userInfo: [NSLocalizedDescriptionKey: "secret-passcode device not configured"]
        ))
        check(notConfigured.code == "bridge_unavailable" && !notConfigured.detail.contains("secret-passcode"), "deviceNotConfiguredForPasskeyCreation mapping")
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
        let multiWrapped = NSError(
            domain: ASAuthorizationError.errorDomain,
            code: ASAuthorizationError.failed.rawValue,
            userInfo: ["NSMultipleUnderlyingErrorsKey": [underlyingConfigErr]]
        )
        let mappedMulti = mapAuthorizationError(multiWrapped)
        check(mappedMulti.code == "bridge_unavailable" && !mappedMulti.detail.contains("secret-token"), "multiple underlying errors mapping")

        for code in ["timed_out", "user_cancelled"] {
            let envelope = errorEnvelope(BridgeFailure(code, "Passkey ceremony ended"))
            check((envelope["error"] as? [String: String])?["code"] == code, "error envelope")
        }
        print("ProtocolTests: all checks passed")
    }
}
