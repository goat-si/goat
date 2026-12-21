import AuthenticationServices
import Foundation
import Security
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Fresh per-attempt Sign in with Apple request challenge matching RN `mobileAppleSignIn.ts:17-23`.
struct AppleSignInRequest: Equatable, Sendable {
    static let randomByteCount = 32

    let state: String
    let nonce: String

    static func generate(
        randomBytes: (_ count: Int) throws -> Data = defaultSecureRandom
    ) throws -> AppleSignInRequest {
        let stateData = try randomBytes(randomByteCount)
        let nonceData = try randomBytes(randomByteCount)
        guard stateData.count == randomByteCount, nonceData.count == randomByteCount else {
            throw MobileLoginError.invalidLoginChallenge(reason: "secure random unavailable")
        }
        let state = hexEncoded(stateData)
        let nonce = hexEncoded(nonceData)
        guard !CloudMobileLogin.constantTimeEqual(state, nonce) else {
            throw MobileLoginError.invalidLoginChallenge(reason: "duplicate challenge entropy")
        }
        return AppleSignInRequest(state: state, nonce: nonce)
    }

    static func defaultSecureRandom(count: Int) throws -> Data {
        var bytes = [UInt8](repeating: 0, count: count)
        guard SecRandomCopyBytes(kSecRandomDefault, count, &bytes) == errSecSuccess else {
            throw MobileLoginError.invalidLoginChallenge(reason: "secure random unavailable")
        }
        return Data(bytes)
    }

    static func hexEncoded(_ data: Data) -> String {
        let hexChars = Array("0123456789abcdef".utf8)
        var out = [UInt8]()
        out.reserveCapacity(data.count * 2)
        for byte in data {
            out.append(hexChars[Int(byte >> 4)])
            out.append(hexChars[Int(byte & 0x0F)])
        }
        return String(decoding: out, as: UTF8.self)
    }
}

/// Credential material returned by Sign in with Apple (`ASAuthorizationAppleIDCredential`).
struct AppleSignInCredential: Equatable, Sendable {
    let state: String?
    let identityToken: String
    let authorizationCode: String
    let userIdentifier: String?
    let email: String?

    init(
        state: String?,
        identityToken: String,
        authorizationCode: String = "",
        userIdentifier: String? = nil,
        email: String? = nil
    ) {
        self.state = state
        self.identityToken = identityToken
        self.authorizationCode = authorizationCode
        self.userIdentifier = userIdentifier
        self.email = email
    }
}

/// Verified cloud session returned from Rust `PenPairingService.signInWithApple` (`POST /v1/apple/signin`).
struct AppleSignInVerifiedSession: Equatable, Sendable {
    let accountId: String
    let sub: String
    let email: String
    let provider: String
    let assertionJson: String
    let entitlement: String?
    let meshId: String?
    let members: [CloudOfferedComputer]
}

/// Testable protocol seam over `ASAuthorizationAppleIDProvider` / `ASAuthorizationController`.
protocol AppleSignInAuthorizing: Sendable {
    func authorize(request: AppleSignInRequest) async throws -> AppleSignInCredential
    func cancel() async
}

/// Testable protocol seam over Rust `PenPairingService.signInWithApple`.
protocol AppleSignInTokenExchanging: Sendable {
    func exchangeAppleSignIn(
        noiseKeyB64: String,
        loginUrl: String,
        deviceName: String,
        identityToken: String,
        authorizationCode: String,
        nonce: String,
        timeoutMs: UInt64
    ) async throws -> String
}

enum AppleSignInAuthorizationOutcome: Equatable, Sendable {
    case success(AppleSignInCredential)
    case userCanceled
    case failure(MobileLoginError)

    static func classifyError(_ error: any Error) -> AppleSignInAuthorizationOutcome {
        if error is MobileLoginBrowserUserCancelled {
            return .userCanceled
        }
        if let authError = error as? ASAuthorizationError {
            return authError.code == .canceled ? .userCanceled : .failure(.refused)
        }
        let nsError = error as NSError
        if nsError.domain == ASAuthorizationError.errorDomain,
           nsError.code == ASAuthorizationError.canceled.rawValue {
            return .userCanceled
        }
        if let loginError = error as? MobileLoginError {
            return .failure(loginError)
        }
        return .failure(.refused)
    }
}

/// Strict, fail-closed Sign in with Apple orchestrator matching RN `mobileAppleSignIn.ts`
/// and Rust `goat2_mobile_transport::svc::login::sign_in_with_apple`.
struct AppleSignInCoordinator: Sendable {
    static let maxTokenBytes = 16 * 1024
    static let defaultExchangeTimeoutMs: UInt64 = 20_000

    #if os(iOS)
    static let supportsNativeAppleSignIn = true
    #else
    static let supportsNativeAppleSignIn = false
    #endif

    private struct RawExchangePayload: Decodable {
        let pending: Bool?
        let accountId: String?
        let sub: String?
        let email: String?
        let provider: String?
        let assertionJson: String?
        let entitlement: String?
        let meshId: String?
        let members: [CloudOfferedComputer]?
    }

    private static func hasControlChar(_ text: String) -> Bool {
        text.unicodeScalars.contains { scalar in
            let v = scalar.value
            return v <= 0x1F || v == 0x7F || (v >= 0x80 && v <= 0x9F) || v == 0x2028 || v == 0x2029
        }
    }

    /// Validates the Apple credential strictly before any network/FFI exchange.
    static func validateCredential(
        _ credential: AppleSignInCredential,
        expectedState: String
    ) throws -> AppleSignInCredential {
        guard !expectedState.isEmpty, !hasControlChar(expectedState) else {
            throw MobileLoginError.refused
        }
        guard let returnedState = credential.state,
              !returnedState.isEmpty,
              !hasControlChar(returnedState),
              CloudMobileLogin.constantTimeEqual(returnedState, expectedState) else {
            throw MobileLoginError.refused
        }
        let token = credential.identityToken.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !token.isEmpty,
              token == credential.identityToken,
              token.utf8.count <= maxTokenBytes,
              !hasControlChar(token),
              !token.contains(where: { $0.isWhitespace }) else {
            throw MobileLoginError.refused
        }
        let code = credential.authorizationCode
        guard code.utf8.count <= maxTokenBytes, !hasControlChar(code) else {
            throw MobileLoginError.refused
        }
        return AppleSignInCredential(
            state: returnedState,
            identityToken: token,
            authorizationCode: code,
            userIdentifier: credential.userIdentifier,
            email: credential.email
        )
    }

    /// Parses and validates the Rust `/v1/apple/signin` bridge JSON response fail-closed.
    static func decodeVerifiedExchange(
        _ raw: String,
        restoringAccountID: String? = nil
    ) throws -> AppleSignInVerifiedSession {
        let payload: RawExchangePayload
        do {
            payload = try JSONDecoder().decode(RawExchangePayload.self, from: Data(raw.utf8))
        } catch {
            throw MobileLoginError.refused
        }
        guard payload.pending != true,
              payload.provider == "apple",
              let accountId = payload.accountId?.trimmingCharacters(in: .whitespacesAndNewlines),
              !accountId.isEmpty,
              !hasControlChar(accountId),
              let assertionJson = payload.assertionJson,
              !assertionJson.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw MobileLoginError.refused
        }
        if let restoringAccountID, restoringAccountID != accountId {
            throw MobileLoginError.accountMismatch
        }
        let sub = (payload.sub?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 } ?? accountId
        let entitlement = payload.entitlement.flatMap { $0.isEmpty ? nil : $0 }
        let meshId = payload.meshId.flatMap { $0.isEmpty ? nil : $0 }
        return AppleSignInVerifiedSession(
            accountId: accountId,
            sub: sub,
            email: payload.email ?? "",
            provider: "apple",
            assertionJson: assertionJson,
            entitlement: entitlement,
            meshId: meshId,
            members: payload.members ?? []
        )
    }

    /// Executes the full native Sign in with Apple authorization + Rust cloud token exchange.
    static func signIn(
        noiseKeyB64: String,
        loginUrl: String = CloudMobileLogin.origin,
        deviceName: String,
        restoringAccountID: String? = nil,
        timeoutMs: UInt64 = defaultExchangeTimeoutMs,
        authorizer: any AppleSignInAuthorizing,
        exchanger: any AppleSignInTokenExchanging,
        requestGenerator: () throws -> AppleSignInRequest = { try AppleSignInRequest.generate() }
    ) async throws -> AppleSignInVerifiedSession {
        try Task.checkCancellation()
        let request = try requestGenerator()
        let rawCredential = try await authorizer.authorize(request: request)
        try Task.checkCancellation()
        let verifiedCredential = try validateCredential(rawCredential, expectedState: request.state)

        let rawExchange: String
        do {
            rawExchange = try await exchanger.exchangeAppleSignIn(
                noiseKeyB64: noiseKeyB64,
                loginUrl: loginUrl,
                deviceName: deviceName,
                identityToken: verifiedCredential.identityToken,
                authorizationCode: verifiedCredential.authorizationCode,
                nonce: request.nonce,
                timeoutMs: timeoutMs
            )
        } catch is CancellationError {
            throw CancellationError()
        } catch let loginError as MobileLoginError {
            throw loginError
        } catch {
            // Match Rust `ERR_PEN_APPLE_SIGN_IN`: every provider exchange failure stays opaque.
            throw MobileLoginError.refused
        }
        try Task.checkCancellation()
        return try decodeVerifiedExchange(rawExchange, restoringAccountID: restoringAccountID)
    }
}

/// Real `AuthenticationServices` presenter wrapping `ASAuthorizationAppleIDProvider` / `ASAuthorizationController`.
@MainActor
final class SystemAppleSignInAuthorizer: NSObject, AppleSignInAuthorizing, ASAuthorizationControllerDelegate, ASAuthorizationControllerPresentationContextProviding {
    private var controller: ASAuthorizationController?
    private var activeControllerID: ObjectIdentifier?
    private var pending: CheckedContinuation<AppleSignInCredential, any Error>?

    #if canImport(UIKit)
    private func preferredPresentationWindow() -> UIWindow? {
        let windowScenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        var pairs: [(window: UIWindow, candidate: MobileLoginAnchorCandidate)] = []
        for scene in windowScenes {
            let activation: MobileLoginSceneActivation
            switch scene.activationState {
            case .foregroundActive: activation = .foregroundActive
            case .foregroundInactive: activation = .foregroundInactive
            case .background: activation = .background
            case .unattached: activation = .unattached
            @unknown default: activation = .unattached
            }
            for window in scene.windows {
                pairs.append((
                    window,
                    MobileLoginAnchorCandidate(
                        activation: activation,
                        isKeyWindow: window.isKeyWindow,
                        isVisible: !window.isHidden && window.alpha > 0.01,
                        isNormalLevel: window.windowLevel == .normal
                    )
                ))
            }
        }
        if let bestIndex = MobileLoginAnchorSelector.selectIndex(from: pairs.map(\.candidate)) {
            return pairs[bestIndex].window
        }
        return windowScenes.first?.keyWindow ?? windowScenes.first?.windows.first
    }
    #endif

    func presentationAnchor(for controller: ASAuthorizationController) -> ASPresentationAnchor {
        #if canImport(UIKit)
        if let window = preferredPresentationWindow() {
            return window
        }
        return UIWindow(frame: .zero)
        #else
        NSApp.keyWindow ?? NSApp.windows.first(where: { $0.isVisible }) ?? NSWindow()
        #endif
    }

    func authorize(request: AppleSignInRequest) async throws -> AppleSignInCredential {
        try Task.checkCancellation()
        guard pending == nil, controller == nil else {
            throw MobileLoginError.alreadyInProgress
        }
        #if canImport(UIKit)
        guard preferredPresentationWindow() != nil else {
            throw MobileLoginError.browserPresentationUnavailable
        }
        #endif
        let provider = ASAuthorizationAppleIDProvider()
        let appleRequest = provider.createRequest()
        appleRequest.requestedScopes = [.email]
        appleRequest.state = request.state
        appleRequest.nonce = request.nonce

        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                pending = continuation
                let authController = ASAuthorizationController(authorizationRequests: [appleRequest])
                authController.delegate = self
                authController.presentationContextProvider = self
                controller = authController
                activeControllerID = ObjectIdentifier(authController)
                authController.performRequests()
            }
        } onCancel: {
            Task { @MainActor in self.cancel() }
        }
    }

    func cancel() {
        let activeController = controller
        controller = nil
        activeControllerID = nil
        let continuation = pending
        pending = nil
        activeController?.cancel()
        continuation?.resume(throwing: CancellationError())
    }

    private func finish(outcome: AppleSignInAuthorizationOutcome, from sourceControllerID: ObjectIdentifier) {
        guard activeControllerID == sourceControllerID else { return }
        controller = nil
        activeControllerID = nil
        let continuation = pending
        pending = nil
        switch outcome {
        case .success(let credential):
            continuation?.resume(returning: credential)
        case .userCanceled:
            continuation?.resume(throwing: MobileLoginBrowserUserCancelled())
        case .failure(let error):
            continuation?.resume(throwing: error)
        }
    }

    nonisolated func authorizationController(
        controller: ASAuthorizationController,
        didCompleteWithAuthorization authorization: ASAuthorization
    ) {
        let sourceID = ObjectIdentifier(controller)
        guard let appleCredential = authorization.credential as? ASAuthorizationAppleIDCredential,
              let tokenData = appleCredential.identityToken,
              let identityToken = String(data: tokenData, encoding: .utf8),
              !identityToken.isEmpty else {
            Task { @MainActor in self.finish(outcome: .failure(.refused), from: sourceID) }
            return
        }
        let authorizationCode: String
        if let codeData = appleCredential.authorizationCode {
            guard let decoded = String(data: codeData, encoding: .utf8) else {
                Task { @MainActor in self.finish(outcome: .failure(.refused), from: sourceID) }
                return
            }
            authorizationCode = decoded
        } else {
            authorizationCode = ""
        }
        let credential = AppleSignInCredential(
            state: appleCredential.state,
            identityToken: identityToken,
            authorizationCode: authorizationCode,
            userIdentifier: appleCredential.user,
            email: appleCredential.email
        )
        Task { @MainActor in self.finish(outcome: .success(credential), from: sourceID) }
    }

    nonisolated func authorizationController(
        controller: ASAuthorizationController,
        didCompleteWithError error: any Error
    ) {
        let sourceID = ObjectIdentifier(controller)
        let outcome = AppleSignInAuthorizationOutcome.classifyError(error)
        Task { @MainActor in self.finish(outcome: outcome, from: sourceID) }
    }
}

#if canImport(GoatClientCore)
/// Bridges `AppleSignInTokenExchanging` onto Rust `PenPairingService.signInWithApple` off the actor/cooperative pool.
struct PenPairingAppleTokenExchanger: AppleSignInTokenExchanging, @unchecked Sendable {
    private let service: GoatClientCore.PenPairingService
    private let queue: DispatchQueue

    init(service: GoatClientCore.PenPairingService, queue: DispatchQueue) {
        self.service = service
        self.queue = queue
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
        try Task.checkCancellation()
        return try await withCheckedThrowingContinuation { continuation in
            queue.async {
                do {
                    let raw = try self.service.signInWithApple(
                        noiseKeyB64: noiseKeyB64,
                        loginUrl: loginUrl,
                        deviceName: deviceName,
                        identityToken: identityToken,
                        authorizationCode: authorizationCode,
                        nonce: nonce,
                        timeoutMs: timeoutMs
                    )
                    continuation.resume(returning: raw)
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }
}
#endif
