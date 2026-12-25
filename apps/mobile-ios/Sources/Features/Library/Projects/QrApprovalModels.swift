import Foundation

// Wave 12C split for the 600-line charter cap. Behavior and names are unchanged.
// RN source of truth: origin/goat2 e9ddb6dbec.

// MARK: - QR approval

public enum QrApprovalKind: String, Sendable, Equatable, Codable {
    case meshJoin
    case tempWeb
}

public struct QrApprovalHostOption: Identifiable, Sendable, Equatable, Codable {
    public var id: String
    public var label: String
    public var connected: Bool

    public init(id: String, label: String, connected: Bool) {
        self.id = id
        self.label = label
        self.connected = connected
    }
}

public struct QrApprovalRequest: Sendable, Equatable, Codable {
    public var kind: QrApprovalKind
    public var challengeID: String
    public var approverNodeID: String?
    public var payloadExpiresAtMs: Int64
    public var parsedPayload: QrApprovalParsedPayload?

    public init(
        kind: QrApprovalKind,
        challengeID: String,
        approverNodeID: String?,
        payloadExpiresAtMs: Int64,
        parsedPayload: QrApprovalParsedPayload? = nil
    ) {
        self.kind = kind
        self.challengeID = challengeID
        self.approverNodeID = approverNodeID
        self.payloadExpiresAtMs = payloadExpiresAtMs
        self.parsedPayload = parsedPayload
    }
}

public struct QrMeshJoinDetails: Sendable, Equatable, Codable {
    public var deviceName: String
    public var os: String
    public var observedIp: String
    public var region: String
    public var email: String?
    public var hostFingerprint: String
    public var expiresAtMs: Int64

    public init(deviceName: String, os: String, observedIp: String, region: String, email: String?, hostFingerprint: String, expiresAtMs: Int64) {
        self.deviceName = deviceName
        self.os = os
        self.observedIp = observedIp
        self.region = region
        self.email = email
        self.hostFingerprint = hostFingerprint
        self.expiresAtMs = expiresAtMs
    }
}

public struct QrTempWebDetails: Sendable, Equatable, Codable {
    public var origin: String
    public var browserLabel: String?
    public var ipRegion: String?
    public var expiresAtMs: Int64

    public init(origin: String, browserLabel: String?, ipRegion: String?, expiresAtMs: Int64) {
        self.origin = origin
        self.browserLabel = browserLabel
        self.ipRegion = ipRegion
        self.expiresAtMs = expiresAtMs
    }
}

public enum QrApprovalDetails: Sendable, Equatable {
    case meshJoin(QrMeshJoinDetails)
    case tempWeb(QrTempWebDetails)

    public var expiresAtMs: Int64 {
        switch self {
        case .meshJoin(let details): details.expiresAtMs
        case .tempWeb(let details): details.expiresAtMs
        }
    }
}

public struct QrApprovalServerError: Error, Sendable, Equatable {
    public var status: Int
    public var code: String
    public var message: String
    public var pairingGen: Int?

    public init(status: Int, code: String, message: String, pairingGen: Int? = nil) {
        self.status = status
        self.code = code
        self.message = message
        self.pairingGen = pairingGen
    }
}

public enum QrApprovalKeyBindingResult: Sendable, Equatable {
    case alreadyBoundSameKey
    case pendingOwnerConfirmation
}

public enum QrApprovalPhase: Sendable, Equatable {
    case loading
    case ready
    case submitting
    case approved(QrApprovalKind)
}

public protocol QrApprovalClient: Sendable {
    func inspect(_ request: QrApprovalRequest, hostID: String?) async throws -> QrApprovalDetails
    func approve(_ request: QrApprovalRequest, hostID: String, verifyCode: String) async throws
    func requestKeyBinding(hostID: String, pairingGen: Int) async throws -> QrApprovalKeyBindingResult
}

public enum QrApprovalCopy {
    public static var meshTitle: String { GoatL10n.sourceText("Approve new computer") }
    public static var webTitle: String { GoatL10n.sourceText("Approve temporary web login") }
    public static var checkBefore: String { GoatL10n.sourceText("Check before approving") }
    public static var meshWarning: String { GoatL10n.sourceText("Only approve if you just scanned this QR on your own computer right in front of you.") }
    public static var webWarning: String { GoatL10n.sourceText("Never approve a code someone sent you by chat, email, or screenshot.") }
    public static var verifying: String { GoatL10n.sourceText("Verifying QR request details\u{2026}") }
    public static var meshDetailsTitle: String { GoatL10n.sourceText("New computer details") }
    public static var device: String { GoatL10n.sourceText("Device") }
    public static let os = "OS"
    public static var network: String { GoatL10n.sourceText("Network") }
    public static var account: String { GoatL10n.sourceText("Account") }
    public static var fingerprint: String { GoatL10n.sourceText("Fingerprint") }
    public static var expires: String { GoatL10n.sourceText("Expires") }
    public static var expired: String { GoatL10n.sourceText("Expired") }
    public static var verifiedOrigin: String { GoatL10n.sourceText("Verified website origin") }
    public static var readOnly: String { GoatL10n.sourceText("Read-only temporary access \u{00B7} 2 hours max") }
    public static var browser: String { GoatL10n.sourceText("Browser") }
    public static var computer: String { GoatL10n.sourceText("Computer") }
    public static var grantAccess: String { GoatL10n.sourceText("Grant access to computer") }
    public static var meshCodeLabel: String { GoatL10n.sourceText("Enter 6-digit code from the new computer") }
    public static var webCodeLabel: String { GoatL10n.sourceText("Enter 2-digit number shown in the browser") }
    public static let meshPlaceholder = "000 000"
    public static let webPlaceholder = "00"
    public static var meshCodeA11y: String { GoatL10n.sourceText("6-digit verification code") }
    public static var webCodeA11y: String { GoatL10n.sourceText("2-digit number match") }
    public static var wrongCodeFootnote: String { GoatL10n.sourceText("One wrong code cancels this QR challenge immediately.") }
    public static var bindTitle: String { GoatL10n.sourceText("Bind phone approval key") }
    public static var requestBinding: String { GoatL10n.sourceText("Request approval key binding") }
    public static var requesting: String { GoatL10n.sourceText("Requesting\u{2026}") }
    public static var retryApproval: String { GoatL10n.sourceText("Retry approval") }
    public static var decline: String { GoatL10n.sourceText("Decline") }
    public static var approveMesh: String { GoatL10n.sourceText("Approve with Biometrics") }
    public static var approveWeb: String { GoatL10n.sourceText("Approve Temporary Web Access") }
    public static var confirming: String { GoatL10n.sourceText("Confirming\u{2026}") }
    public static var meshSuccessTitle: String { GoatL10n.sourceText("Computer approved") }
    public static var webSuccessTitle: String { GoatL10n.sourceText("Temporary web login approved") }
    public static var meshSuccessBody: String { GoatL10n.sourceText("The new computer can now join your GOAT 2 mesh. You can revoke its access anytime in Settings > Account.") }
    public static var webSuccessBody: String { GoatL10n.sourceText("Read-only temporary access is active for up to 2 hours. You can revoke it anytime in Settings > Account.") }
    public static var done: String { GoatL10n.sourceText("Done") }
    public static var newDevice: String { GoatL10n.sourceText("New device") }
    public static var pairPhoneFirst: String { GoatL10n.sourceText("Pair this phone with the approving GOAT 2 computer before approving a new device.") }
    public static var connectComputerFirst: String { GoatL10n.sourceText("Connect a paired GOAT 2 computer first.") }
    public static var meshDetailsMissing: String { GoatL10n.sourceText("QR details have not loaded yet.") }
    public static var webDetailsMissing: String { GoatL10n.sourceText("Web login QR details have not loaded yet.") }
    public static var meshCodeInvalid: String { GoatL10n.sourceText("Enter all 6 verification digits shown on the new computer.") }
    public static var webCodeInvalid: String { GoatL10n.sourceText("Enter the 2-digit number shown on the browser.") }
    public static var meshBiometricReason: String { GoatL10n.sourceText("Approve new computer joining your GOAT 2 mesh") }
    public static var webBiometricReason: String { GoatL10n.sourceText("Approve read-only temporary web session on GOAT 2") }
    public static var bindBiometricReason: String { GoatL10n.sourceText("Confirm your biometric approval key for GOAT 2") }
    public static var biometricCancelled: String { GoatL10n.sourceText("Biometric confirmation was canceled.") }
    public static var biometricUnavailable: String { GoatL10n.sourceText("Face ID or device biometrics must be enabled to approve.") }
    public static var couldNotComplete: String { GoatL10n.sourceText("Could not complete approval.") }
    public static var expiredCode: String { GoatL10n.sourceText("This QR code expired. Show a fresh QR code and scan again.") }
    public static var burnedCode: String { GoatL10n.sourceText("This QR code was canceled after an incorrect code. Show a new QR code and try again.") }
    public static var rateLimited: String { GoatL10n.sourceText("Too many QR approval attempts. Wait a few minutes and try again.") }
    public static var invalidVerifyCode: String { GoatL10n.sourceText("The 6-digit code did not match. Show a new QR code and try again.") }
    public static var conflictNonSolo: String { GoatL10n.sourceText("That computer already belongs to another mesh or has paired devices.") }
    public static var originNotAllowed: String { GoatL10n.sourceText("This website origin is not allowed for temporary web login.") }
    public static var pubkeyMismatch: String { GoatL10n.sourceText("The device keys from the server did not match the scanned QR code.") }
    public static var signKeyRequired: String { GoatL10n.sourceText("Confirm this phone's biometric approval key on your computer first.") }
    public static func bindPending(machine: String) -> String {
        GoatL10n.sourceText("Confirm the key binding request on \(machine), then tap Retry approval below.")
    }
    public static func bindInstructions(machine: String) -> String {
        GoatL10n.sourceText("Before this phone can sign approvals, register its biometric approval key on \(machine) and confirm once on Desktop.")
    }
    public static func expiryValue(remainingSeconds: Int) -> String {
        remainingSeconds <= 0 ? expired : GoatL10n.sourceText("\(remainingSeconds)s")
    }
}

// RN: apps/mobile/src/features/qr-approval/biometricGate.ts:87-91
public func normalizeQrMeshVerifyCode(_ raw: String) -> String? {
    let digits = raw.filter { $0.isASCII && $0.isNumber }
    guard digits.count == 6 else { return nil }
    let split = digits.index(digits.startIndex, offsetBy: 3)
    return "\(digits[..<split]) \(digits[split...])"
}

public func asciiDigits(_ raw: String) -> String {
    String(raw.filter { $0.isASCII && $0.isNumber })
}

// RN: apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:328
public func qrApprovalRemainingSeconds(expiresAtMs: Int64, nowMs: Int64) -> Int {
    let delta = Double(expiresAtMs - nowMs) / 1000
    return max(0, Int(delta.rounded(.up)))
}

// RN: apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:295-301
public func defaultQrApprovalHostID(_ options: [QrApprovalHostOption], approverNodeID: String?) -> String? {
    if let approverNodeID, let exact = options.first(where: { $0.id == approverNodeID }) {
        return exact.id
    }
    return options.first(where: { $0.connected })?.id ?? options.first?.id
}

// RN: apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:109-144
public func qrApprovalErrorMessage(_ error: any Error) -> String {
    if let server = error as? QrApprovalServerError {
        switch server.code {
        case "qr_challenge_expired", "challenge_expired":
            return QrApprovalCopy.expiredCode
        case "qr_challenge_burned", "challenge_burned":
            return QrApprovalCopy.burnedCode
        case "rate_limited":
            return QrApprovalCopy.rateLimited
        case "invalid_verify_code":
            return QrApprovalCopy.invalidVerifyCode
        case "conflict_non_solo":
            return QrApprovalCopy.conflictNonSolo
        case "origin_not_allowed":
            return QrApprovalCopy.originNotAllowed
        case "pubkey_hash_mismatch":
            return QrApprovalCopy.pubkeyMismatch
        case "approval_sign_key_required":
            return QrApprovalCopy.signKeyRequired
        default:
            return server.message
        }
    }
    if let localized = error as? any LocalizedError,
       let text = localized.errorDescription?.trimmingCharacters(in: .whitespacesAndNewlines),
       !text.isEmpty {
        return text
    }
    let text = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
    return text.isEmpty ? QrApprovalCopy.couldNotComplete : text
}

public func qrBiometricFailureMessage(_ outcome: BiometricAuthorizationOutcome) -> String? {
    switch outcome {
    case .authorized:
        return nil
    case .cancelled:
        return QrApprovalCopy.biometricCancelled
    case .unavailable:
        return QrApprovalCopy.biometricUnavailable
    case .denied(let message):
        return message
    }
}

// RN: device name falls back to "New device" when the inspect name is blank.
public func qrMeshDeviceName(_ raw: String) -> String {
    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
    return trimmed.isEmpty ? QrApprovalCopy.newDevice : trimmed
}

// RN: apps/mobile/src/features/qr-approval/QrApprovalSheet.tsx:569-573
public func qrNetworkLabel(ip: String?, region: String?) -> String? {
    let parts = [ip, region].compactMap { value -> String? in
        guard let value, !value.isEmpty else { return nil }
        return value
    }
    guard !parts.isEmpty else { return nil }
    return parts.joined(separator: " \u{00B7} ")
}
