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
    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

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

    func testProjectYMLEntitlementsAndLiveCloudAccountClientWireAppleSignInForIOS() throws {
        let projectYML = try String(contentsOf: Self.mobileIOSRoot.appendingPathComponent("project.yml"), encoding: .utf8)
        let entitlementFiles = [
            "SupportingFiles/GOAT2Native.entitlements",
            "SupportingFiles/GOAT2NativeDev.entitlements",
            "SupportingFiles/GOAT2ProductionCutover.entitlements",
            "SupportingFiles/GOAT2DevCutover.entitlements",
        ]
        for file in entitlementFiles {
            XCTAssertTrue(projectYML.contains("CODE_SIGN_ENTITLEMENTS: \(file)"), "project.yml must wire \(file)")
            let data = try Data(contentsOf: Self.mobileIOSRoot.appendingPathComponent(file))
            let plist = try XCTUnwrap(
                PropertyListSerialization.propertyList(from: data, options: [], format: nil) as? [String: Any]
            )
            XCTAssertEqual(
                plist["com.apple.developer.applesignin"] as? [String],
                ["Default"],
                "\(file) must enable Sign in with Apple entitlement"
            )
        }

        let liveClientSrc = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("Sources/Core/Auth/LiveCloudAccountClient.swift"),
            encoding: .utf8
        )
        XCTAssertFalse(liveClientSrc.contains("supportsAppleSignIn: false"), "LiveCloudAccountClient must not hardcode supportsAppleSignIn: false")
        XCTAssertTrue(liveClientSrc.contains("supportsAppleSignIn: AppleSignInCoordinator.supportsNativeAppleSignIn"))
        XCTAssertTrue(liveClientSrc.contains("AppleSignInCoordinator.signIn("))
        XCTAssertTrue(liveClientSrc.contains("PenPairingAppleTokenExchanger("))

        let coordinatorSrc = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("Sources/Core/Auth/AppleSignInCoordinator.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(coordinatorSrc.contains("activeController?.cancel()"), "cancel() must dismiss the active ASAuthorizationController sheet")
        XCTAssertTrue(coordinatorSrc.contains("guard activeControllerID == sourceControllerID else { return }"), "late callbacks from canceled controllers must be ignored")
        XCTAssertTrue(coordinatorSrc.contains("guard pending == nil, controller == nil else"), "reentrant authorize calls must fail closed")
    }

    // MARK: - P1-C2: Push Deep-Link Routes Without URL

    func testPushDeepLinkRoutesDecisionAndHandoffPayloadsWithoutURL() {
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["kind": "decision", "decisionId": "dec-1", "machineId": "mac-studio"]),
            .route(.decisions)
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["type": "decision_request", "nodeId": "node-1"]),
            .route(.decisions)
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["data": ["decision_id": "dec-99", "machine_id": "mac-1"]]),
            .route(.decisions)
        )

        // Handoff with threadId routes directly to that scoped thread; without threadId routes to Decisions queue.
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo([
                "kind": "handoff",
                "handoffId": "hf-7",
                "machineId": "mac-studio",
                "threadId": "thr-42",
            ]),
            .detail(.thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "mac-studio::thr-42"))))
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo([
                "kind": "human_handoff",
                "handoff_id": "hf-8",
                "nodeId": "node-hub",
            ]),
            .route(.decisions)
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["handoffId": "hf-9"]),
            .route(.decisions)
        )
    }

    func testPushDeepLinkRoutesPullRequestPayloadsWithoutURL() {
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo([
                "kind": "pr",
                "machineId": "mac-studio",
                "projectId": "proj-1",
                "repository": "goat-si/goat",
                "prNumber": 6954,
                "prHost": "github.com",
                "threadId": "thr-pr-1",
                "prUrl": "https://github.com/goat-si/goat/pull/6954",
            ]),
            .detail(.pullRequest(
                environmentId: "mac-studio",
                projectId: "proj-1",
                repository: "goat-si/goat",
                number: 6954,
                host: "github.com",
                threadId: "mac-studio::thr-pr-1",
                navigationUrl: "https://github.com/goat-si/goat/pull/6954"
            ))
        )

        // String PR number + nodeId + unsafe prUrl stripped to nil.
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo([
                "kind": "pull_request",
                "node_id": "node-mini",
                "project_id": "proj-2",
                "repo": "goat-si/goat",
                "pr_number": "123",
                "prUrl": "javascript:alert(1)",
            ]),
            .detail(.pullRequest(
                environmentId: "node-mini",
                projectId: "proj-2",
                repository: "goat-si/goat",
                number: 123,
                host: nil,
                threadId: nil,
                navigationUrl: nil
            ))
        )

        // Partial PR payload with threadId opens thread PR sheet; without threadId opens PR list.
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo([
                "kind": "pr_review",
                "nodeId": "node-mini",
                "threadId": "thr-88",
            ]),
            .route(.threadPullRequests(GoatThreadRef(environmentId: "node-mini", threadId: "node-mini::thr-88")))
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["kind": "pr", "prNumber": 77]),
            .route(.pullRequests)
        )

        // Generic "number" or "repository"/"repo" on a non-PR payload must NOT misroute to pull requests.
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo([
                "kind": "turn_completed",
                "machineId": "mac-studio",
                "threadId": "thr-5",
                "repository": "goat-si/goat",
                "number": 3,
            ]),
            .detail(.thread(.existing(GoatThreadRef(environmentId: "mac-studio", threadId: "mac-studio::thr-5"))))
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo([
                "kind": "needs_you",
                "requestId": "req-7",
                "repo": "goat-si/goat",
            ]),
            .tab(.inbox)
        )
    }

    func testPushDeepLinkRoutesArtifactBotReplyAndMachineNodePayloadsWithoutURL() throws {
        let artifactLink = GoatDeepLink.fromNotificationUserInfo([
            "kind": "artifact_ready",
            "machineId": "mac-studio",
            "machineLabel": "Mac Studio",
            "artifactId": "art_42",
            "version": 3,
            "showActions": true,
        ])
        guard case .route(.artifactViewer(let params)) = artifactLink else {
            return XCTFail("Expected .route(.artifactViewer), got \(String(describing: artifactLink))")
        }
        let viewer = try XCTUnwrap(ArtifactViewerDestination.viewerRoute(from: params))
        XCTAssertEqual(viewer.machineID, "mac-studio")
        XCTAssertEqual(viewer.machineLabel, "Mac Studio")
        XCTAssertEqual(viewer.artifactID, "art_42")
        XCTAssertEqual(viewer.version, 3)
        XCTAssertTrue(viewer.showActions)

        // Artifact payload missing machineId falls back to thread when present, else Library tab.
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["kind": "artifact", "artifactId": "art_99", "threadId": "env-a::thr-1"]),
            .detail(.thread(.existing(GoatThreadRef(environmentId: "env-a", threadId: "env-a::thr-1"))))
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["kind": "artifact"]),
            .tab(.library)
        )

        // bot_reply works WITH botId + machineId/nodeId AND WITHOUT botId (opens main GOAT Bot).
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["kind": "bot_reply", "botId": "ops", "nodeId": "node-hub"]),
            .detail(.goatBot(botId: "ops", rosterEnvironmentId: "node-hub"))
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["kind": "bot_reply", "machineId": "mac-studio"]),
            .detail(.goatBot(botId: nil, rosterEnvironmentId: "mac-studio"))
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["kind": "bot_reply"]),
            .detail(.goatBot(botId: nil, rosterEnvironmentId: nil))
        )

        // machineId / nodeId alone routes to that environment's detail page.
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["machineId": "mac-studio"]),
            .settingsPage(.settingsEnvironmentDetail(environmentId: "mac-studio"))
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["node_id": "node-mini"]),
            .settingsPage(.settingsEnvironmentDetail(environmentId: "node-mini"))
        )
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

    // MARK: - P2-C11: Orphan Sources/Resources/Localizable.xcstrings Cleanup

    func testOrphanSourcesResourcesXcstringsIsDeletedAndCanonicalCatalogHasAllNineLocales() throws {
        let orphanURL = Self.mobileIOSRoot.appendingPathComponent("Sources/Resources/Localizable.xcstrings")
        let canonicalURL = Self.mobileIOSRoot.appendingPathComponent("Resources/Localizable.xcstrings")
        XCTAssertFalse(FileManager.default.fileExists(atPath: orphanURL.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: canonicalURL.path))

        struct Catalog: Decodable {
            let strings: [String: Entry]
            struct Entry: Decodable { let localizations: [String: Loc]? }
            struct Loc: Decodable { let stringUnit: Unit? }
            struct Unit: Decodable { let state: String; let value: String }
        }
        let catalog = try JSONDecoder().decode(Catalog.self, from: Data(contentsOf: canonicalURL))
        XCTAssertGreaterThanOrEqual(catalog.strings.count, 847)
        let firstLocales = Set(try XCTUnwrap(catalog.strings.values.first?.localizations?.keys))
        XCTAssertEqual(firstLocales, ["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"])
    }
}
