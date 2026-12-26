import Foundation
import CryptoKit
import Security

/// Secret-free diagnostic errors for native mobile Google/Cloud sign-in.
/// Never carries raw JWTs, device codes, PKCE verifiers, handoff codes, assertions, or keys.
enum MobileLoginError: LocalizedError, Equatable, Sendable {
    case alreadyInProgress
    case deviceStartFailed(detail: String?)
    case invalidLoginChallenge(reason: String)
    case browserPresentationUnavailable
    case browserStartFailed
    case browserSessionFailed(code: Int)
    case callbackVerificationFailed(reason: String)
    case handoffRejected(statusCode: Int)
    case captivePortal
    case networkUnreachable(stage: String)
    case tokenPollFailed(detail: String?)
    case tokenPollTimedOut
    case accountMismatch
    case keychainLocked
    case keychainFailed(operation: String, status: OSStatus)
    case refused

    var errorDescription: String? {
        switch self {
        case .alreadyInProgress:
            return GoatL10n.sourceText("Google sign-in is already in progress.")
        case .deviceStartFailed(let detail):
            if let safe = Self.safeDetail(detail) {
                return GoatL10n.sourceText("Could not start Google sign-in: \(safe)")
            }
            return GoatL10n.sourceText("Could not start Google sign-in. Check your connection and try again.")
        case .invalidLoginChallenge(let reason):
            let shown = Self.safeDetail(reason) ?? "invalid challenge"
            return GoatL10n.sourceText("Could not prepare Google sign-in (\(shown)).")
        case .browserPresentationUnavailable:
            return GoatL10n.sourceText("Could not open the sign-in window on this device. Bring GOAT to the foreground and try again.")
        case .browserStartFailed:
            return GoatL10n.sourceText("Could not open the system browser for Google sign-in. Try again.")
        case .browserSessionFailed(let code):
            return GoatL10n.sourceText("Browser sign-in could not be completed (session error \(code)). Try again.")
        case .callbackVerificationFailed(let reason):
            if reason == "sign-in was declined" {
                return GoatL10n.sourceText("Could not verify the Google sign-in callback (sign-in was declined). Try again.")
            }
            let shown = Self.safeDetail(reason) ?? "invalid response"
            return GoatL10n.sourceText("Could not verify the Google sign-in callback (\(shown)). Try again.")
        case .handoffRejected(let statusCode):
            return GoatL10n.sourceText("Google sign-in handoff was rejected (HTTP \(statusCode)). Try again.")
        case .captivePortal:
            return GoatL10n.sourceText("Sign-in received a web page instead of GOAT Auth. Check your network connection and try again.")
        case .networkUnreachable(let stage):
            if stage == "handoff" {
                return GoatL10n.sourceText("Could not reach GOAT Auth during handoff. Check your connection and try again.")
            }
            return GoatL10n.sourceText("Could not reach GOAT Auth during \(stage). Check your connection and try again.")
        case .tokenPollFailed(let detail):
            if let safe = Self.safeDetail(detail) {
                return GoatL10n.sourceText("Could not finish Google sign-in: \(safe)")
            }
            return GoatL10n.sourceText("Could not finish Google sign-in. Try again.")
        case .tokenPollTimedOut:
            return GoatL10n.sourceText("Google sign-in timed out before completing. Try again.")
        case .accountMismatch:
            return GoatL10n.sourceText("Signed-in Google account did not match the existing session.")
        case .keychainLocked:
            return GoatL10n.sourceText("Device is locked. Unlock your device and try again.")
        case .keychainFailed(let operation, let status):
            return GoatL10n.sourceText("Could not access Keychain during \(operation) (OSStatus \(status)). Try again.")
        case .refused:
            return GoatL10n.sourceText("Could not complete account sign-in. Try again.")
        }
    }

    private static func safeDetail(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        return sanitizeCloudAccountError(trimmed)
    }
}

/// Sentinel error indicating the user explicitly dismissed `ASWebAuthenticationSession` (Cancel button).
struct MobileLoginBrowserUserCancelled: Error, Equatable, Sendable {}

struct CloudOfferedComputer: Codable, Equatable, Sendable {
    let nodeId: String
    let name: String
    let noisePub: String
    let relays: [String]
}

struct CloudDeviceTokenPollResponse: Decodable, Equatable, Sendable {
    let pending: Bool
    let slowDown: Bool?
    let accountId: String?
    let sub: String?
    let email: String?
    let provider: String?
    let assertionJson: String?
    let entitlement: String?
    let meshId: String?
    let members: [CloudOfferedComputer]?

    static func decode(_ raw: String) throws -> CloudDeviceTokenPollResponse {
        do {
            return try JSONDecoder().decode(CloudDeviceTokenPollResponse.self, from: Data(raw.utf8))
        } catch {
            throw MobileLoginError.tokenPollFailed(detail: "malformed sign-in response")
        }
    }
}

struct CloudMobileLogin: Sendable {
    typealias RedeemTransport = @Sendable (URLRequest) async throws -> (Data, URLResponse)

    static let origin = "https://auth.trygoat.ai"
    static let allowedSchemes: Set<String> = [
        "goat2",
        "goat2-dev",
        "goat2-native",
        "goat2-native-dev",
        "goat2-preview",
    ]

    let origin: String
    let verifier: String
    let state: String
    let scheme: String
    let redirect: String
    let deviceCode: String
    let url: URL
    let deadline: ContinuousClock.Instant
    let interval: Int

    static func encoded(_ data: Data) -> String {
        data.base64EncodedString().replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    static func normalizedScheme(_ raw: String) -> String {
        raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    static func constantTimeEqual(_ a: String, _ b: String) -> Bool {
        let lhs = Array(a.utf8)
        let rhs = Array(b.utf8)
        guard lhs.count == rhs.count else { return false }
        var diff: UInt8 = 0
        for index in lhs.indices {
            diff |= lhs[index] ^ rhs[index]
        }
        return diff == 0
    }

    private static func random(_ count: Int) throws -> String {
        var bytes = [UInt8](repeating: 0, count: count)
        guard SecRandomCopyBytes(kSecRandomDefault, count, &bytes) == errSecSuccess else {
            throw MobileLoginError.invalidLoginChallenge(reason: "secure random unavailable")
        }
        return encoded(Data(bytes))
    }

    private static func validatedOrigin(_ raw: String) throws -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        guard let parsed = URL(string: trimmed),
              let scheme = parsed.scheme?.lowercased(),
              let host = parsed.host?.lowercased(),
              parsed.user == nil, parsed.password == nil else {
            throw MobileLoginError.invalidLoginChallenge(reason: "invalid auth origin")
        }
        let isLoopback = host == "127.0.0.1" || host == "localhost" || host == "::1"
        guard scheme == "https" || (scheme == "http" && isLoopback) else {
            throw MobileLoginError.invalidLoginChallenge(reason: "auth origin must use HTTPS")
        }
        return trimmed
    }

    init(start: String, scheme: String, origin: String = CloudMobileLogin.origin) throws {
        struct Start: Decodable {
            let userCode, deviceCode: String
            let intervalSec, expiresInSec: Int
        }
        let challenge: Start
        do {
            challenge = try JSONDecoder().decode(Start.self, from: Data(start.utf8))
        } catch {
            throw MobileLoginError.invalidLoginChallenge(reason: "malformed start payload")
        }
        guard !challenge.userCode.isEmpty, !challenge.deviceCode.isEmpty else {
            throw MobileLoginError.invalidLoginChallenge(reason: "missing device challenge code")
        }
        guard (1...3600).contains(challenge.expiresInSec) else {
            throw MobileLoginError.invalidLoginChallenge(reason: "invalid challenge expiry")
        }
        let cleanScheme = Self.normalizedScheme(scheme)
        guard Self.allowedSchemes.contains(cleanScheme) else {
            throw MobileLoginError.invalidLoginChallenge(reason: "unsupported app URL scheme")
        }
        let cleanOrigin = try Self.validatedOrigin(origin)
        guard var url = URLComponents(string: cleanOrigin + "/v1/oauth/google/start") else {
            throw MobileLoginError.invalidLoginChallenge(reason: "invalid auth start URL")
        }
        self.origin = cleanOrigin
        self.scheme = cleanScheme
        verifier = try Self.random(32)
        state = try Self.random(24)
        redirect = cleanScheme + "://oauth/callback"
        deviceCode = challenge.deviceCode
        deadline = .now.advanced(by: .seconds(challenge.expiresInSec))
        interval = max(2, min(30, challenge.intervalSec))
        url.queryItems = [
            .init(name: "callback", value: redirect),
            .init(name: "code_challenge", value: Self.encoded(Data(SHA256.hash(data: Data(verifier.utf8))))),
            .init(name: "code_challenge_method", value: "S256"),
            .init(name: "state", value: state),
            .init(name: "code", value: challenge.userCode),
            .init(name: "prompt", value: "select_account"),
        ]
        guard let resolved = url.url else {
            throw MobileLoginError.invalidLoginChallenge(reason: "could not encode auth URL")
        }
        self.url = resolved
    }

    /// Pure-Swift mirror of `goat2_client_core::cloud_auth::validate_oauth_callback` for deterministic
    /// verification and tests. Never echoes query parameters, state, or handoff codes in errors.
    static func verifyCallbackURL(
        _ callbackURL: String,
        expectedRedirect: String,
        expectedState: String
    ) throws -> String {
        guard expectedState.count >= 16,
              let expected = URLComponents(string: expectedRedirect),
              let expectedScheme = expected.scheme?.lowercased(),
              Self.allowedSchemes.contains(expectedScheme),
              expected.host?.lowercased() == "oauth",
              expected.path == "/callback",
              expected.user == nil, expected.password == nil, expected.port == nil,
              expected.query == nil, expected.fragment == nil else {
            throw MobileLoginError.callbackVerificationFailed(reason: "invalid expected session parameters")
        }
        guard let parsed = URLComponents(string: callbackURL) else {
            throw MobileLoginError.callbackVerificationFailed(reason: "malformed callback URL")
        }
        guard parsed.scheme?.lowercased() == expectedScheme,
              parsed.host?.lowercased() == "oauth",
              parsed.path == "/callback",
              parsed.user == nil, parsed.password == nil, parsed.port == nil,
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
        guard constantTimeEqual(returnedState, expectedState) else {
            throw MobileLoginError.callbackVerificationFailed(reason: "state mismatch")
        }
        guard !returnedError else {
            throw MobileLoginError.callbackVerificationFailed(reason: "sign-in was declined")
        }
        let resolved = (handoff ?? code ?? handoffCode ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !resolved.isEmpty else {
            throw MobileLoginError.callbackVerificationFailed(reason: "missing handoff code")
        }
        return resolved
    }

    func redeem(_ handoff: String, transport: RedeemTransport? = nil) async throws {
        let cleanHandoff = handoff.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleanHandoff.isEmpty else {
            throw MobileLoginError.callbackVerificationFailed(reason: "missing handoff code")
        }
        guard ContinuousClock.now < deadline else {
            throw MobileLoginError.tokenPollTimedOut
        }
        guard let url = URL(string: origin + "/v1/device/complete-handoff") else {
            throw MobileLoginError.invalidLoginChallenge(reason: "invalid handoff endpoint")
        }
        var request = URLRequest(url: url, timeoutInterval: 20)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.httpBody = try JSONEncoder().encode([
            "deviceCode": deviceCode,
            "handoffCode": cleanHandoff,
            "codeVerifier": verifier,
        ])
        let response: URLResponse
        do {
            if let transport {
                (_, response) = try await transport(request)
            } else {
                let session = URLSession(configuration: .ephemeral, delegate: NoLoginRedirect(), delegateQueue: nil)
                defer { session.invalidateAndCancel() }
                (_, response) = try await session.data(for: request)
            }
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            throw MobileLoginError.networkUnreachable(stage: "handoff")
        }
        guard let http = response as? HTTPURLResponse else {
            throw MobileLoginError.networkUnreachable(stage: "handoff")
        }
        guard http.url == url else {
            throw MobileLoginError.handoffRejected(statusCode: http.statusCode)
        }
        guard (200..<300).contains(http.statusCode) else {
            throw MobileLoginError.handoffRejected(statusCode: http.statusCode)
        }
        if (http.mimeType ?? "").lowercased().contains("html") {
            throw MobileLoginError.captivePortal
        }
    }
}

private final class NoLoginRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
        completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

/// One account coordinator per gated client, shared by every route that presents its account card.
final class MobileAccountSlot: @unchecked Sendable {
    private let lock = NSLock()
    private var client: (any CloudAccountClient)?
    func get(_ make: () -> any CloudAccountClient) -> any CloudAccountClient {
        lock.withLock {
            if let client { return client }
            let created = make()
            client = created
            return created
        }
    }
}

struct MobileSessionFence: Sendable {
    private(set) var generation = UUID()
    private(set) var signingOut = false

    mutating func invalidate() { generation = UUID() }

    mutating func beginSignOut() throws {
        guard !signingOut else { throw CancellationError() }
        signingOut = true
        invalidate()
    }

    mutating func endSignOut() { signingOut = false }

    func check(_ token: UUID) throws {
        guard !signingOut, generation == token, !Task.isCancelled else { throw CancellationError() }
    }
}
