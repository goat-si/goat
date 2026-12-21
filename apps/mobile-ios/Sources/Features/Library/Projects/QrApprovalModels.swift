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
    public static let meshTitle = "Approve new computer"
    public static let webTitle = "Approve temporary web login"
    public static let checkBefore = "Check before approving"
    public static let meshWarning = "Only approve if you just scanned this QR on your own computer right in front of you."
    public static let webWarning = "Never approve a code someone sent you by chat, email, or screenshot."
    public static let verifying = "Verifying QR request details\u{2026}"
    public static let meshDetailsTitle = "New computer details"
    public static let device = "Device"
    public static let os = "OS"
    public static let network = "Network"
    public static let account = "Account"
    public static let fingerprint = "Fingerprint"
    public static let expires = "Expires"
    public static let expired = "Expired"
    public static let verifiedOrigin = "Verified website origin"
    public static let readOnly = "Read-only temporary access \u{00B7} 2 hours max"
    public static let browser = "Browser"
    public static let computer = "Computer"
    public static let grantAccess = "Grant access to computer"
    public static let meshCodeLabel = "Enter 6-digit code from the new computer"
    public static let webCodeLabel = "Enter 2-digit number shown in the browser"
    public static let meshPlaceholder = "000 000"
    public static let webPlaceholder = "00"
    public static let meshCodeA11y = "6-digit verification code"
    public static let webCodeA11y = "2-digit number match"
    public static let wrongCodeFootnote = "One wrong code cancels this QR challenge immediately."
    public static let bindTitle = "Bind phone approval key"
    public static let requestBinding = "Request approval key binding"
    public static let requesting = "Requesting\u{2026}"
    public static let retryApproval = "Retry approval"
    public static let decline = "Decline"
    public static let approveMesh = "Approve with Biometrics"
    public static let approveWeb = "Approve Temporary Web Access"
    public static let confirming = "Confirming\u{2026}"
    public static let meshSuccessTitle = "Computer approved"
    public static let webSuccessTitle = "Temporary web login approved"
    public static let meshSuccessBody = "The new computer can now join your GOAT 2 mesh. You can revoke its access anytime in Settings > Account."
    public static let webSuccessBody = "Read-only temporary access is active for up to 2 hours. You can revoke it anytime in Settings > Account."
    public static let done = "Done"
    public static let newDevice = "New device"
    public static let pairPhoneFirst = "Pair this phone with the approving GOAT 2 computer before approving a new device."
    public static let connectComputerFirst = "Connect a paired GOAT 2 computer first."
    public static let meshDetailsMissing = "QR details have not loaded yet."
    public static let webDetailsMissing = "Web login QR details have not loaded yet."
    public static let meshCodeInvalid = "Enter all 6 verification digits shown on the new computer."
    public static let webCodeInvalid = "Enter the 2-digit number shown on the browser."
    public static let meshBiometricReason = "Approve new computer joining your GOAT 2 mesh"
    public static let webBiometricReason = "Approve read-only temporary web session on GOAT 2"
    public static let bindBiometricReason = "Confirm your biometric approval key for GOAT 2"
    public static let biometricCancelled = "Biometric confirmation was canceled."
    public static let biometricUnavailable = "Face ID or device biometrics must be enabled to approve."
    public static let couldNotComplete = "Could not complete approval."
    public static let expiredCode = "This QR code expired. Show a fresh QR code and scan again."
    public static let burnedCode = "This QR code was canceled after an incorrect code. Show a new QR code and try again."
    public static let rateLimited = "Too many QR approval attempts. Wait a few minutes and try again."
    public static let invalidVerifyCode = "The 6-digit code did not match. Show a new QR code and try again."
    public static let conflictNonSolo = "That computer already belongs to another mesh or has paired devices."
    public static let originNotAllowed = "This website origin is not allowed for temporary web login."
    public static let pubkeyMismatch = "The device keys from the server did not match the scanned QR code."
    public static let signKeyRequired = "Confirm this phone's biometric approval key on your computer first."
    public static func bindPending(machine: String) -> String {
        "Confirm the key binding request on \(machine), then tap Retry approval below."
    }
    public static func bindInstructions(machine: String) -> String {
        "Before this phone can sign approvals, register its biometric approval key on \(machine) and confirm once on Desktop."
    }
    public static func expiryValue(remainingSeconds: Int) -> String {
        remainingSeconds <= 0 ? expired : "\(remainingSeconds)s"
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
