import Foundation
#if os(iOS)
import AuthenticationServices
import UIKit

@MainActor
final class SettingsChannelAuthorization: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var session: ASWebAuthenticationSession?
    private var continuation: CheckedContinuation<URL, any Error>?

    func authorize(_ url: URL, callbackScheme: String) async throws -> URL {
        guard session == nil else { throw GoatCoreError.rpcFailure(message: "Authentication is already active") }
        guard window != nil else { throw GoatCoreError.rpcFailure(message: "Could not open authentication") }
        return try await withCheckedThrowingContinuation { continuation in
            self.continuation = continuation
            let session = ASWebAuthenticationSession(url: url, callbackURLScheme: callbackScheme) { @Sendable [weak self] url, error in
                Task { @MainActor in
                    let resultError: (any Error)? = (error as? ASWebAuthenticationSessionError)?.code == .canceledLogin
                        ? SettingsChannelAuthorizationError.cancelled : error
                    self?.finish(url: url, error: resultError)
                }
            }
            session.presentationContextProvider = self
            self.session = session
            if !session.start() { finish(url: nil, error: GoatCoreError.rpcFailure(message: "Could not open authentication")) }
        }
    }

    private func finish(url: URL?, error: (any Error)?) {
        guard let continuation else { return }
        self.continuation = nil
        if let session { FinishedWebSignIn.hold(session) }
        session = nil
        if let url { continuation.resume(returning: url) }
        else { continuation.resume(throwing: error ?? GoatCoreError.rpcFailure(message: "Authentication cancelled")) }
    }

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        window ?? ASPresentationAnchor()
    }

    private var window: UIWindow? {
        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
        return windows.first(where: \.isKeyWindow) ?? windows.first { !$0.isHidden }
    }
}
#else
@MainActor
final class SettingsChannelAuthorization {
    func authorize(_ url: URL, callbackScheme: String) async throws -> URL {
        throw GoatCoreError.rpcFailure(message: "System authentication unavailable")
    }
}
#endif
