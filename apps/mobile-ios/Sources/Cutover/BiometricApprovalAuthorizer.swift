import Foundation
#if canImport(LocalAuthentication)
import LocalAuthentication
#endif

/// Result of enforcing biometric / device-owner authentication before resolving a protected approval.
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
    public let reason: String

    public init(reason: String = "Biometric authentication is required to approve this action.") {
        self.reason = reason
    }

    public func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome {
        .unavailable(self.reason)
    }
}

#if canImport(LocalAuthentication)
/// Production iOS/macOS authenticator backed by `LocalAuthentication.LAContext`.
/// Always fails closed on denial, cancellation, or unavailable policy.
public struct LocalAuthenticationBiometricAuthorizer: BiometricApprovalAuthorizer {
    public init() {}

    public func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome {
        let context = LAContext()
        var policyError: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &policyError) else {
            return .unavailable(policyError?.localizedDescription ?? "Device authentication is unavailable.")
        }

        return await withCheckedContinuation { continuation in
            context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) { success, error in
                if success {
                    continuation.resume(returning: .authorized)
                    return
                }
                if let laError = error as? LAError {
                    switch laError.code {
                    case .userCancel, .systemCancel, .appCancel:
                        continuation.resume(returning: .cancelled)
                    case .biometryNotAvailable, .biometryNotEnrolled, .passcodeNotSet:
                        continuation.resume(returning: .unavailable(laError.localizedDescription))
                    default:
                        continuation.resume(returning: .denied(laError.localizedDescription))
                    }
                } else {
                    continuation.resume(
                        returning: .denied(error?.localizedDescription ?? "Authentication failed.")
                    )
                }
            }
        }
    }
}
#endif
