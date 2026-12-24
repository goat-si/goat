import Foundation
import LocalAuthentication

/// Signs a sealed answer with the key that this phone registered at its computers.
protocol SecretApprovalSigning: Sendable {
    func publicKey() async throws -> Data
    /// Asks the person first. It throws `SecretApprovalError` when they did not agree.
    func sign(_ message: Data) async throws -> Data
}

enum SecretApprovalError: Error, Equatable {
    case cancelled
    /// No Face ID, Touch ID or passcode, or it was refused.
    case refused
}

struct OwnerCheckedApprovalSigner: SecretApprovalSigning {
    let key: any QrApprovalSigningKeyProvider
    let owner: any BiometricApprovalAuthorizer

    func publicKey() async throws -> Data { try key.publicKeyRaw32() }

    func sign(_ message: Data) async throws -> Data {
        switch await owner.authorizeApproval(reason: SecretVaultL10n.pick("비밀 정보를 보내려면 확인해 주세요.", "Confirm to send the secret.")) {
        case .authorized: return try key.signTranscript(message)
        case .cancelled: throw SecretApprovalError.cancelled
        case .denied, .unavailable: throw SecretApprovalError.refused
        }
    }
}

/// Face ID, Touch ID or the passcode. The approval key itself needs only an unlocked phone, and a stricter one would make
/// every phone pair again.
struct DeviceOwnerAuthorizer: BiometricApprovalAuthorizer {
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome {
        let context = LAContext()
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) else { return .unavailable("") }
        do {
            return try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason) ? .authorized : .denied("")
        } catch let error as LAError where [.userCancel, .systemCancel, .appCancel].contains(error.code) {
            return .cancelled
        } catch {
            return .denied("")
        }
    }
}
