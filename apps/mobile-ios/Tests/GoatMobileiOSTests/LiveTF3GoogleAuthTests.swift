import AuthenticationServices
import Foundation
import Security
import XCTest
@testable import GoatMobileiOSCore

private final class ScriptedKeychainBackend: KeychainStorageBackend, @unchecked Sendable {
    private let lock = NSLock()
    private var entries: [String: Data] = [:]
    var failExplicitGroupWithStatus: OSStatus?
    var failAllWithStatus: OSStatus?
    private(set) var readGroups: [String?] = []
    private(set) var writeGroups: [String?] = []
    private(set) var deleteGroups: [String?] = []

    private func storageKey(service: String, accountData: Data, genericData: Data, accessGroup: String?) -> String {
        "\(accessGroup ?? "<default>")|\(service)|\(accountData.base64EncodedString())|\(genericData.base64EncodedString())"
    }

    func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
        lock.withLock {
            readGroups.append(query.accessGroup)
            if let status = failAllWithStatus {
                return status == errSecInteractionNotAllowed ? .interactionNotAllowed : .osError(status)
            }
            if query.accessGroup != nil, let status = failExplicitGroupWithStatus {
                return status == errSecInteractionNotAllowed ? .interactionNotAllowed : .osError(status)
            }
            let key = storageKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )
            if let data = entries[key] {
                return .found(data)
            }
            return .notFound
        }
    }

    func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock {
            writeGroups.append(item.accessGroup)
            if let status = failAllWithStatus { return status }
            if item.accessGroup != nil, let status = failExplicitGroupWithStatus { return status }
            let key = storageKey(
                service: item.service,
                accountData: item.accountData,
                genericData: item.genericData,
                accessGroup: item.accessGroup
            )
            entries[key] = item.valueData
            return errSecSuccess
        }
    }

    func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
        lock.withLock {
            writeGroups.append(item.accessGroup)
            if let status = failAllWithStatus { return status }
            if item.accessGroup != nil, let status = failExplicitGroupWithStatus { return status }
            let key = storageKey(
                service: item.service,
                accountData: item.accountData,
                genericData: item.genericData,
                accessGroup: item.accessGroup
            )
            if entries[key] != nil { return errSecDuplicateItem }
            entries[key] = item.valueData
            return errSecSuccess
        }
    }

    func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
        lock.withLock {
            deleteGroups.append(query.accessGroup)
            if let status = failAllWithStatus { return status }
            if query.accessGroup != nil, let status = failExplicitGroupWithStatus { return status }
            let key = storageKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )
            return entries.removeValue(forKey: key) != nil ? errSecSuccess : errSecItemNotFound
        }
    }

    func hasEntry(service: String, logicalKey: String, accessGroup: String?) -> Bool {
        let query = LegacyKeychainLookupQuery(service: service, logicalKey: logicalKey, accessGroup: accessGroup)
        return lock.withLock {
            entries[storageKey(
                service: query.service,
                accountData: query.accountData,
                genericData: query.genericData,
                accessGroup: query.accessGroup
            )] != nil
        }
    }
}

final class LiveTF3GoogleAuthTests: XCTestCase {
    private static var mobileIOSRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // GoatMobileiOSTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // apps/mobile-ios
    }

    // MARK: - Info.plist, project.yml, xcconfig & entitlements

    func testInfoPlistProjectYMLAndEntitlementsRegisterGoat2NativeScheme() throws {
        let projectYML = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("project.yml"),
            encoding: .utf8
        )
        XCTAssertGreaterThanOrEqual(try declaredProjectBuildNumber(in: projectYML), 7, "TestFlight build numbers never go back")
        XCTAssertTrue(projectYML.contains("INFOPLIST_FILE: SupportingFiles/Info.plist"))
        XCTAssertTrue(projectYML.contains("CODE_SIGN_ENTITLEMENTS: SupportingFiles/GOAT2Native.entitlements"))

        let plistData = try Data(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("SupportingFiles/Info.plist")
        )
        let plist = try XCTUnwrap(
            PropertyListSerialization.propertyList(from: plistData, options: [], format: nil) as? [String: Any]
        )
        let urlTypes = try XCTUnwrap(plist["CFBundleURLTypes"] as? [[String: Any]])
        let schemes = urlTypes.flatMap { ($0["CFBundleURLSchemes"] as? [String]) ?? [] }
        XCTAssertTrue(schemes.contains("$(GOAT_URL_SCHEME)"), "Info.plist CFBundleURLTypes must register $(GOAT_URL_SCHEME)")
        XCTAssertEqual(plist["GOATURLScheme"] as? String, "$(GOAT_URL_SCHEME)")
        XCTAssertEqual(plist["GOATPenChannel"] as? String, "$(GOAT_PEN_CHANNEL)")
        XCTAssertEqual(plist["GOATKeychainAccessGroup"] as? String, "$(GOAT_KEYCHAIN_ACCESS_GROUP)")
        XCTAssertEqual(plist["GOATAppGroupIdentifier"] as? String, "$(GOAT_APP_GROUP_ID)")

        let previewConfig = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("Configs/Preview.xcconfig"),
            encoding: .utf8
        )
        XCTAssertTrue(previewConfig.contains("GOAT_URL_SCHEME = goat2-native"))
        XCTAssertTrue(previewConfig.contains("GOAT_PEN_CHANNEL = release"))
        XCTAssertTrue(previewConfig.contains("GOAT_KEYCHAIN_ACCESS_GROUP = $(DEVELOPMENT_TEAM).si.goat.goat2.native"))

        let devConfig = try String(
            contentsOf: Self.mobileIOSRoot.appendingPathComponent("Configs/Dev.xcconfig"),
            encoding: .utf8
        )
        XCTAssertTrue(devConfig.contains("GOAT_URL_SCHEME = goat2-native-dev"))
        XCTAssertTrue(devConfig.contains("GOAT_PEN_CHANNEL = dev"))
    }

    func testGoatAppIdentityNormalizesSchemeAndFallsBackToBundleURLTypes() {
        let uppercased = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.native",
                "GOATURLScheme": "  GOAT2-NATIVE  ",
            ]
        )
        XCTAssertEqual(uppercased.urlScheme, "goat2-native")

        let legacyKey = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.native",
                "GOATAppURLScheme": "GOAT2-NATIVE",
            ]
        )
        XCTAssertEqual(legacyKey.urlScheme, "goat2-native")

        let fromURLTypes = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.custom",
                "CFBundleURLTypes": [
                    ["CFBundleURLSchemes": ["goat2-native-dev"]],
                ],
            ]
        )
        XCTAssertEqual(fromURLTypes.urlScheme, "goat2-native-dev")

        let unexpandedFallback = GoatAppIdentity.from(
            infoDictionary: [
                "CFBundleIdentifier": "si.goat.goat2.native",
                "GOATURLScheme": "$(GOAT_URL_SCHEME)",
                "CFBundleURLTypes": [
                    ["CFBundleURLSchemes": ["$(GOAT_URL_SCHEME)"]],
                ],
            ]
        )
        XCTAssertEqual(unexpandedFallback.urlScheme, "goat2-native")
    }

    // MARK: - Keychain access group fallback & locked-device fail-closed safety

    func testKeychainStorageFallsBackToDefaultGroupOnMissingEntitlement() throws {
        let backend = ScriptedKeychainBackend()
        backend.failExplicitGroupWithStatus = errSecMissingEntitlement
        let storage = MobileCloudKeychainStorage(
            group: "U9ATA49N28.si.goat.goat2.native",
            backend: backend
        )

        XCTAssertNil(try storage.getSecret(key: "signed-mobile-session"))
        XCTAssertTrue(storage.isUsingDefaultAccessGroupFallback)
        XCTAssertEqual(backend.readGroups, ["U9ATA49N28.si.goat.goat2.native", nil])

        try storage.setSecret(key: "signed-mobile-session", value: #"{"accountId":"acct-1"}"#)
        XCTAssertEqual(try storage.getSecret(key: "signed-mobile-session"), #"{"accountId":"acct-1"}"#)
        XCTAssertTrue(backend.hasEntry(service: MobileCloudKeychainStorage.defaultService, logicalKey: "signed-mobile-session", accessGroup: nil))

        try storage.addSecretIfAbsent(key: "dpop-signing.v1", valueData: Data("key-bytes".utf8))
        XCTAssertEqual(try storage.getSecret(key: "dpop-signing.v1"), "key-bytes")

        try storage.deleteSecret(key: "signed-mobile-session")
        XCTAssertNil(try storage.getSecret(key: "signed-mobile-session"))
        XCTAssertFalse(backend.hasEntry(service: MobileCloudKeychainStorage.defaultService, logicalKey: "signed-mobile-session", accessGroup: nil))
    }

    func testKeychainStorageFailsClosedOnLockedDeviceWithoutFallingBack() {
        let backend = ScriptedKeychainBackend()
        backend.failExplicitGroupWithStatus = errSecInteractionNotAllowed
        let storage = MobileCloudKeychainStorage(
            group: "U9ATA49N28.si.goat.goat2.native",
            backend: backend
        )

        XCTAssertThrowsError(try storage.getSecret(key: "signed-mobile-session")) { error in
            XCTAssertEqual(error as? MobileLoginError, .keychainLocked)
        }
        XCTAssertFalse(storage.isUsingDefaultAccessGroupFallback)
        XCTAssertEqual(backend.readGroups, ["U9ATA49N28.si.goat.goat2.native"])

        XCTAssertThrowsError(try storage.setSecret(key: "signed-mobile-session", value: "v")) { error in
            XCTAssertEqual(error as? MobileLoginError, .keychainLocked)
        }
    }

    func testKeychainDeleteSweepsDefaultGroupOrphanEvenWithoutPriorFallback() throws {
        let backend = ScriptedKeychainBackend()
        // Pre-populate an orphan entry in the default group (e.g. written by a prior fallback build).
        let orphan = NativeKeychainWriteItem(
            service: MobileCloudKeychainStorage.defaultService,
            logicalKey: "signed-mobile-session",
            valueData: Data(#"{"accountId":"stale"}"#.utf8),
            accessGroup: nil,
            accessibility: .whenUnlockedThisDeviceOnly
        )
        XCTAssertEqual(backend.upsert(orphan), errSecSuccess)

        let storage = MobileCloudKeychainStorage(
            group: "U9ATA49N28.si.goat.goat2.native",
            backend: backend
        )
        XCTAssertFalse(storage.isUsingDefaultAccessGroupFallback)
        try storage.deleteSecret(key: "signed-mobile-session")
        XCTAssertFalse(
            backend.hasEntry(service: MobileCloudKeychainStorage.defaultService, logicalKey: "signed-mobile-session", accessGroup: nil),
            "Sign-out delete must sweep default-group orphans even when explicit group succeeds"
        )
    }

    // MARK: - CloudMobileLogin start / callback / redeem / poll contract

    func testCloudMobileLoginNormalizesSchemeAndBuildsAuthTryGoatStartURL() throws {
        let start = #"{"provider":"google","userCode":"ABCD-1234","deviceCode":"dev-secret-only","verificationUri":"https://auth.trygoat.ai/device","expiresInSec":600,"intervalSec":2}"#
        let flow = try CloudMobileLogin(start: start, scheme: " GOAT2-NATIVE ")
        XCTAssertEqual(flow.scheme, "goat2-native")
        XCTAssertEqual(flow.redirect, "goat2-native://oauth/callback")
        XCTAssertEqual(flow.interval, 2)

        let components = try XCTUnwrap(URLComponents(url: flow.url, resolvingAgainstBaseURL: false))
        let params = Dictionary(uniqueKeysWithValues: (components.queryItems ?? []).map { ($0.name, $0.value ?? "") })
        XCTAssertEqual(components.scheme, "https")
        XCTAssertEqual(components.host, "auth.trygoat.ai")
        XCTAssertEqual(components.path, "/v1/oauth/google/start")
        XCTAssertEqual(params["callback"], "goat2-native://oauth/callback")
        XCTAssertEqual(params["code_challenge_method"], "S256")
        XCTAssertEqual(params["code_challenge"]?.count, 43)
        XCTAssertEqual(params["code"], "ABCD-1234")
        XCTAssertEqual(params["prompt"], "select_account")
        XCTAssertEqual(params["state"], flow.state)
        XCTAssertFalse(flow.url.absoluteString.contains("dev-secret-only"))
        XCTAssertFalse(flow.url.absoluteString.contains(flow.verifier))
    }

    func testCloudMobileLoginRejectsInvalidChallengeWithActionableDiagnostic() {
        let validStart = #"{"userCode":"ABCD-1234","deviceCode":"dev-secret","expiresInSec":600,"intervalSec":2}"#
        XCTAssertThrowsError(try CloudMobileLogin(start: validStart, scheme: "evil-scheme")) { error in
            XCTAssertEqual(error as? MobileLoginError, .invalidLoginChallenge(reason: "unsupported app URL scheme"))
        }
        XCTAssertThrowsError(try CloudMobileLogin(start: "{not-json", scheme: "goat2-native")) { error in
            XCTAssertEqual(error as? MobileLoginError, .invalidLoginChallenge(reason: "malformed start payload"))
        }
        let expiredStart = #"{"userCode":"ABCD-1234","deviceCode":"dev-secret","expiresInSec":0,"intervalSec":2}"#
        XCTAssertThrowsError(try CloudMobileLogin(start: expiredStart, scheme: "goat2-native")) { error in
            XCTAssertEqual(error as? MobileLoginError, .invalidLoginChallenge(reason: "invalid challenge expiry"))
        }
    }

    func testVerifyCallbackURLMatchesAuthTryGoatContractAndRejectsTampering() throws {
        let state = "abcdefghijklmnop12345678"
        let redirect = "goat2-native://oauth/callback"

        XCTAssertEqual(
            try CloudMobileLogin.verifyCallbackURL(
                "GOAT2-NATIVE://oauth/callback?state=\(state)&handoff=hnd-123",
                expectedRedirect: redirect,
                expectedState: state
            ),
            "hnd-123"
        )
        XCTAssertEqual(
            try CloudMobileLogin.verifyCallbackURL(
                "goat2-native://oauth/callback?state=\(state)&code=cod-456",
                expectedRedirect: redirect,
                expectedState: state
            ),
            "cod-456"
        )
        XCTAssertThrowsError(
            try CloudMobileLogin.verifyCallbackURL(
                "goat2-native://oauth/callback?state=wrong-state-value-123456&handoff=hnd-secret",
                expectedRedirect: redirect,
                expectedState: state
            )
        ) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "state mismatch"))
            XCTAssertFalse(error.localizedDescription.contains("hnd-secret"))
        }
        XCTAssertThrowsError(
            try CloudMobileLogin.verifyCallbackURL(
                "goat2-native://oauth/callback?state=\(state)&handoff=hnd-1#frag",
                expectedRedirect: redirect,
                expectedState: state
            )
        ) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "redirect URI mismatch"))
        }
        XCTAssertThrowsError(
            try CloudMobileLogin.verifyCallbackURL(
                "goat2-native://oauth/callback?state=\(state)&error=access_denied",
                expectedRedirect: redirect,
                expectedState: state
            )
        ) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "sign-in was declined"))
        }
    }

    func testRedeemSendsExactJsonPayloadAndClassifiesHttpAndCaptivePortalErrors() async throws {
        let start = #"{"userCode":"ABCD-1234","deviceCode":"dev-secret-999","expiresInSec":600,"intervalSec":2}"#
        let flow = try CloudMobileLogin(start: start, scheme: "goat2-native")
        let endpoint = try XCTUnwrap(URL(string: "https://auth.trygoat.ai/v1/device/complete-handoff"))

        // 1. Happy path: exact JSON fields and headers
        try await flow.redeem("handoff-xyz") { request in
            XCTAssertEqual(request.url, endpoint)
            XCTAssertEqual(request.httpMethod, "POST")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Content-Type"), "application/json")
            XCTAssertEqual(request.value(forHTTPHeaderField: "Accept"), "application/json")
            let body = try XCTUnwrap(request.httpBody)
            let decoded = try JSONDecoder().decode([String: String].self, from: body)
            XCTAssertEqual(decoded["deviceCode"], "dev-secret-999")
            XCTAssertEqual(decoded["handoffCode"], "handoff-xyz")
            XCTAssertEqual(decoded["codeVerifier"], flow.verifier)
            let response = try XCTUnwrap(
                HTTPURLResponse(url: endpoint, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "application/json"])
            )
            return (Data("{\"ok\":true}".utf8), response)
        }

        // 2. Non-2xx status surfaces HTTP status without leaking secrets
        do {
            try await flow.redeem("handoff-xyz") { _ in
                let response = try XCTUnwrap(
                    HTTPURLResponse(url: endpoint, statusCode: 503, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "application/json"])
                )
                return (Data(), response)
            }
            XCTFail("Expected handoffRejected(503)")
        } catch let error as MobileLoginError {
            XCTAssertEqual(error, .handoffRejected(statusCode: 503))
            XCTAssertTrue((error.errorDescription ?? "").contains("HTTP 503"))
            XCTAssertFalse((error.errorDescription ?? "").contains("dev-secret-999"))
            XCTAssertFalse((error.errorDescription ?? "").contains(flow.verifier))
        }

        // 3. Captive portal HTML (even uppercase Content-Type) is rejected cleanly
        do {
            try await flow.redeem("handoff-xyz") { _ in
                let response = try XCTUnwrap(
                    HTTPURLResponse(url: endpoint, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "TEXT/HTML; charset=utf-8"])
                )
                return (Data("<html>Portal</html>".utf8), response)
            }
            XCTFail("Expected captivePortal")
        } catch let error as MobileLoginError {
            XCTAssertEqual(error, .captivePortal)
        }
    }

    func testPollDeviceTokenResponseDecodesBridgePayloads() throws {
        let pending = try CloudDeviceTokenPollResponse.decode(#"{"pending":true}"#)
        XCTAssertTrue(pending.pending)
        XCTAssertNil(pending.slowDown)

        let slowDown = try CloudDeviceTokenPollResponse.decode(#"{"pending":true,"slowDown":true}"#)
        XCTAssertTrue(slowDown.pending)
        XCTAssertEqual(slowDown.slowDown, true)

        let emptyMembers = try CloudDeviceTokenPollResponse.decode(
            #"{"pending":false,"accountId":"acct-1","email":"jun@example.com","provider":"google","assertionJson":"{\"body\":\"b\",\"sig\":\"s\"}","members":null}"#
        )
        XCTAssertFalse(emptyMembers.pending)
        XCTAssertEqual(emptyMembers.accountId, "acct-1")
        XCTAssertEqual(emptyMembers.email, "jun@example.com")
        XCTAssertNil(emptyMembers.members)

        let withMembers = try CloudDeviceTokenPollResponse.decode(
            #"{"pending":false,"accountId":"acct-1","email":"jun@example.com","assertionJson":"{\"body\":\"b\",\"sig\":\"s\"}","entitlement":"ent-1","members":[{"nodeId":"n1","name":"Mac Studio","noisePub":"pub1","relays":["https://relay.trygoat.ai"]}]}"#
        )
        XCTAssertEqual(withMembers.members?.count, 1)
        XCTAssertEqual(withMembers.members?.first?.nodeId, "n1")
        XCTAssertEqual(withMembers.members?.first?.relays, ["https://relay.trygoat.ai"])

        XCTAssertThrowsError(try CloudDeviceTokenPollResponse.decode("not-json")) { error in
            XCTAssertEqual(error as? MobileLoginError, .tokenPollFailed(detail: "malformed sign-in response"))
        }
    }

    // MARK: - iPad multi-window presentation anchor & ASWebAuthenticationSession classification

    func testIPadPresentationAnchorSelectorPrioritizesActiveSceneAndVisibleKeyWindow() {
        let multiWindowCandidates: [MobileLoginAnchorCandidate] = [
            // Background scene key window appears first in unordered Set<UIScene>
            MobileLoginAnchorCandidate(activation: .background, isKeyWindow: true, isVisible: true, isNormalLevel: true),
            // Inactive split-view scene key window
            MobileLoginAnchorCandidate(activation: .foregroundInactive, isKeyWindow: true, isVisible: true, isNormalLevel: true),
            // Active scene hidden overlay window
            MobileLoginAnchorCandidate(activation: .foregroundActive, isKeyWindow: false, isVisible: false, isNormalLevel: true),
            // Active scene visible non-key window
            MobileLoginAnchorCandidate(activation: .foregroundActive, isKeyWindow: false, isVisible: true, isNormalLevel: true),
            // Active scene visible key window (winner)
            MobileLoginAnchorCandidate(activation: .foregroundActive, isKeyWindow: true, isVisible: true, isNormalLevel: true),
        ]
        XCTAssertEqual(MobileLoginAnchorSelector.selectIndex(from: multiWindowCandidates), 4)

        // When keyWindow is nil during an iPad popover/banner transition, choose active visible normal window
        let noKeyWindowCandidates: [MobileLoginAnchorCandidate] = [
            MobileLoginAnchorCandidate(activation: .foregroundInactive, isKeyWindow: true, isVisible: true, isNormalLevel: true),
            MobileLoginAnchorCandidate(activation: .foregroundActive, isKeyWindow: false, isVisible: true, isNormalLevel: false),
            MobileLoginAnchorCandidate(activation: .foregroundActive, isKeyWindow: false, isVisible: true, isNormalLevel: true),
        ]
        XCTAssertEqual(MobileLoginAnchorSelector.selectIndex(from: noKeyWindowCandidates), 2)

        // Empty scene list returns nil so MobileLoginBrowser fails cleanly instead of using detached UIWindow(frame: .zero)
        XCTAssertNil(MobileLoginAnchorSelector.selectIndex(from: []))
    }

    @MainActor
    func testMobileLoginBrowserClassifiesCancelAndPresentationErrorsAndPreservesCookies() throws {
        XCTAssertFalse(
            MobileLoginBrowser.defaultPrefersEphemeralSession,
            "Safari Google login cookies require prefersEphemeralWebBrowserSession = false"
        )

        let callback = try XCTUnwrap(URL(string: "goat2-native://oauth/callback?state=s&handoff=h"))
        XCTAssertEqual(MobileLoginBrowser.classifyCompletion(url: callback, error: nil), .success(callback))

        let canceled = NSError(
            domain: ASWebAuthenticationSessionErrorDomain,
            code: ASWebAuthenticationSessionError.canceledLogin.rawValue
        )
        XCTAssertEqual(MobileLoginBrowser.classifyCompletion(url: nil, error: canceled), .userCanceled)

        let invalidContext = NSError(
            domain: ASWebAuthenticationSessionErrorDomain,
            code: ASWebAuthenticationSessionError.presentationContextInvalid.rawValue
        )
        XCTAssertEqual(
            MobileLoginBrowser.classifyCompletion(url: nil, error: invalidContext),
            .failure(.browserPresentationUnavailable)
        )

        let missingContext = NSError(
            domain: ASWebAuthenticationSessionErrorDomain,
            code: ASWebAuthenticationSessionError.presentationContextNotProvided.rawValue
        )
        XCTAssertEqual(
            MobileLoginBrowser.classifyCompletion(url: nil, error: missingContext),
            .failure(.browserPresentationUnavailable)
        )

        let otherError = NSError(domain: "com.apple.AuthenticationServices", code: 99)
        XCTAssertEqual(
            MobileLoginBrowser.classifyCompletion(url: nil, error: otherError),
            .failure(.browserSessionFailed(code: 99))
        )
    }

    // MARK: - ViewModel user cancel & actionable error diagnostics

    @MainActor
    func testCloudWorkspacesViewModelCancellingSignInShowsNoRedErrorAndRealErrorsResetSigningIn() async {
        actor ScriptedAccountClient: CloudAccountClient {
            var nextError: (any Error)?
            func setError(_ error: (any Error)?) { nextError = error }
            func loadSnapshot() async throws -> CloudAccountSnapshot { .signedOut }
            func startGoogleSignIn() async throws -> CloudAccountSnapshot {
                if let nextError { throw nextError }
                return .signedOut
            }
            func continueBrowserSignIn() async throws -> CloudAccountSnapshot { .signedOut }
            func cancelBrowserSignIn() async throws -> CloudAccountSnapshot { .signedOut }
            func startAppleSignIn() async throws -> CloudAccountSnapshot { .signedOut }
            func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot { .signedOut }
            func completeApprovedMachineConnection(nodeId: String) async throws -> CloudAccountSnapshot? { nil }
            func signOut() async throws -> CloudAccountSnapshot { .signedOut }
        }

        let client = ScriptedAccountClient()
        let vm = CloudWorkspacesViewModel(
            accountClient: client,
            runClient: PreviewCloudRunClient(),
            now: { 0 }
        )

        await client.setError(CancellationError())
        await vm.startGoogleSignIn()
        XCTAssertNil(vm.accountError, "User-cancelled browser sign-in must not show a red CancellationError banner")
        XCTAssertEqual(vm.account.status, .signedOut)
        XCTAssertEqual(vm.account.browserSignIn, .none)

        await client.setError(MobileLoginError.browserPresentationUnavailable)
        await vm.startGoogleSignIn()
        XCTAssertEqual(vm.account.status, .signedOut)
        XCTAssertEqual(vm.account.browserSignIn, .none)
        XCTAssertEqual(
            vm.accountError,
            "Could not open the sign-in window on this device. Bring GOAT to the foreground and try again."
        )
    }

    @MainActor
    func testCloudWorkspacesViewModelTryAgainSupersedesInFlightGoogleSignInCleanly() async {
        actor SupersedingAccountClient: CloudAccountClient {
            private var activeContinuation: CheckedContinuation<CloudAccountSnapshot, any Error>?
            private var startCount = 0
            private var firstEnteredContinuation: CheckedContinuation<Void, Never>?

            func waitForFirstAttemptToSuspend() async {
                if startCount >= 1 && activeContinuation != nil { return }
                await withCheckedContinuation { cont in
                    firstEnteredContinuation = cont
                }
            }

            func loadSnapshot() async throws -> CloudAccountSnapshot { .signedOut }

            func startGoogleSignIn() async throws -> CloudAccountSnapshot {
                startCount += 1
                let attempt = startCount
                if let prior = activeContinuation {
                    activeContinuation = nil
                    prior.resume(throwing: CancellationError())
                }
                if attempt == 1 {
                    return try await withCheckedThrowingContinuation { cont in
                        activeContinuation = cont
                        firstEnteredContinuation?.resume()
                        firstEnteredContinuation = nil
                    }
                }
                return CloudAccountSnapshot(
                    status: .signedIn,
                    roomState: .connected,
                    email: "jun@example.com",
                    accountId: "acct-2",
                    supportsAppleSignIn: false
                )
            }

            func continueBrowserSignIn() async throws -> CloudAccountSnapshot { .signedOut }
            func cancelBrowserSignIn() async throws -> CloudAccountSnapshot { .signedOut }
            func startAppleSignIn() async throws -> CloudAccountSnapshot { .signedOut }
            func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot { .signedOut }
            func completeApprovedMachineConnection(nodeId: String) async throws -> CloudAccountSnapshot? { nil }
            func signOut() async throws -> CloudAccountSnapshot { .signedOut }
        }

        let client = SupersedingAccountClient()
        let vm = CloudWorkspacesViewModel(
            accountClient: client,
            runClient: PreviewCloudRunClient(),
            now: { 0 }
        )

        let firstTask = Task { @MainActor in
            await vm.startGoogleSignIn()
        }
        await client.waitForFirstAttemptToSuspend()
        XCTAssertEqual(vm.account.status, .signingIn)
        XCTAssertEqual(vm.account.browserSignIn, .inBrowser)

        // Tap "Try again" while first attempt is still suspended.
        await vm.startGoogleSignIn()
        await firstTask.value

        XCTAssertEqual(vm.account.status, .signedIn)
        XCTAssertEqual(vm.account.accountId, "acct-2")
        XCTAssertEqual(vm.account.email, "jun@example.com")
        XCTAssertNil(vm.accountError)
    }
}
