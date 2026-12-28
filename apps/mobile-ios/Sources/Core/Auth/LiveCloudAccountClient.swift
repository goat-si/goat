import Foundation
import Security

/// Strict, fail-closed Google/Cloud OAuth callback verifier shared between production
/// `LiveCloudAccountClient` and SwiftPM unit tests (independent of `#if canImport(GoatClientCore)`).
///
/// Canonicalizes ONLY two benign browser/server redirect artifacts that Rust `validator.rs`
/// rejects (`#` empty trailing fragment and `/callback/` trailing slash), delegates query/state
/// validation to `CloudMobileLogin.verifyCallbackURL` (single Swift source of truth), enforces
/// C0/C1/LS/PS control-char and 16 KiB token bounds, and cross-checks with Rust
/// `CloudAuthManagerHandle.verifyOauthCallback` (with stale-xcframework scheme parity fallback).
enum CloudOAuthCallbackVerifier {
    private static let maxTokenBytes = 16 * 1024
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
            guard fragment.isEmpty else { return (trimmed, true) }
            // Strip bare trailing `#` (empty fragment) to match JS `URL.hash == ""` in RN `mobileOAuth.ts:350`.
            components.fragment = nil
        }
        if let scheme = components.scheme { components.scheme = scheme.lowercased() }
        if let host = components.host { components.host = host.lowercased() }
        if components.path == "/callback/" { components.path = "/callback" }
        guard let normalized = components.string else { return nil }
        return (normalized, false)
    }

    /// Strict fail-closed verification returning both the verified handoff code and canonical URL.
    /// Never echoes raw state, handoff codes, or query strings in error reasons.
    static func verify(
        callbackURL: String,
        expectedRedirectURI: String,
        expectedState: String
    ) throws -> VerifiedCallback {
        guard !hasControlChar(expectedState),
              let expectedScheme = URLComponents(string: expectedRedirectURI)?.scheme?.lowercased() else {
            throw MobileLoginError.callbackVerificationFailed(reason: "invalid expected session parameters")
        }
        guard let canonicalized = canonicalizeCallbackURL(callbackURL) else {
            throw MobileLoginError.callbackVerificationFailed(reason: "malformed callback URL")
        }
        guard !canonicalized.hasNonEmptyFragment else {
            throw MobileLoginError.callbackVerificationFailed(reason: "unexpected URL fragment")
        }
        let resolved = try CloudMobileLogin.verifyCallbackURL(
            canonicalized.url,
            expectedRedirect: expectedRedirectURI,
            expectedState: expectedState
        )
        guard resolved.utf8.count <= maxTokenBytes, !hasControlChar(resolved) else {
            throw MobileLoginError.callbackVerificationFailed(reason: "invalid handoff code format")
        }
        return VerifiedCallback(
            handoffCode: resolved,
            canonicalCallbackURL: canonicalized.url,
            scheme: expectedScheme
        )
    }

    private static func schemeMappedToProduction(canonicalURL: String, verifiedScheme: String) -> String? {
        guard var components = URLComponents(string: canonicalURL),
              components.scheme?.lowercased() == verifiedScheme else {
            return nil
        }
        components.scheme = "goat2"
        return components.string
    }

    /// Runs strict Swift canonicalization & diagnostics first, then cross-checks with Rust FFI
    /// `CloudAuthManagerHandle.verifyOauthCallback` (with canonical `goat2://` parity fallback for
    /// older xcframework builds predating `#6662` `goat2-native` / `goat2-native-dev` allowlist).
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
    var provider: String?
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
    /// Retained on the actor (never inside `MobileCloudVault`) so ownership stays strictly acyclic
    /// (`LiveCloudAccountClient -> CloudAuthManagerHandle -> MobileCloudVault`) while keeping
    /// Rust's `Weak<BoundVault>` registry and in-memory `dpop_nonces` cache alive across calls.
    private var cloudAuthManager: CloudAuthManagerHandle?
    private var session: MobileSession?
    private var assertion: String?
    private var pending: CloudPendingApproval?
    private var browser: MobileLoginBrowser?
    private var appleAuthorizer: (any AppleSignInAuthorizing)?
    private let makeAppleAuthorizer: @MainActor () -> any AppleSignInAuthorizing
    private var authInFlight = false
    private var fence = MobileSessionFence()
    private var room: (id: String, events: RoomPresence)?

    init(
        client: CutoverGatedGoatCoreClient,
        makeAppleAuthorizer: @escaping @MainActor () -> any AppleSignInAuthorizing = { SystemAppleSignInAuthorizer() }
    ) {
        self.client = client
        self.makeAppleAuthorizer = makeAppleAuthorizer
    }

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
        guard case let PenServiceError.Failed(code: _, detail: detail) = error else { return nil }
        let trimmed = detail.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("login: ") { return String(trimmed.dropFirst("login: ".count)) }
        return trimmed.isEmpty ? nil : trimmed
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
                supportsAppleSignIn: AppleSignInCoordinator.supportsNativeAppleSignIn
            )
        }
        let (state, availability) = room?.events.current() ?? (.disconnected, [:])
        return CloudAccountSnapshot(
            status: pending == nil ? .signedIn : .awaitingApproval,
            roomState: state,
            email: session.email,
            accountId: session.accountId,
            machines: session.members.map {
                CloudAccountMachine(nodeId: $0.nodeId, name: $0.name, online: availability[$0.nodeId] ?? true)
            },
            pendingApproval: pending,
            supportsAppleSignIn: AppleSignInCoordinator.supportsNativeAppleSignIn
        )
    }

    private func save(_ value: MobileSession, _ vault: MobileCloudVault) throws {
        let data = try JSONEncoder().encode(value)
        try vault.writeMobileSecret(key: Self.sessionKey, value: String(decoding: data, as: UTF8.self))
        session = value
    }

    func loadSnapshot() async throws -> CloudAccountSnapshot {
        let (_, vault, service) = try await context()
        if session == nil, let raw = try vault.readMobileSecret(key: Self.sessionKey) {
            let decoded = try JSONDecoder().decode(MobileSession.self, from: Data(raw.utf8))
            session = decoded
            CloudAuthSessionNotification.postSessionUpdated(
                accountID: decoded.accountId,
                entitlement: decoded.entitlement
            )
        }
        if let pending, Self.now >= cloudApprovalDeadlineMs(pending) { self.pending = nil }
        if room == nil, let session, session.roomKey != nil { try? join(session, service) }
        return snapshot()
    }

    private static var now: Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    func startGoogleSignIn() async throws -> CloudAccountSnapshot {
        try await authenticate(provider: .google, restoring: nil, supersedeExisting: true)
    }

    private enum SignInProvider { case google, apple }

    private func authenticate(
        provider: SignInProvider,
        restoring: MobileSession?,
        supersedeExisting: Bool = false
    ) async throws -> CloudAccountSnapshot {
        guard !fence.signingOut else { throw MobileLoginError.refused }
        if provider == .apple, !AppleSignInCoordinator.supportsNativeAppleSignIn { throw MobileLoginError.refused }
        guard session?.accountId == restoring?.accountId else { throw MobileLoginError.accountMismatch }
        var supersededBrowser: MobileLoginBrowser?
        var supersededApple: (any AppleSignInAuthorizing)?
        if authInFlight || browser != nil || appleAuthorizer != nil {
            guard supersedeExisting else { throw MobileLoginError.alreadyInProgress }
            supersededBrowser = browser
            supersededApple = appleAuthorizer
            browser = nil
            appleAuthorizer = nil
        }
        fence.invalidate()
        let token = fence.generation
        authInFlight = true
        defer {
            if fence.generation == token {
                authInFlight = false
                self.browser = nil
                self.appleAuthorizer = nil
            }
        }
        if let supersededBrowser { await supersededBrowser.cancel() }
        if let supersededApple { await supersededApple.cancel() }
        try fence.check(token)

        let (live, vault, service) = try await context()
        try fence.check(token)
        if restoring == nil, try vault.readMobileSecret(key: Self.sessionKey) != nil {
            authInFlight = false
            return try await loadSnapshot()
        }

        do {
            let identity = try resolvePhoneIdentity(restoring: restoring, bridge: live.bridge)
            let completed: (account: String, email: String, members: [CloudOfferedComputer], entitlement: String?, assertion: String, providerName: String)
            switch provider {
            case .google:
                completed = try await performGoogleSignIn(live: live, vault: vault, service: service, identity: identity, restoring: restoring, token: token)
            case .apple:
                let authorizer = await MainActor.run { makeAppleAuthorizer() }
                try fence.check(token)
                self.appleAuthorizer = authorizer
                let verified = try await AppleSignInCoordinator.signIn(
                    noiseKeyB64: identity.noiseKeyB64,
                    loginUrl: CloudMobileLogin.origin,
                    deviceName: LiveGoatCoreClientPairing.sanitizedDeviceName(),
                    restoringAccountID: restoring?.accountId,
                    authorizer: authorizer,
                    exchanger: PenPairingAppleTokenExchanger(service: service, queue: Self.ffiQueue)
                )
                try fence.check(token)
                self.appleAuthorizer = nil
                completed = (verified.accountId, verified.email, verified.members, verified.entitlement, verified.assertionJson, "apple")
            }
            let value = MobileSession(
                accountId: completed.account,
                email: completed.email,
                phoneKey: identity.noiseKeyB64,
                keyRef: restoring?.keyRef ?? ("goat.native.cloud.identity." + UUID().uuidString),
                members: completed.members,
                entitlement: completed.entitlement,
                roomKey: restoring?.roomKey,
                relay: restoring?.relay,
                provider: completed.providerName
            )
            try save(value, vault)
            self.assertion = completed.assertion
            authInFlight = false
            return snapshot()
        } catch is MobileLoginBrowserUserCancelled {
            try fence.check(token)
            self.browser = nil
            self.appleAuthorizer = nil
            authInFlight = false
            if restoring == nil { return snapshot() }
            throw CancellationError()
        } catch is CancellationError {
            throw CancellationError()
        } catch let loginError as MobileLoginError {
            if provider == .apple { GoatCoreLog.warning("Apple sign-in failed error=\(loginError)") }
            throw loginError
        } catch {
            GoatCoreLog.warning("\(provider == .apple ? "Apple" : "Google") sign-in failed unexpectedly error=\(type(of: error))")
            throw MobileLoginError.refused
        }
    }

    private func performGoogleSignIn(
        live: LiveGoatCoreClient,
        vault: MobileCloudVault,
        service: GoatClientCore.PenPairingService,
        identity: PenPhoneIdentityRecord,
        restoring: MobileSession?,
        token: UUID
    ) async throws -> (account: String, email: String, members: [CloudOfferedComputer], entitlement: String?, assertion: String, providerName: String) {
        let scheme = CloudMobileLogin.normalizedScheme(live.identity.urlScheme)
        let deviceName = LiveGoatCoreClientPairing.sanitizedDeviceName()
        let serviceBox = UncheckedSendableBox(value: service)
        let started = try await startRustDeviceLogin(serviceBox: serviceBox, noiseKeyB64: identity.noiseKeyB64, deviceName: deviceName)
        try fence.check(token)

        let login = try CloudMobileLogin(start: started, scheme: scheme)
        let browser = await MainActor.run { MobileLoginBrowser() }
        try fence.check(token)
        self.browser = browser

        let callback: URL
        do {
            callback = try await browser.open(login.url, scheme: login.scheme)
        } catch let loginError as MobileLoginError {
            GoatCoreLog.warning("Google sign-in failed at stage=browser error=\(loginError)")
            throw loginError
        }
        try fence.check(token)
        self.browser = nil

        let handoffCode = try verifyOAuthCallbackWithRust(callbackURL: callback.absoluteString, redirectURI: login.redirect, state: login.state, vault: vault)
        try await login.redeem(handoffCode)
        try fence.check(token)

        var interval = login.interval
        while ContinuousClock.now < login.deadline {
            let raw = try await pollRustDeviceToken(serviceBox: serviceBox, noiseKeyB64: identity.noiseKeyB64, deviceCode: login.deviceCode)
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
            guard ContinuousClock.now < login.deadline else { throw MobileLoginError.tokenPollTimedOut }
            guard restoring == nil || restoring?.accountId == account else { throw MobileLoginError.accountMismatch }
            return (account, answer.email ?? "", answer.members ?? [], answer.entitlement, assertion, "google")
        }
        throw MobileLoginError.tokenPollTimedOut
    }

    private func resolvePhoneIdentity(
        restoring: MobileSession?,
        bridge: any NativeClientBridgeProtocol
    ) throws -> PenPhoneIdentityRecord {
        do {
            return try restoring.map { try bridge.phoneIdentity(fromNoiseKeyB64: $0.phoneKey) }
                ?? bridge.newPhoneIdentity()
        } catch {
            GoatCoreLog.warning("Google sign-in failed at stage=phone_identity error=\(type(of: error))")
            throw MobileLoginError.deviceStartFailed(detail: "phone identity unavailable")
        }
    }

    private func startRustDeviceLogin(
        serviceBox: UncheckedSendableBox<GoatClientCore.PenPairingService>,
        noiseKeyB64: String,
        deviceName: String
    ) async throws -> String {
        do {
            return try await Self.runBlockingFFI {
                try serviceBox.value.startDeviceLogin(
                    noiseKeyB64: noiseKeyB64,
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
    }

    private func pollRustDeviceToken(
        serviceBox: UncheckedSendableBox<GoatClientCore.PenPairingService>,
        noiseKeyB64: String,
        deviceCode: String
    ) async throws -> String {
        do {
            return try await Self.runBlockingFFI {
                try serviceBox.value.pollDeviceToken(
                    noiseKeyB64: noiseKeyB64,
                    loginUrl: CloudMobileLogin.origin,
                    deviceCode: deviceCode,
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
    }

    private func cloudAuthHandle(using vault: MobileCloudVault) throws -> CloudAuthManagerHandle {
        if let cloudAuthManager { return cloudAuthManager }
        let created = try vault.manager()
        cloudAuthManager = created
        return created
    }

    private func verifyOAuthCallbackWithRust(
        callbackURL: String,
        redirectURI: String,
        state: String,
        vault: MobileCloudVault
    ) throws -> String {
        do {
            let manager = try cloudAuthHandle(using: vault)
            return try CloudOAuthCallbackVerifier.verifyWithFFIBridge(
                callbackURL: callbackURL,
                expectedRedirectURI: redirectURI,
                expectedState: state,
                isInvalidCallbackError: { error in
                    if case FfiCloudAuthError.InvalidCallback = error { return true }
                    return false
                },
                ffiVerify: { canonicalCallback, expectedRedirect, expectedState in
                    try manager
                        .verifyOauthCallback(
                            callbackUrl: canonicalCallback,
                            expectedRedirectUri: expectedRedirect,
                            expectedState: expectedState
                        )
                        .code()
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
    }

    private static func callbackFailureReason(_ error: FfiCloudAuthError) -> String {
        switch error {
        case .InvalidCallback(reason: let reason): return reason
        case .Conflict: return "auth vault conflict"
        case .SecretStoreLocked: return "device is locked"
        case .SecretStoreFailed: return "keychain unavailable"
        case .OriginRejected: return "origin rejected"
        case .InvalidInput: return "invalid callback parameters"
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
        let previousBrowser = browser
        let previousApple = appleAuthorizer
        browser = nil
        appleAuthorizer = nil
        await previousBrowser?.cancel()
        await previousApple?.cancel()
        return snapshot()
    }

    func startAppleSignIn() async throws -> CloudAccountSnapshot {
        try await authenticate(provider: .apple, restoring: nil, supersedeExisting: true)
    }

    /// Forwards network/lifecycle transitions to Rust `PenPairingService.updateAccountRoomNetworkState`.
    func updateRoomNetworkState(_ state: CloudRoomNetworkState) {
        guard let room, let service else { return }
        try? service.updateAccountRoomNetworkState(roomId: room.id, state: state.rawValue)
    }

    /// Computes RFC 7638 DPoP key thumbprint (`jkt`) through the retained Rust `CloudAuthManagerHandle`.
    func dpopPublicKeyThumbprint() async throws -> String {
        let (_, vault, _) = try await context()
        let managerBox = UncheckedSendableBox(value: try cloudAuthHandle(using: vault))
        return try await Self.runBlockingFFI { try managerBox.value.publicKeyThumbprint() }
    }

    /// Records a server-issued `DPoP-Nonce` header for the target origin inside the retained Rust `CloudAuthManagerHandle`.
    func recordDpopNonce(targetURL: String, nonce: String) async throws -> String {
        let (_, vault, _) = try await context()
        let managerBox = UncheckedSendableBox(value: try cloudAuthHandle(using: vault))
        return try await Self.runBlockingFFI {
            try managerBox.value.recordDpopNonce(targetUrl: targetURL, nonce: nonce)
        }
    }

    /// Mints an RFC 9449 DPoP proof JWT signed by `DpopSignerBridge` through the retained Rust `CloudAuthManagerHandle`.
    func mintDpopProofJWT(
        httpMethod: String,
        targetURL: String,
        nonce: String? = nil,
        issuedAtSecs: UInt64 = UInt64(max(0, Date().timeIntervalSince1970)),
        bindAccessToken: Bool = false
    ) async throws -> String {
        let (_, vault, _) = try await context()
        let managerBox = UncheckedSendableBox(value: try cloudAuthHandle(using: vault))
        return try await Self.runBlockingFFI {
            try managerBox.value.mintDpopProof(
                httpMethod: httpMethod,
                targetUrl: targetURL,
                nonce: nonce,
                issuedAtSecs: issuedAtSecs,
                bindAccessToken: bindAccessToken
            ).proofJwt()
        }
    }

    private func dial(_ member: CloudOfferedComputer, in session: MobileSession) -> PenServiceDial {
        PenServiceDial(
            nodeId: member.nodeId, remoteNoisePubB64: member.noisePub, localNoiseKeyB64: session.phoneKey,
            relays: member.relays, direct: [], service: "goat2", timeoutMs: 15_000
        )
    }

    func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot {
        let (_, _, service) = try await context()
        guard let saved = session, let selected = saved.members.first(where: { $0.nodeId == nodeId }) else {
            throw MobileLoginError.refused
        }
        if assertion == nil {
            let provider: SignInProvider = saved.provider == "apple" ? .apple : .google
            _ = try await authenticate(provider: provider, restoring: saved)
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
                    dial: dialBox.value, assertionJson: assertion, deviceName: deviceName, platform: "ios"
                )
            }
            let result = try JSONDecoder().decode(Admission.self, from: Data(raw.utf8))
            let expiry = (try? Date(result.expiresAt, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
                ?? (try? Date(result.expiresAt, strategy: .iso8601))
            guard result.nodeId == nodeId, result.noisePub == member.noisePub, !result.requestId.isEmpty,
                  let expiry, expiry.timeIntervalSinceNow > 0, result.code.count == 6,
                  result.code.utf8.allSatisfy({ (48...57).contains($0) }) else { throw MobileLoginError.refused }
            pending = CloudPendingApproval(
                requestId: result.requestId, nodeId: nodeId, machineName: member.name, code: result.code,
                expiresAtMs: Int64(saturating: expiry.timeIntervalSince1970 * 1000), startedAtMs: Self.now
            )
            return snapshot()
        } catch is CancellationError {
            throw CancellationError()
        } catch {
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
            let id = try service.subscribeAccountRoom(
                noiseKeyB64: session.phoneKey, accountId: session.accountId, roomKeyB64: key,
                relayUrl: relay, entitlement: session.entitlement ?? "", events: events
            )
            room = (id, events)
        } catch { throw MobileLoginError.refused }
    }

    func signOut() async throws -> CloudAccountSnapshot {
        try fence.beginSignOut()
        defer { fence.endSignOut() }
        authInFlight = false
        let previous = browser
        let previousApple = appleAuthorizer
        browser = nil
        appleAuthorizer = nil
        pending = nil
        assertion = nil
        await previous?.cancel()
        await previousApple?.cancel()
        guard let client, let vault, let service else { throw MobileLoginError.refused }
        let live = try await mobileLiveClient(client)
        if let room { service.stopAccountRoom(roomId: room.id); self.room = nil }
        if let session {
            try await live.forgetMobileAccountHosts(keyRef: session.keyRef)
        }
        let activeManager = self.cloudAuthManager
        self.cloudAuthManager = nil
        do {
            let manager = try activeManager ?? vault.manager()
            let managerBox = UncheckedSendableBox(value: manager)
            try await Self.runBlockingFFI { try managerBox.value.signOut() }
        } catch let ffiError as FfiCloudAuthError {
            if case .SecretStoreLocked = ffiError {
                GoatCoreLog.warning("Cloud auth vault sign-out failed reason=keychain_locked")
                throw MobileLoginError.keychainLocked
            }
            GoatCoreLog.warning("Cloud auth vault sign-out failed reason=\(Self.callbackFailureReason(ffiError))")
        } catch {
            GoatCoreLog.warning("Cloud auth vault sign-out failed error=\(type(of: error))")
        }
        try vault.removeMobileSecret(key: Self.sessionKey)
        let serviceBox = UncheckedSendableBox(value: service)
        self.service = nil
        await withCheckedContinuation { continuation in
            Self.ffiQueue.async {
                serviceBox.value.shutdown()
                continuation.resume()
            }
        }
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
                environmentID: environment, nodeID: member.nodeId, displayName: member.name,
                remoteNoisePubB64: member.noisePub, relays: member.relays,
                phoneKey: session.phoneKey, keyRef: session.keyRef
            )
        } catch { throw MobileLoginError.refused }
    }

    fileprivate func forgetMobileAccountHosts(keyRef: String) async throws {
        guard keyRef.hasPrefix("goat.native.cloud.identity.") else { throw MobileLoginError.refused }
        let hosts = lock.withLock { pairedMachines.values.filter { $0.phoneKeyRef == keyRef }.map(\.environmentID) }
        for id in hosts { _ = try await removeMachine(id: id) }
        guard machineStore.deletePhoneNoiseKey(forKeyRef: keyRef) else { throw MobileLoginError.refused }
    }
}
#endif
