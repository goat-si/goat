import Foundation
import CryptoKit
import Security
import AuthenticationServices
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

enum MobileLoginError: LocalizedError {
    case refused
    var errorDescription: String? { "Could not complete account sign-in. Try again." }
}

struct CloudMobileLogin: Sendable {
    static let origin = "https://auth.trygoat.ai"
    let verifier: String
    let state: String
    let redirect: String
    let deviceCode: String
    let url: URL
    let deadline: ContinuousClock.Instant
    let interval: Int

    static func encoded(_ data: Data) -> String {
        data.base64EncodedString().replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    private static func random(_ count: Int) throws -> String {
        var bytes = [UInt8](repeating: 0, count: count)
        guard SecRandomCopyBytes(kSecRandomDefault, count, &bytes) == errSecSuccess else { throw MobileLoginError.refused }
        return encoded(Data(bytes))
    }

    init(start: String, scheme: String) throws {
        struct Start: Decodable {
            let userCode, deviceCode: String
            let intervalSec, expiresInSec: Int
        }
        let challenge = try JSONDecoder().decode(Start.self, from: Data(start.utf8))
        guard !challenge.userCode.isEmpty, !challenge.deviceCode.isEmpty, (1...3600).contains(challenge.expiresInSec),
              ["goat2", "goat2-dev", "goat2-native", "goat2-native-dev", "goat2-preview"].contains(scheme),
              var url = URLComponents(string: Self.origin + "/v1/oauth/google/start") else { throw MobileLoginError.refused }
        verifier = try Self.random(32)
        state = try Self.random(24)
        redirect = scheme + "://oauth/callback"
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
        guard let resolved = url.url else { throw MobileLoginError.refused }
        self.url = resolved
    }

    func redeem(_ handoff: String) async throws {
        guard !handoff.isEmpty, ContinuousClock.now < deadline,
              let url = URL(string: Self.origin + "/v1/device/complete-handoff") else { throw MobileLoginError.refused }
        var request = URLRequest(url: url, timeoutInterval: 20)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.httpBody = try JSONEncoder().encode(["deviceCode": deviceCode, "handoffCode": handoff, "codeVerifier": verifier])
        let session = URLSession(configuration: .ephemeral, delegate: NoLoginRedirect(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let (_, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode),
              http.url == url, !(http.mimeType ?? "").contains("html") else { throw MobileLoginError.refused }
    }
}

private final class NoLoginRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
        completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

@MainActor
final class MobileLoginBrowser: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var session: ASWebAuthenticationSession?
    private var pending: CheckedContinuation<URL, any Error>?

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        #if canImport(UIKit)
        UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first ?? UIWindow(frame: .zero)
        #else
        NSApp.keyWindow ?? NSWindow()
        #endif
    }

    func open(_ url: URL, scheme: String) async throws -> URL {
        try Task.checkCancellation()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                pending = continuation
                let browser = ASWebAuthenticationSession(url: url, callbackURLScheme: scheme) { [weak self] result, _ in
                    Task { @MainActor in self?.finish(result) }
                }
                browser.presentationContextProvider = self
                session = browser
                if !browser.start() { finish(nil) }
            }
        } onCancel: {
            Task { @MainActor in self.cancel() }
        }
    }

    func cancel() {
        session?.cancel()
        finish(nil)
    }

    private func finish(_ url: URL?) {
        session = nil
        let continuation = pending
        pending = nil
        if let url { continuation?.resume(returning: url) }
        else { continuation?.resume(throwing: CancellationError()) }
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
