import Foundation
import Security

/// Strict, fail-closed Google/Cloud OAuth callback verifier shared between production
/// `LiveCloudAccountClient` and SwiftPM unit tests (independent of `#if canImport(GoatClientCore)`).
///
/// Root cause of real-iPhone/Simulator `"Could not verify the Google sign-in callback (invalid OAuth callback URL)"`
/// at `LiveCloudAccountClient.swift:242 -> vault.manager().verifyOauthCallback(...)`:
/// 1. `crates/goat2-client-core/src/cloud_auth/validator.rs:364-368` rejects benign browser/server
///    redirect quirks that JS `new URL(u)` in RN accepts:
///    - Bare empty trailing fragment `#` (`parsed.fragment() == Some("")` -> `.is_some() == true`,
///      whereas JS `new URL(u).hash` is `""`, falsy — Google OAuth / Safari frequently leaves `#`).
///    - Trailing slash on `/callback/` (`parsed.path() != "/callback"`).
/// 2. `crates/goat2-client-ffi/src/cloud_auth_ffi/types.rs:17,63` collapses every
///    `CloudAuthError::InvalidCallback` branch (including older `GoatClientCoreFFI.xcframework`
///    builds lacking `goat2-native`/`goat2-native-dev` in `ALLOWED_OAUTH_SCHEMES`, as well as
///    `state mismatch`, `error=access_denied`, or `missing handoff code`) into one opaque
///    `"invalid OAuth callback URL"` string.
///
/// This verifier canonicalizes ONLY the two harmless redirect quirks (bare empty `#` fragment and
/// exact `/callback/` trailing slash, while strictly rejecting any non-empty fragment or extra path
/// segment), enforces the exact allowlist + constant-time `state` + duplicate-param + control-char
/// invariants, surfaces exact secret-free diagnostic reasons, and cross-checks with Rust FFI.
enum CloudOAuthCallbackVerifier {
    private static let maxTokenBytes = 16 * 1024
    private static let minStateLength = 16
    private static let nativePreviewSchemes: Set<String> = ["goat2-native", "goat2-native-dev"]

    struct VerifiedCallback: Equatable, Sendable {
        let handoffCode: String
        let canonicalCallbackURL: String
        let scheme: String
    }

    private static func hasControlChar(_ text: String) -> Bool {
        text.unicodeScalars.contains { scalar in
            let v = scalar.value
            return v <= 0x1F || v == 0x7F || (v >= 0x80 && v <= 0x9F) || v == 0x2028 || v == 0x2029
        }
    }

    /// Canonicalizes benign redirect artifacts (bare empty `#` fragment, exact `/callback/` trailing
    /// slash, and case-insensitive scheme/host) without stripping non-empty fragments or extra path segments.
    static func canonicalizeCallbackURL(_ raw: String) -> (url: String, hasNonEmptyFragment: Bool)? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, var components = URLComponents(string: trimmed) else {
            return nil
        }
        if let fragment = components.fragment {
            if !fragment.isEmpty {
                return (trimmed, true)
            }
            // Strip bare trailing `#` (empty fragment) to match JS `URL.hash == ""` in RN `mobileOAuth.ts:350`.
            components.fragment = nil
        }
        if let scheme = components.scheme {
            components.scheme = scheme.lowercased()
        }
        if let host = components.host {
            components.host = host.lowercased()
        }
        if components.path == "/callback/" {
            components.path = "/callback"
        }
        guard let normalized = components.string else {
            return nil
        }
        return (normalized, false)
    }

    /// Strict fail-closed verification returning both the verified handoff code and canonical URL.
    /// Never echoes raw state, handoff codes, or query strings in error reasons.
    static func verify(
        callbackURL: String,
        expectedRedirectURI: String,
        expectedState: String
    ) throws -> VerifiedCallback {
        guard expectedState.count >= minStateLength,
              !hasControlChar(expectedState),
              let expected = URLComponents(string: expectedRedirectURI),
              let expectedScheme = expected.scheme?.lowercased(),
              CloudMobileLogin.allowedSchemes.contains(expectedScheme),
              expected.host?.lowercased() == "oauth",
              expected.path == "/callback",
              expected.user == nil,
              expected.password == nil,
              expected.port == nil,
              expected.query == nil,
              expected.fragment == nil else {
            throw MobileLoginError.callbackVerificationFailed(reason: "invalid expected session parameters")
        }

        guard let canonicalized = canonicalizeCallbackURL(callbackURL) else {
            throw MobileLoginError.callbackVerificationFailed(reason: "malformed callback URL")
        }
        guard !canonicalized.hasNonEmptyFragment else {
            throw MobileLoginError.callbackVerificationFailed(reason: "unexpected URL fragment")
        }
        guard let parsed = URLComponents(string: canonicalized.url) else {
            throw MobileLoginError.callbackVerificationFailed(reason: "malformed callback URL")
        }
        guard parsed.scheme?.lowercased() == expectedScheme,
              parsed.host?.lowercased() == "oauth",
              parsed.path == "/callback",
              parsed.user == nil,
              parsed.password == nil,
              parsed.port == nil,
              parsed.fragment == nil else {
            throw MobileLoginError.callbackVerificationFailed(reason: "redirect URI mismatch")
        }

        var returnedState: String?
        var seenError = false
        var returnedError = false
        var handoff: String?
        var code: String?
        var handoffCode: String?
        for item in parsed.queryItems ?? [] {
            let value = item.value ?? ""
            switch item.name {
            case "state":
                guard returnedState == nil else {
                    throw MobileLoginError.callbackVerificationFailed(reason: "duplicate state parameter")
                }
                returnedState = value
            case "error":
                guard !seenError else {
                    throw MobileLoginError.callbackVerificationFailed(reason: "duplicate error parameter")
                }
                seenError = true
                if !value.isEmpty { returnedError = true }
            case "handoff":
                guard handoff == nil else {
                    throw MobileLoginError.callbackVerificationFailed(reason: "duplicate handoff parameter")
                }
                handoff = value
            case "code":
                guard code == nil else {
                    throw MobileLoginError.callbackVerificationFailed(reason: "duplicate code parameter")
                }
                code = value
            case "handoff_code":
                guard handoffCode == nil else {
                    throw MobileLoginError.callbackVerificationFailed(reason: "duplicate handoff_code parameter")
                }
                handoffCode = value
            default:
                break
            }
        }

        guard let returnedState, !returnedState.isEmpty else {
            throw MobileLoginError.callbackVerificationFailed(reason: "missing state parameter")
        }
        guard CloudMobileLogin.constantTimeEqual(returnedState, expectedState) else {
            throw MobileLoginError.callbackVerificationFailed(reason: "state mismatch")
        }
        guard !returnedError else {
            throw MobileLoginError.callbackVerificationFailed(reason: "sign-in was declined")
        }

        let resolved = (handoff ?? code ?? handoffCode ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !resolved.isEmpty else {
            throw MobileLoginError.callbackVerificationFailed(reason: "missing handoff code")
        }
        guard resolved.utf8.count <= maxTokenBytes, !hasControlChar(resolved) else {
            throw MobileLoginError.callbackVerificationFailed(reason: "invalid handoff code format")
        }

        return VerifiedCallback(
            handoffCode: resolved,
            canonicalCallbackURL: canonicalized.url,
            scheme: expectedScheme
        )
    }

    /// Rewrites only an already-verified native scheme (`goat2-native` / `goat2-native-dev`) to `goat2`
    /// for FFI parity verification against older `GoatClientCoreFFI.xcframework` binaries whose
    /// `ALLOWED_OAUTH_SCHEMES` predated `#6662`.
    private static func schemeMappedToProduction(canonicalURL: String, verifiedScheme: String) -> String? {
        guard var components = URLComponents(string: canonicalURL),
              components.scheme?.lowercased() == verifiedScheme else {
            return nil
        }
        components.scheme = "goat2"
        return components.string
    }

    /// Runs strict Swift verification first (canonicalizing bare `#` and `/callback/` and surfacing
    /// actionable diagnostics), then cross-checks with Rust FFI `verifyOauthCallback`.
    /// If FFI throws `isInvalidCallbackError(error) == true` on an already-verified `goat2-native`
    /// or `goat2-native-dev` callback, checks whether FFI accepts the exact same query & state under
    /// `goat2://oauth/callback` (handling stale xcframeworks without weakening validation).
    static func verifyWithFFIBridge(
        callbackURL: String,
        expectedRedirectURI: String,
        expectedState: String,
        isInvalidCallbackError: (any Error) -> Bool,
        ffiVerify: (_ callbackURL: String, _ expectedRedirectURI: String, _ expectedState: String) throws -> String
    ) throws -> String {
        let verified = try verify(
            callbackURL: callbackURL,
            expectedRedirectURI: expectedRedirectURI,
            expectedState: expectedState
        )
        do {
            let ffiCode = try ffiVerify(verified.canonicalCallbackURL, expectedRedirectURI, expectedState)
            guard CloudMobileLogin.constantTimeEqual(ffiCode, verified.handoffCode) else {
                throw MobileLoginError.callbackVerificationFailed(reason: "callback code mismatch")
            }
            return ffiCode
        } catch {
            if isInvalidCallbackError(error),
               nativePreviewSchemes.contains(verified.scheme),
               let mappedCallback = schemeMappedToProduction(
                   canonicalURL: verified.canonicalCallbackURL,
                   verifiedScheme: verified.scheme
               ) {
                let mappedCode = try ffiVerify(mappedCallback, "goat2://oauth/callback", expectedState)
                guard CloudMobileLogin.constantTimeEqual(mappedCode, verified.handoffCode) else {
                    throw MobileLoginError.callbackVerificationFailed(reason: "callback code mismatch")
                }
                GoatCoreLog.warning("Google sign-in FFI callback allowlist lacked '\(verified.scheme)'; verified via canonical parity check")
                return mappedCode
            }
            throw error
        }
    }
}

#if canImport(GoatClientCore)
import GoatClientCore

extension CutoverGatedGoatCoreClient: GoatCloudAccountProviding {
    public func makeCloudAccountClient() -> any CloudAccountClient { mobileAccount.get { LiveCloudAccountClient(client: self) } }
}

private struct MobileSession: Codable, Sendable {
    let accountId, email, phoneKey, keyRef: String
    let members: [CloudOfferedComputer]
    let entitlement: String?
    var roomKey: String?
    var relay: String?
}

private final class RoomPresence: PenAccountRoomEvents {
    private let lock = NSLock()
    private nonisolated(unsafe) var state: CloudRoomState = .connecting
    private nonisolated(unsafe) var availability: [String: Bool] = [:]
    private let account: String
    init(account: String) { self.account = account }

    func onPresence(roomId: String, snapshotJson: String) {
        struct Presence: Decodable {
            struct Node: Decodable { let nodeId: String; let online: Bool }
            let accountId: String
            let nodes: [Node]
        }
        guard let snapshot = try? JSONDecoder().decode(Presence.self, from: Data(snapshotJson.utf8)),
              snapshot.accountId == account else { return }
        lock.withLock {
            availability = Dictionary(snapshot.nodes.map { ($0.nodeId, $0.online) }, uniquingKeysWith: { _, last in last })
        }
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
    }

    func onState(roomId: String, state: String) {
        lock.withLock { self.state = CloudRoomState(rawValue: state) ?? .connecting }
    }

    func onError(roomId: String, message: String) { lock.withLock { state = .error } }

    func current() -> (CloudRoomState, [String: Bool]) { lock.withLock { (state, availability) } }
}

private struct UncheckedSendableBox<Value>: @unchecked Sendable {
    let value: Value
}

actor LiveCloudAccountClient: CloudAccountClient {
    private static let sessionKey = "signed-mobile-session"
    private static let ffiQueue = DispatchQueue(label: "si.goat.native.cloud-auth-ffi", qos: .userInitiated, attributes: .concurrent)

    private weak var client: CutoverGatedGoatCoreClient?
    private var service: GoatClientCore.PenPairingService?
    private var vault: MobileCloudVault?
    private var session: MobileSession?
    private var assertion: String?
    private var pending: CloudPendingApproval?
    private var browser: MobileLoginBrowser?
    private var authInFlight = false
    private var fence = MobileSessionFence()
    private var room: (id: String, events: RoomPresence)?

    init(client: CutoverGatedGoatCoreClient) { self.client = client }

    /// Runs synchronous blocking UniFFI network calls off the actor and Swift cooperative pool
    /// so `cancelBrowserSignIn()` and `loadSnapshot()` are never blocked during HTTP timeouts.
    private static func runBlockingFFI<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try Task.checkCancellation()
        return try await withCheckedThrowingContinuation { continuation in
            ffiQueue.async {
                do {
                    continuation.resume(returning: try work())
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    /// Extracts constant, secret-free diagnostic text from a `PenServiceError`.
    private static func penServiceDetail(_ error: any Error) -> String? {
        if case let PenServiceError.Failed(code: _, detail: detail) = error {
            let trimmed = detail.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.hasPrefix("login: ") {
                return String(trimmed.dropFirst("login: ".count))
            }
            return trimmed.isEmpty ? nil : trimmed
        }
        return nil
    }

    /// No Keychain, database, or FFI access at construction or during a synchronous capability read.
    private func context() async throws -> (LiveGoatCoreClient, MobileCloudVault, GoatClientCore.PenPairingService) {
        let token = fence.generation
        guard let client else { throw CancellationError() }
        let live = try await mobileLiveClient(client)
        try fence.check(token)
        if let vault, let service { return (live, vault, service) }
        var config = defaultPenPairingConfig()
        config.channel = live.identity.penChannel == .dev ? .dev : .release
        let service = GoatClientCore.PenPairingService(config: config)
        let vault = MobileCloudVault(group: live.identity.keychainAccessGroup)
        self.service = service
        self.vault = vault
        return (live, vault, service)
    }

    private func snapshot() -> CloudAccountSnapshot {
        guard let session else {
            let signingIn = authInFlight || browser != nil
            return CloudAccountSnapshot(
                status: signingIn ? .signingIn : .signedOut,
                roomState: .disconnected,
                browserSignIn: browser == nil ? .none : .inBrowser,
                supportsAppleSignIn: false
            )
        }
        let (state, availability) = room?.events.current() ?? (.disconnected, [:])
        return CloudAccountSnapshot(status: pending == nil ? .signedIn : .awaitingApproval, roomState: state,
            email: session.email, accountId: session.accountId,
            machines: session.members.map { CloudAccountMachine(nodeId: $0.nodeId, name: $0.name,
                online: availability[$0.nodeId] ?? true) }, pendingApproval: pending, supportsAppleSignIn: false)
    }

    private func save(_ value: MobileSession, _ vault: MobileCloudVault) throws {
        let data = try JSONEncoder().encode(value)
        try vault.writeMobileSecret(key: Self.sessionKey, value: String(decoding: data, as: UTF8.self))
        session = value
    }

    func loadSnapshot() async throws -> CloudAccountSnapshot {
        let (_, vault, service) = try await context()
        if session == nil, let raw = try vault.readMobileSecret(key: Self.sessionKey) {
            session = try JSONDecoder().decode(MobileSession.self, from: Data(raw.utf8))
        }
        if let pending, Self.now >= cloudApprovalDeadlineMs(pending) { self.pending = nil }
        if room == nil, let session, session.roomKey != nil { try? join(session, service) }
        return snapshot()
    }

    private static var now: Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    func startGoogleSignIn() async throws -> CloudAccountSnapshot {
        try await authenticate(restoring: nil, supersedeExisting: true)
    }

    private func authenticate(
        restoring: MobileSession?,
        supersedeExisting: Bool = false
    ) async throws -> CloudAccountSnapshot {
        guard !fence.signingOut else { throw MobileLoginError.refused }
        guard session?.accountId == restoring?.accountId else { throw MobileLoginError.accountMismatch }
        var supersededBrowser: MobileLoginBrowser?
        if authInFlight || browser != nil {
            guard supersedeExisting else { throw MobileLoginError.alreadyInProgress }
            supersededBrowser = browser
            browser = nil
        }
        fence.invalidate()
        let token = fence.generation
        authInFlight = true
        defer {
            if fence.generation == token {
                authInFlight = false
                self.browser = nil
            }
        }
        if let supersededBrowser {
            await supersededBrowser.cancel()
            try fence.check(token)
        }

        let (live, vault, service) = try await context()
        try fence.check(token)
        if restoring == nil, try vault.readMobileSecret(key: Self.sessionKey) != nil {
            authInFlight = false
            return try await loadSnapshot()
        }

        do {
            let identity: PenPhoneIdentityRecord
            do {
                identity = try restoring.map { try live.bridge.phoneIdentity(fromNoiseKeyB64: $0.phoneKey) }
                    ?? live.bridge.newPhoneIdentity()
            } catch {
                GoatCoreLog.warning("Google sign-in failed at stage=phone_identity error=\(type(of: error))")
                throw MobileLoginError.deviceStartFailed(detail: "phone identity unavailable")
            }

            let scheme = CloudMobileLogin.normalizedScheme(live.identity.urlScheme)
            let deviceName = LiveGoatCoreClientPairing.sanitizedDeviceName()
            let serviceBox = UncheckedSendableBox(value: service)
            let started: String
            do {
                started = try await Self.runBlockingFFI {
                    try serviceBox.value.startDeviceLogin(
                        noiseKeyB64: identity.noiseKeyB64,
                        loginUrl: CloudMobileLogin.origin,
                        provider: "google",
                        deviceName: deviceName,
                        timeoutMs: 20_000
                    )
                }
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                let detail = Self.penServiceDetail(error)
                GoatCoreLog.warning("Google sign-in failed at stage=device_start detail=\(detail ?? "unknown")")
                throw MobileLoginError.deviceStartFailed(detail: detail)
            }
            try fence.check(token)

            let login = try CloudMobileLogin(start: started, scheme: scheme)
            let browser = await MainActor.run { MobileLoginBrowser() }
            try fence.check(token)
            self.browser = browser

            let callback: URL
            do {
                callback = try await browser.open(login.url, scheme: login.scheme)
            } catch is MobileLoginBrowserUserCancelled {
                try fence.check(token)
                self.browser = nil
                authInFlight = false
                if restoring == nil {
                    return snapshot()
                }
                throw CancellationError()
            } catch let loginError as MobileLoginError {
                GoatCoreLog.warning("Google sign-in failed at stage=browser error=\(loginError)")
                throw loginError
            }
            try fence.check(token)
            self.browser = nil

            let handoffCode: String
            do {
                handoffCode = try CloudOAuthCallbackVerifier.verifyWithFFIBridge(
                    callbackURL: callback.absoluteString,
                    expectedRedirectURI: login.redirect,
                    expectedState: login.state,
                    isInvalidCallbackError: { error in
                        if case FfiCloudAuthError.InvalidCallback = error { return true }
                        return false
                    },
                    ffiVerify: { canonicalCallback, redirectURI, state in
                        try vault.manager().verifyOauthCallback(
                            callbackUrl: canonicalCallback,
                            expectedRedirectUri: redirectURI,
                            expectedState: state
                        ).code()
                    }
                )
            } catch let loginError as MobileLoginError {
                GoatCoreLog.warning("Google sign-in failed at stage=callback_verify error=\(loginError)")
                throw loginError
            } catch let ffiError as FfiCloudAuthError {
                if case .SecretStoreLocked = ffiError {
                    GoatCoreLog.warning("Google sign-in failed at stage=callback_verify reason=keychain_locked")
                    throw MobileLoginError.keychainLocked
                }
                let reason = Self.callbackFailureReason(ffiError)
                GoatCoreLog.warning("Google sign-in failed at stage=callback_verify reason=\(reason)")
                throw MobileLoginError.callbackVerificationFailed(reason: reason)
            } catch {
                GoatCoreLog.warning("Google sign-in failed at stage=callback_verify error=\(type(of: error))")
                throw MobileLoginError.callbackVerificationFailed(reason: "callback verification error")
            }

            try await login.redeem(handoffCode)
            try fence.check(token)

            var interval = login.interval
            while ContinuousClock.now < login.deadline {
                let raw: String
                do {
                    raw = try await Self.runBlockingFFI {
                        try serviceBox.value.pollDeviceToken(
                            noiseKeyB64: identity.noiseKeyB64,
                            loginUrl: CloudMobileLogin.origin,
                            deviceCode: login.deviceCode,
                            timeoutMs: 15_000
                        )
                    }
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    let detail = Self.penServiceDetail(error)
                    GoatCoreLog.warning("Google sign-in failed at stage=token_poll detail=\(detail ?? "unknown")")
                    throw MobileLoginError.tokenPollFailed(detail: detail)
                }
                try fence.check(token)

                let answer = try CloudDeviceTokenPollResponse.decode(raw)
                if answer.pending {
                    if answer.slowDown == true { interval = min(interval + 5, 30) }
                    try await Task.sleep(for: .seconds(interval))
                    try fence.check(token)
                    continue
                }
                guard let account = answer.accountId, !account.isEmpty,
                      let assertion = answer.assertionJson, !assertion.isEmpty else {
                    GoatCoreLog.warning("Google sign-in failed at stage=token_poll reason=missing_assertion")
                    throw MobileLoginError.tokenPollFailed(detail: "incomplete sign-in assertion")
                }
                guard ContinuousClock.now < login.deadline else {
                    throw MobileLoginError.tokenPollTimedOut
                }
                // The signed-device protocol supplies a machine-admission assertion, never an OAuth bearer token.
                guard restoring == nil || restoring?.accountId == account else {
                    throw MobileLoginError.accountMismatch
                }
                let value = MobileSession(
                    accountId: account,
                    email: answer.email ?? "",
                    phoneKey: identity.noiseKeyB64,
                    keyRef: restoring?.keyRef ?? ("goat.native.cloud.identity." + UUID().uuidString),
                    members: answer.members ?? [],
                    entitlement: answer.entitlement,
                    roomKey: restoring?.roomKey,
                    relay: restoring?.relay
                )
                try save(value, vault)
                self.assertion = assertion
                authInFlight = false
                return snapshot()
            }
            throw MobileLoginError.tokenPollTimedOut
        } catch is CancellationError {
            throw CancellationError()
        } catch let loginError as MobileLoginError {
            throw loginError
        } catch {
            GoatCoreLog.warning("Google sign-in failed unexpectedly error=\(type(of: error))")
            throw MobileLoginError.refused
        }
    }

    private static func callbackFailureReason(_ error: FfiCloudAuthError) -> String {
        switch error {
        case .InvalidCallback(reason: let reason):
            return reason
        case .Conflict:
            return "auth vault conflict"
        case .SecretStoreLocked:
            return "device is locked"
        case .SecretStoreFailed:
            return "keychain unavailable"
        case .OriginRejected:
            return "origin rejected"
        case .InvalidInput:
            return "invalid callback parameters"
        case .Internal, .Poisoned, .SignedOut, .DpopFailed, .TokenRefreshFailed, .DpopSignerLocked, .DpopSignerFailed:
            return "invalid callback"
        }
    }

    func continueBrowserSignIn() async throws -> CloudAccountSnapshot {
        if browser != nil || authInFlight { return snapshot() }
        return try await startGoogleSignIn()
    }

    func cancelBrowserSignIn() async throws -> CloudAccountSnapshot {
        fence.invalidate()
        authInFlight = false
        let previous = browser
        browser = nil
        await previous?.cancel()
        return snapshot()
    }

    func startAppleSignIn() async throws -> CloudAccountSnapshot { throw MobileLoginError.refused }

    private func dial(_ member: CloudOfferedComputer, in session: MobileSession) -> PenServiceDial {
        PenServiceDial(nodeId: member.nodeId, remoteNoisePubB64: member.noisePub, localNoiseKeyB64: session.phoneKey,
            relays: member.relays, direct: [], service: "goat2", timeoutMs: 15_000)
    }

    func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot {
        let (_, _, service) = try await context()
        guard let saved = session, let selected = saved.members.first(where: { $0.nodeId == nodeId }) else {
            throw MobileLoginError.refused
        }
        if assertion == nil {
            // The admission assertion is session-only. Refresh it with the same phone and account.
            _ = try await authenticate(restoring: saved)
        }
        guard let session, session.keyRef == saved.keyRef, !fence.signingOut,
              let member = session.members.first(where: { $0.nodeId == nodeId && $0.noisePub == selected.noisePub }),
              let assertion else { throw MobileLoginError.refused }
        struct Admission: Decodable { let requestId, nodeId, noisePub, code, expiresAt: String }
        do {
            let serviceBox = UncheckedSendableBox(value: service)
            let dialBox = UncheckedSendableBox(value: dial(member, in: session))
            let deviceName = LiveGoatCoreClientPairing.sanitizedDeviceName()
            let raw = try await Self.runBlockingFFI {
                try serviceBox.value.requestAccountPhoneAdmit(
                    dial: dialBox.value,
                    assertionJson: assertion,
                    deviceName: deviceName,
                    platform: "ios"
                )
            }
            let result = try JSONDecoder().decode(Admission.self, from: Data(raw.utf8))
            let expiry = (try? Date(result.expiresAt, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
                ?? (try? Date(result.expiresAt, strategy: .iso8601))
            guard result.nodeId == nodeId, result.noisePub == member.noisePub, !result.requestId.isEmpty,
                  let expiry, expiry.timeIntervalSinceNow > 0, result.code.count == 6,
                  result.code.utf8.allSatisfy({ (48...57).contains($0) }) else { throw MobileLoginError.refused }
            pending = CloudPendingApproval(requestId: result.requestId, nodeId: nodeId, machineName: member.name,
                code: result.code, expiresAtMs: Int64(expiry.timeIntervalSince1970 * 1000), startedAtMs: Self.now)
            return snapshot()
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            // The transport intentionally does not expose a structured assertion-expired code.
            // Reauthenticate on the next explicit Connect instead of replaying a refused assertion.
            self.assertion = nil
            throw MobileLoginError.refused
        }
    }

    func completeApprovedMachineConnection(nodeId: String) async throws -> CloudAccountSnapshot? {
        guard let expected = pending?.requestId else { return nil }
        let (live, vault, service) = try await context()
        guard var current = session, let pending, pending.requestId == expected, pending.nodeId == nodeId,
              Self.now < cloudApprovalDeadlineMs(pending),
              let member = current.members.first(where: { $0.nodeId == nodeId }) else { return nil }
        let serviceBox = UncheckedSendableBox(value: service)
        let requestBox = UncheckedSendableBox(value: dial(member, in: current))
        guard let raw = try? await Self.runBlockingFFI({ try serviceBox.value.fetchAccountRoomKey(dial: requestBox.value) }),
              let answer = LiveGoatCoreClientProjections.parseJSONObject(raw),
              answer["status"] as? Int == 200 else { return nil }
        guard answer["accountId"] as? String == current.accountId, let roomKey = answer["roomKey"] as? String,
              let hello = try? await Self.runBlockingFFI({ try serviceBox.value.pairReadFirstFrame(dial: requestBox.value, wsPath: "/ws", timeoutMs: 10_000) }),
              let frame = LiveGoatCoreClientProjections.parseJSONObject(hello),
              frame["type"] as? String == "phone_hello", frame["trustLevel"] as? String == "owner",
              let env = frame["environmentId"] as? String, !env.isEmpty,
              Self.now < cloudApprovalDeadlineMs(pending), !Task.isCancelled else { throw MobileLoginError.refused }
        current.roomKey = roomKey
        current.relay = (answer["relayUrl"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? member.relays.first
        try live.admitMobileAccountHost(member: member, environment: env, session: current)
        try save(current, vault)
        self.pending = nil
        try? join(current, service)
        return snapshot()
    }

    private func join(_ session: MobileSession, _ service: GoatClientCore.PenPairingService) throws {
        if let room { service.stopAccountRoom(roomId: room.id); self.room = nil }
        guard let key = session.roomKey, let relay = session.relay else { throw MobileLoginError.refused }
        let events = RoomPresence(account: session.accountId)
        do {
            let id = try service.subscribeAccountRoom(noiseKeyB64: session.phoneKey, accountId: session.accountId,
                roomKeyB64: key, relayUrl: relay, entitlement: session.entitlement ?? "", events: events)
            room = (id, events)
        } catch { throw MobileLoginError.refused }
    }

    func signOut() async throws -> CloudAccountSnapshot {
        try fence.beginSignOut()
        defer { fence.endSignOut() }
        authInFlight = false
        let previous = browser
        browser = nil
        pending = nil
        assertion = nil
        await previous?.cancel()
        guard let client, let vault, let service else { throw MobileLoginError.refused }
        let live = try await mobileLiveClient(client)
        if let room { service.stopAccountRoom(roomId: room.id); self.room = nil }
        if let session {
            try await live.forgetMobileAccountHosts(keyRef: session.keyRef)
        }
        try vault.removeMobileSecret(key: Self.sessionKey)
        assertion = nil
        session = nil
        pending = nil
        return snapshot()
    }
}

extension LiveGoatCoreClient {
    fileprivate func admitMobileAccountHost(member: CloudOfferedComputer, environment: String, session: MobileSession) throws {
        do {
            try admitCloudAccountMachine(
                environmentID: environment,
                nodeID: member.nodeId,
                displayName: member.name,
                remoteNoisePubB64: member.noisePub,
                relays: member.relays,
                phoneKey: session.phoneKey,
                keyRef: session.keyRef
            )
        } catch {
            throw MobileLoginError.refused
        }
    }

    fileprivate func forgetMobileAccountHosts(keyRef: String) async throws {
        guard keyRef.hasPrefix("goat.native.cloud.identity.") else { throw MobileLoginError.refused }
        let hosts = lock.withLock { pairedMachines.values.filter { $0.phoneKeyRef == keyRef }.map(\.environmentID) }
        for id in hosts { _ = try await removeMachine(id: id) }
        guard machineStore.deletePhoneNoiseKey(forKeyRef: keyRef) else { throw MobileLoginError.refused }
    }
}
#endif
