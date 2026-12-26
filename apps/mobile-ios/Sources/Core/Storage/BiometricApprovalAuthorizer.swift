import Foundation
#if canImport(LocalAuthentication)
import LocalAuthentication
#endif

/// Result of enforcing biometric authentication before resolving a protected approval.
public enum BiometricAuthorizationOutcome: Sendable, Equatable {
    case authorized
    case cancelled
    case denied(String)
    case unavailable(String)
}

/// Security gate required before resolving any approval marked `requiresBiometricApproval == true`.
public protocol BiometricApprovalAuthorizer: Sendable {
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome
}

/// Fail-closed default used when no platform authenticator is available: never auto-approves.
public struct FailClosedBiometricAuthorizer: BiometricApprovalAuthorizer {
    private let customReason: String?
    public var reason: String {
        customReason ?? GoatL10n.sourceText("Biometric authentication is required to approve this action.")
    }

    public init(reason: String? = nil) {
        customReason = reason
    }

    public func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome {
        .unavailable(self.reason)
    }
}

#if canImport(LocalAuthentication)
/// Production iOS/macOS biometric-only authenticator backed by `LocalAuthentication.LAContext`
/// using `.deviceOwnerAuthenticationWithBiometrics` (strictly no passcode fallback).
/// Always fails closed on denial, cancellation, or unavailable biometrics.
public struct LocalAuthenticationBiometricAuthorizer: BiometricApprovalAuthorizer {
    public init() {}

    public func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome {
        let context = LAContext()
        context.localizedFallbackTitle = ""
        var policyError: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &policyError) else {
            return .unavailable(policyError?.localizedDescription ?? GoatL10n.sourceText("Biometric authentication is unavailable."))
        }

        return await withCheckedContinuation { continuation in
            context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: reason) { success, error in
                if success {
                    continuation.resume(returning: .authorized)
                    return
                }
                if let laError = error as? LAError {
                    switch laError.code {
                    case .userCancel, .systemCancel, .appCancel:
                        continuation.resume(returning: .cancelled)
                    case .biometryNotAvailable, .biometryNotEnrolled, .passcodeNotSet, .biometryLockout:
                        continuation.resume(returning: .unavailable(laError.localizedDescription))
                    default:
                        continuation.resume(returning: .denied(laError.localizedDescription))
                    }
                } else {
                    continuation.resume(
                        returning: .denied(error?.localizedDescription ?? GoatL10n.sourceText("Biometric authentication failed."))
                    )
                }
            }
        }
    }
}
#endif
