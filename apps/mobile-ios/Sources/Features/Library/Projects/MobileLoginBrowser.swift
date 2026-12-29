import AuthenticationServices
import Foundation
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

enum MobileLoginSceneActivation: Int, Comparable, Sendable {
    case foregroundActive = 0
    case foregroundInactive = 1
    case background = 2
    case unattached = 3

    static func < (lhs: Self, rhs: Self) -> Bool {
        lhs.rawValue < rhs.rawValue
    }
}

struct MobileLoginAnchorCandidate: Equatable, Sendable {
    let activation: MobileLoginSceneActivation
    let isKeyWindow: Bool
    let isVisible: Bool
    let isNormalLevel: Bool

    init(
        activation: MobileLoginSceneActivation,
        isKeyWindow: Bool,
        isVisible: Bool = true,
        isNormalLevel: Bool = true
    ) {
        self.activation = activation
        self.isKeyWindow = isKeyWindow
        self.isVisible = isVisible
        self.isNormalLevel = isNormalLevel
    }
}

enum MobileLoginAnchorSelector {
    /// Deterministically selects the best presentation window across iPad multi-window / Split View scenes:
    /// prefers `.foregroundActive` scenes over inactive/background scenes, visible key windows over other
    /// visible normal-level windows, and never ranks a detached/missing scene above a live scene.
    static func selectIndex(from candidates: [MobileLoginAnchorCandidate]) -> Int? {
        candidates.indices.min { lhsIndex, rhsIndex in
            rank(candidates[lhsIndex]) < rank(candidates[rhsIndex])
        }
    }

    private static func rank(_ c: MobileLoginAnchorCandidate) -> (Int, Int, Int, Int) {
        (
            c.activation.rawValue,
            c.isVisible ? 0 : 1,
            c.isKeyWindow ? 0 : 1,
            c.isNormalLevel ? 0 : 1
        )
    }
}

enum MobileLoginBrowserOutcome: Equatable, Sendable {
    case success(URL)
    case userCanceled
    case failure(MobileLoginError)
}

@MainActor
final class MobileLoginBrowser: NSObject, ASWebAuthenticationPresentationContextProviding {
    /// Always `false` so Safari Google login cookies & passkeys work reliably on iPhone and iPad.
    static let defaultPrefersEphemeralSession = false

    private var session: ASWebAuthenticationSession?
    private var pending: CheckedContinuation<URL, any Error>?

    static func classifyCompletion(url: URL?, error: (any Error)?) -> MobileLoginBrowserOutcome {
        if let url {
            return .success(url)
        }
        if let authError = error as? ASWebAuthenticationSessionError {
            switch authError.code {
            case .canceledLogin:
                return .userCanceled
            case .presentationContextNotProvided, .presentationContextInvalid:
                return .failure(.browserPresentationUnavailable)
            @unknown default:
                return .failure(.browserSessionFailed(code: authError.errorCode))
            }
        }
        if let nsError = error as NSError? {
            if nsError.domain == ASWebAuthenticationSessionErrorDomain {
                if nsError.code == ASWebAuthenticationSessionError.canceledLogin.rawValue {
                    return .userCanceled
                }
                if nsError.code == ASWebAuthenticationSessionError.presentationContextNotProvided.rawValue
                    || nsError.code == ASWebAuthenticationSessionError.presentationContextInvalid.rawValue {
                    return .failure(.browserPresentationUnavailable)
                }
            }
            return .failure(.browserSessionFailed(code: nsError.code))
        }
        return .userCanceled
    }

    #if canImport(UIKit)
    private func preferredWindowScene() -> UIWindowScene? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.min { Self.activationRank($0.activationState) < Self.activationRank($1.activationState) }
    }

    private func preferredPresentationWindow() -> UIWindow? {
        let windowScenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        var pairs: [(window: UIWindow, candidate: MobileLoginAnchorCandidate)] = []
        for scene in windowScenes {
            let activation = Self.activation(for: scene.activationState)
            for window in scene.windows {
                let candidate = MobileLoginAnchorCandidate(
                    activation: activation,
                    isKeyWindow: window.isKeyWindow,
                    isVisible: !window.isHidden && window.alpha > 0.01,
                    isNormalLevel: window.windowLevel == .normal
                )
                pairs.append((window, candidate))
            }
        }
        if let bestIndex = MobileLoginAnchorSelector.selectIndex(from: pairs.map(\.candidate)) {
            return pairs[bestIndex].window
        }
        if let scene = preferredWindowScene() {
            return scene.keyWindow ?? scene.windows.first
        }
        return nil
    }

    private static func activation(for state: UIScene.ActivationState) -> MobileLoginSceneActivation {
        switch state {
        case .foregroundActive: return .foregroundActive
        case .foregroundInactive: return .foregroundInactive
        case .background: return .background
        case .unattached: return .unattached
        @unknown default: return .unattached
        }
    }

    private static func activationRank(_ state: UIScene.ActivationState) -> Int {
        activation(for: state).rawValue
    }
    #endif

    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        #if canImport(UIKit)
        if let window = preferredPresentationWindow() {
            return window
        }
        return UIWindow(frame: .zero)
        #else
        NSApp.keyWindow ?? NSApp.windows.first(where: { $0.isVisible }) ?? NSWindow()
        #endif
    }

    func open(_ url: URL, scheme: String) async throws -> URL {
        try Task.checkCancellation()
        let normalizedScheme = CloudMobileLogin.normalizedScheme(scheme)
        #if canImport(UIKit)
        guard preferredPresentationWindow() != nil else {
            throw MobileLoginError.browserPresentationUnavailable
        }
        #endif
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                pending = continuation
                let browser = ASWebAuthenticationSession(url: url, callbackURLScheme: normalizedScheme) { @Sendable [weak self] result, error in
                    Task { @MainActor in self?.finish(result, error: error) }
                }
                browser.presentationContextProvider = self
                browser.prefersEphemeralWebBrowserSession = Self.defaultPrefersEphemeralSession
                session = browser
                if !browser.start() {
                    finish(outcome: .failure(.browserStartFailed))
                }
            }
        } onCancel: {
            Task { @MainActor in self.cancel() }
        }
    }

    func cancel() {
        session?.cancel()
        releaseSession()
        resumeCancellation()
    }

    private func finish(_ url: URL?, error: (any Error)?) {
        finish(outcome: Self.classifyCompletion(url: url, error: error))
    }

    private func releaseSession() {
        if let session { FinishedWebSignIn.hold(session) }
        session = nil
    }

    private func finish(outcome: MobileLoginBrowserOutcome) {
        releaseSession()
        let continuation = pending
        pending = nil
        switch outcome {
        case .success(let url):
            continuation?.resume(returning: url)
        case .userCanceled:
            continuation?.resume(throwing: MobileLoginBrowserUserCancelled())
        case .failure(let error):
            continuation?.resume(throwing: error)
        }
    }

    private func resumeCancellation() {
        let continuation = pending
        pending = nil
        continuation?.resume(throwing: CancellationError())
    }
}
