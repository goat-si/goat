import AuthenticationServices
import Foundation
import XCTest
@testable import GoatMobileiOSCore

private actor MockAppleSignInAuthorizer: AppleSignInAuthorizing {
    private(set) var receivedRequests: [AppleSignInRequest] = []
    private(set) var cancelCount = 0
    private let handler: @Sendable (AppleSignInRequest) async throws -> AppleSignInCredential

    init(handler: @escaping @Sendable (AppleSignInRequest) async throws -> AppleSignInCredential) {
        self.handler = handler
    }

    func authorize(request: AppleSignInRequest) async throws -> AppleSignInCredential {
        receivedRequests.append(request)
        return try await handler(request)
    }

    func cancel() async {
        cancelCount += 1
    }
}

private actor MockAppleSignInExchanger: AppleSignInTokenExchanging {
    struct Call: Equatable, Sendable {
        let noiseKeyB64: String
        let loginUrl: String
        let deviceName: String
        let identityToken: String
        let authorizationCode: String
        let nonce: String
        let timeoutMs: UInt64
    }

    private(set) var calls: [Call] = []
    private let handler: @Sendable (Call) async throws -> String

    init(handler: @escaping @Sendable (Call) async throws -> String) {
        self.handler = handler
    }

    func exchangeAppleSignIn(
        noiseKeyB64: String,
        loginUrl: String,
        deviceName: String,
        identityToken: String,
        authorizationCode: String,
        nonce: String,
        timeoutMs: UInt64
    ) async throws -> String {
        let call = Call(
            noiseKeyB64: noiseKeyB64,
            loginUrl: loginUrl,
            deviceName: deviceName,
            identityToken: identityToken,
            authorizationCode: authorizationCode,
            nonce: nonce,
            timeoutMs: timeoutMs
        )
        calls.append(call)
        return try await handler(call)
    }
}

final class Build19AppleSignInDeepLinksTests: XCTestCase {
    // MARK: - P0-C3: Sign in with Apple (App Store 4.8)

    func testAppleSignInRequestGeneratesDistinct64CharHexStateAndNonceAndRejectsBadEntropy() throws {
        let generated = try AppleSignInRequest.generate()
        XCTAssertEqual(generated.state.count, 64)
        XCTAssertEqual(generated.nonce.count, 64)
        XCTAssertNotEqual(generated.state, generated.nonce)
        let hexSet = CharacterSet(charactersIn: "0123456789abcdef")
        XCTAssertTrue(generated.state.unicodeScalars.allSatisfy { hexSet.contains($0) })
        XCTAssertTrue(generated.nonce.unicodeScalars.allSatisfy { hexSet.contains($0) })

        XCTAssertThrowsError(try AppleSignInRequest.generate { _ in Data(repeating: 0xAB, count: 32) }) { error in
            XCTAssertEqual(error as? MobileLoginError, .invalidLoginChallenge(reason: "duplicate challenge entropy"))
        }
        XCTAssertThrowsError(try AppleSignInRequest.generate { _ in Data(repeating: 0x01, count: 16) }) { error in
            XCTAssertEqual(error as? MobileLoginError, .invalidLoginChallenge(reason: "secure random unavailable"))
        }
    }

    func testAppleSignInCoordinatorHappyPathMatchesRNTokenExchangeContract() async throws {
        let fixedState = String(repeating: "01", count: 32)
        let fixedNonce = String(repeating: "02", count: 32)
        let authorizer = MockAppleSignInAuthorizer { request in
            XCTAssertEqual(request.state, fixedState)
            XCTAssertEqual(request.nonce, fixedNonce)
            return AppleSignInCredential(
                state: request.state,
                identityToken: "apple.id.jwt.fixture",
                authorizationCode: "apple-auth-code-1",
                userIdentifier: "001234.abcdef",
                email: "jun@privaterelay.appleid.com"
            )
        }
        let exchanger = MockAppleSignInExchanger { _ in
            """
            {
              "pending": false,
              "accountId": "acct_apple_1",
              "sub": "sub_apple_1",
              "email": "jun@privaterelay.appleid.com",
              "provider": "apple",
              "assertionJson": "{\\"body\\":\\"abc\\",\\"sig\\":\\"def\\"}",
              "entitlement": "ent-apple-1",
              "meshId": "mesh-1",
              "members": [
                {
                  "nodeId": "node-studio",
                  "name": "Mac Studio",
                  "noisePub": "pub-studio",
                  "relays": ["wss://relay.trygoat.ai"]
                }
              ]
            }
            """
        }

        let session = try await AppleSignInCoordinator.signIn(
            noiseKeyB64: "phone-noise-key-b64",
            loginUrl: "https://auth.trygoat.ai",
            deviceName: "Jun's iPhone",
            authorizer: authorizer,
            exchanger: exchanger,
            requestGenerator: { AppleSignInRequest(state: fixedState, nonce: fixedNonce) }
        )

        XCTAssertEqual(session.accountId, "acct_apple_1")
        XCTAssertEqual(session.sub, "sub_apple_1")
        XCTAssertEqual(session.email, "jun@privaterelay.appleid.com")
        XCTAssertEqual(session.provider, "apple")
        XCTAssertEqual(session.assertionJson, #"{"body":"abc","sig":"def"}"#)
        XCTAssertEqual(session.entitlement, "ent-apple-1")
        XCTAssertEqual(session.meshId, "mesh-1")
        XCTAssertEqual(session.members.count, 1)
        XCTAssertEqual(session.members.first?.nodeId, "node-studio")

        let calls = await exchanger.calls
        XCTAssertEqual(calls.count, 1)
        XCTAssertEqual(calls.first?.noiseKeyB64, "phone-noise-key-b64")
        XCTAssertEqual(calls.first?.loginUrl, "https://auth.trygoat.ai")
        XCTAssertEqual(calls.first?.deviceName, "Jun's iPhone")
        XCTAssertEqual(calls.first?.identityToken, "apple.id.jwt.fixture")
        XCTAssertEqual(calls.first?.authorizationCode, "apple-auth-code-1")
        XCTAssertEqual(calls.first?.nonce, fixedNonce)
        XCTAssertEqual(calls.first?.timeoutMs, AppleSignInCoordinator.defaultExchangeTimeoutMs)
    }

    func testAppleSignInCoordinatorHandlesNullMembersAndEmptyAuthorizationCode() async throws {
        let fixedState = String(repeating: "aa", count: 32)
        let fixedNonce = String(repeating: "bb", count: 32)
        let authorizer = MockAppleSignInAuthorizer { request in
            AppleSignInCredential(state: request.state, identityToken: "apple-token-only", authorizationCode: "")
        }
        let exchanger = MockAppleSignInExchanger { _ in
            #"{"accountId":"acct_fixture","provider":"apple","assertionJson":"{}","members":null}"#
        }

        let session = try await AppleSignInCoordinator.signIn(
            noiseKeyB64: "noise-key",
            deviceName: "iPhone",
            authorizer: authorizer,
            exchanger: exchanger,
            requestGenerator: { AppleSignInRequest(state: fixedState, nonce: fixedNonce) }
        )
        XCTAssertEqual(session.accountId, "acct_fixture")
        XCTAssertEqual(session.sub, "acct_fixture")
        XCTAssertEqual(session.email, "")
        XCTAssertEqual(session.members, [])
        let calls = await exchanger.calls
        XCTAssertEqual(calls.first?.authorizationCode, "")
    }

    func testAppleSignInCoordinatorRefusesStateMismatchAndBadCredentialsBeforeExchange() async {
        let fixedState = String(repeating: "11", count: 32)
        let fixedNonce = String(repeating: "22", count: 32)
        let badCredentials: [AppleSignInCredential] = [
            AppleSignInCredential(state: "mismatch", identityToken: "valid-token"),
            AppleSignInCredential(state: nil, identityToken: "valid-token"),
            AppleSignInCredential(state: fixedState, identityToken: ""),
            AppleSignInCredential(state: fixedState, identityToken: "  valid-token  "),
            AppleSignInCredential(state: fixedState, identityToken: "bad\ntoken"),
            AppleSignInCredential(state: fixedState, identityToken: String(repeating: "a", count: AppleSignInCoordinator.maxTokenBytes + 1)),
            AppleSignInCredential(state: fixedState, identityToken: "valid-token", authorizationCode: "bad\u{0000}code"),
        ]

        for bad in badCredentials {
            let authorizer = MockAppleSignInAuthorizer { _ in bad }
            let exchanger = MockAppleSignInExchanger { _ in
                XCTFail("Exchange must never run when Apple credential fails pre-flight verification")
                return "{}"
            }
            do {
                _ = try await AppleSignInCoordinator.signIn(
                    noiseKeyB64: "noise-key",
                    deviceName: "iPhone",
                    authorizer: authorizer,
                    exchanger: exchanger,
                    requestGenerator: { AppleSignInRequest(state: fixedState, nonce: fixedNonce) }
                )
                XCTFail("Expected fail-closed refusal for credential: \(bad)")
            } catch let error as MobileLoginError {
                XCTAssertEqual(error, .refused)
            } catch {
                XCTFail("Unexpected error type: \(error)")
            }
            let exchangeCalls = await exchanger.calls
            XCTAssertTrue(exchangeCalls.isEmpty)
        }
    }

    func testAppleSignInCoordinatorRejectsNonAppleProviderPendingMalformedOrAccountMismatch() throws {
        let invalidPayloads = [
            #"{"pending":false,"accountId":"a1","provider":"google","assertionJson":"{}"}"#,
            #"{"pending":true,"accountId":"a1","provider":"apple","assertionJson":"{}"}"#,
            #"{"pending":false,"accountId":"","provider":"apple","assertionJson":"{}"}"#,
            #"{"pending":false,"accountId":"a1","provider":"apple","assertionJson":""}"#,
            #"not-json"#,
        ]
        for raw in invalidPayloads {
            XCTAssertThrowsError(try AppleSignInCoordinator.decodeVerifiedExchange(raw)) { error in
                XCTAssertEqual(error as? MobileLoginError, .refused)
            }
        }

        let validApple = #"{"pending":false,"accountId":"acct_other","provider":"apple","assertionJson":"{}"}"#
        XCTAssertThrowsError(
            try AppleSignInCoordinator.decodeVerifiedExchange(validApple, restoringAccountID: "acct_expected")
        ) { error in
            XCTAssertEqual(error as? MobileLoginError, .accountMismatch)
        }
    }

    func testAppleSignInErrorClassificationAndOpaqueExchangeFailuresNeverLeakSecrets() async {
        XCTAssertEqual(
            AppleSignInAuthorizationOutcome.classifyError(ASAuthorizationError(.canceled)),
            .userCanceled
        )
        XCTAssertEqual(
            AppleSignInAuthorizationOutcome.classifyError(
                NSError(domain: ASAuthorizationError.errorDomain, code: ASAuthorizationError.canceled.rawValue)
            ),
            .userCanceled
        )
        XCTAssertEqual(
            AppleSignInAuthorizationOutcome.classifyError(ASAuthorizationError(.failed)),
            .failure(.refused)
        )
        XCTAssertEqual(
            AppleSignInAuthorizationOutcome.classifyError(MobileLoginError.browserPresentationUnavailable),
            .failure(.browserPresentationUnavailable)
        )

        struct LeakyExchangeError: Error, LocalizedError {
            var errorDescription: String? { "eyJhbGciOiJSUzI1NiJ9.secretpayload.sig nonce=supersecret" }
        }
        let fixedState = String(repeating: "cc", count: 32)
        let fixedNonce = String(repeating: "dd", count: 32)
        let authorizer = MockAppleSignInAuthorizer { req in
            AppleSignInCredential(state: req.state, identityToken: "valid-token")
        }
        let exchanger = MockAppleSignInExchanger { _ in throw LeakyExchangeError() }

        do {
            _ = try await AppleSignInCoordinator.signIn(
                noiseKeyB64: "noise-key",
                deviceName: "iPhone",
                authorizer: authorizer,
                exchanger: exchanger,
                requestGenerator: { AppleSignInRequest(state: fixedState, nonce: fixedNonce) }
            )
            XCTFail("Expected opaque refusal")
        } catch let error as MobileLoginError {
            XCTAssertEqual(error, .refused)
            let desc = error.errorDescription ?? ""
            XCTAssertFalse(desc.contains("secretpayload"))
            XCTAssertFalse(desc.contains("supersecret"))
        } catch {
            XCTFail("Unexpected error: \(error)")
        }
    }

    // MARK: - P1-C2: Push Deep-Link Routes Without URL

    /// The core reads the payload (push_normalizer.rs). This is where each of its routes leads in the app.
    func testPushDeepLinkOpensThePageOfEveryRouteWithoutURL() {
        func chat(_ env: String, _ id: String) -> GoatThreadRef { GoatThreadRef(environmentId: env, threadId: "\(env)::\(id)") }
        let viewer = GoatRouteParams([
            "environmentId": "mac", "artifactId": "art_42", "machineLabel": "Mac Studio", "version": "3", "showActions": "true",
        ])
        let cases: [([AnyHashable: Any], GoatDeepLink)] = [
            (["data": ["decision_id": "d-9", "machine_id": "mac"]], .route(.decisions)),
            (["kind": "handoff", "handoffId": "h-7", "machineId": "mac", "threadId": "t"], .detail(.thread(.existing(chat("mac", "t"))))),
            (["handoffId": "h-9"], .route(.decisions)),
            (
                [
                    "kind": "pr", "machineId": "mac", "projectId": "p-1", "repository": "goat-si/goat", "prNumber": 6954,
                    "prHost": "github.com", "threadId": "t", "prUrl": "https://github.com/goat-si/goat/pull/6954",
                ],
                .detail(.pullRequest(
                    environmentId: "mac", projectId: "p-1", repository: "goat-si/goat", number: 6954, host: "github.com",
                    threadId: "mac::t", navigationUrl: "https://github.com/goat-si/goat/pull/6954"
                ))
            ),
            (["kind": "pr_review", "nodeId": "mini", "threadId": "t"], .route(.threadPullRequests(chat("mini", "t")))),
            (["kind": "pr", "prNumber": 77], .route(.pullRequests)),
            (
                ["kind": "artifact_ready", "machineId": "mac", "machineLabel": "Mac Studio", "artifactId": "art_42", "version": 3, "showActions": true],
                .route(.artifactViewer(viewer))
            ),
            (["kind": "artifact", "artifactId": "art_9", "threadId": "mac::t"], .detail(.thread(.existing(chat("mac", "t"))))),
            (["kind": "artifact"], .tab(.library)),
            (["kind": "bot_reply", "machineId": "mac"], .detail(.goatBot(botId: nil, rosterEnvironmentId: "mac"))),
            (["kind": "bot_reply"], .detail(.goatBot(botId: nil, rosterEnvironmentId: nil))),
            (["node_id": "mini"], .settingsPage(.settingsEnvironmentDetail(environmentId: "mini"))),
        ]
        for (payload, link) in cases { XCTAssertEqual(GoatDeepLink.fromNotificationUserInfo(payload), link, "\(payload)") }
    }

    func testPushDeepLinkFailsClosedOnBlockedURLSilentDismissTestNotificationAndTraversal() {
        // Explicit blocked URL must never fall through to fallback payload keys.
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo([
            "url": "goat2://approve/mesh?c=abc",
            "kind": "decision",
            "decisionId": "dec-1",
            "threadId": "thr-1",
            "machineId": "mac-1",
        ]))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo([
            "type": "dismiss",
            "decisionId": "dec-1",
            "artifactId": "art-1",
            "machineId": "mac-1",
        ]))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo([
            "kind": SettingsTestNotification.kind,
            "machineId": "mac-1",
        ]))
        // Path traversal (single, mixed-separator, host-scoped, percent-encoded), control chars, and overlong IDs fail closed.
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(["machineId": "../etc/passwd"]))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(["machineId": #"foo/..\bar"#]))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(["threadId": "mac-1::../etc/passwd"]))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(["machineId": "%2e%2e/etc/passwd"]))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(["machineId": String(repeating: "m", count: 257)]))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(["nodeId": "node\n1"]))
        XCTAssertNil(GoatDeepLink.fromNotificationUserInfo(["threadId": "thr\u{0000}1", "machineId": "mac\r1"]))
    }
}
