import Foundation

// Wave 12C split for the 600-line charter cap. Behavior and names are unchanged.
// RN source of truth: origin/goat2 e9ddb6dbec.

// MARK: - Cloud account

public enum CloudAccountStatus: String, Sendable, Equatable, Codable {
    case signedOut
    case signingIn
    case awaitingApproval
    case signedIn
}

public enum CloudRoomState: String, Sendable, Equatable, Codable {
    case disconnected
    case connecting
    case connected
    case paused
    case error
}

public struct CloudAccountMachine: Identifiable, Sendable, Equatable, Codable {
    public var nodeId: String
    public var name: String
    public var online: Bool
    public var revokedAtMs: Int64?
    public var id: String { nodeId }

    public init(nodeId: String, name: String, online: Bool, revokedAtMs: Int64? = nil) {
        self.nodeId = nodeId
        self.name = name
        self.online = online
        self.revokedAtMs = revokedAtMs
    }
}

public struct CloudPendingApproval: Sendable, Equatable, Codable {
    public var requestId: String
    public var nodeId: String
    public var machineName: String
    public var code: String
    public var expiresAtMs: Int64?
    public var startedAtMs: Int64

    public init(
        requestId: String,
        nodeId: String,
        machineName: String,
        code: String,
        expiresAtMs: Int64?,
        startedAtMs: Int64
    ) {
        self.requestId = requestId
        self.nodeId = nodeId
        self.machineName = machineName
        self.code = code
        self.expiresAtMs = expiresAtMs
        self.startedAtMs = startedAtMs
    }
}

/// RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:636-686
public enum CloudBrowserSignInState: Sendable, Equatable, Codable {
    case none
    case inBrowser
    case paused
}

public struct CloudAccountSnapshot: Sendable, Equatable, Codable {
    public var status: CloudAccountStatus
    public var roomState: CloudRoomState
    public var email: String?
    public var accountId: String?
    public var machines: [CloudAccountMachine]
    public var pendingApproval: CloudPendingApproval?
    public var browserSignIn: CloudBrowserSignInState
    public var error: String?
    public var supportsAppleSignIn: Bool

    public var hasAccount: Bool { accountId != nil }

    public init(
        status: CloudAccountStatus,
        roomState: CloudRoomState,
        email: String? = nil,
        accountId: String? = nil,
        machines: [CloudAccountMachine] = [],
        pendingApproval: CloudPendingApproval? = nil,
        browserSignIn: CloudBrowserSignInState = .none,
        error: String? = nil,
        supportsAppleSignIn: Bool = true
    ) {
        self.status = status
        self.roomState = roomState
        self.email = email
        self.accountId = accountId
        self.machines = machines
        self.pendingApproval = pendingApproval
        self.browserSignIn = browserSignIn
        self.error = error
        self.supportsAppleSignIn = supportsAppleSignIn
    }

    public static let signedOut = CloudAccountSnapshot(status: .signedOut, roomState: .disconnected)
}

public protocol CloudAccountClient: Sendable {
    func loadSnapshot() async throws -> CloudAccountSnapshot
    func startGoogleSignIn() async throws -> CloudAccountSnapshot
    func continueBrowserSignIn() async throws -> CloudAccountSnapshot
    func cancelBrowserSignIn() async throws -> CloudAccountSnapshot
    func startAppleSignIn() async throws -> CloudAccountSnapshot
    func requestMachineApproval(nodeId: String) async throws -> CloudAccountSnapshot
    func completeApprovedMachineConnection(nodeId: String) async throws -> CloudAccountSnapshot?
    func signOut() async throws -> CloudAccountSnapshot
}

public enum CloudAccountCopy {
    public static let headerSignedIn = "GOAT Account"
    public static let headerSignedOut = "Connect with Google"
    public static let subtitleSignedOut = "Find your signed-in machines automatically"
    public static let emptyMachines = "No online machines found on this account yet. Sign into GOAT Desktop with the same account or scan a QR code below."
    public static let signedOutHelper = "Opens a secure browser sign-in and returns you to GOAT when it finishes. New phones require 1-click approval on Desktop. QR pairing below always works without an account."
    public static let continueWithGoogle = "Continue with Google"
    public static let openingBrowser = "Opening browser\u{2026}"
    public static let signingInWithApple = "Signing in with Apple\u{2026}"
    public static let matchApprovalCode = "Match this 6-digit code on your computer and click Approve."
    public static let approvalExpired = "The approval request expired. Tap Connect to try again."
    public static let connect = "Connect"
    public static let requesting = "Requesting\u{2026}"
    public static let signOut = "Sign out"
    public static let finishInBrowser = "Finish sign-in in your browser"
    public static let signInUnfinished = "Sign-in isn't finished"
    public static let signInUnfinishedBody = "You came back to GOAT before sign-in finished. Continue where you left off, or cancel."
    public static let continueSigningIn = "Continue signing in"
    public static let tryAgain = "Try again"
    public static let cancel = "Cancel"
    public static let removedFromPhone = "This phone was removed from the machine. Request approval again or scan a QR code."
    public static let signInFallback = "Sign-in could not be completed."

    public static func approveOn(machine: String) -> String { "Approve on \(machine)" }
}

// RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:602-607
public func cloudAccountHeaderTitle(_ snapshot: CloudAccountSnapshot) -> String {
    snapshot.hasAccount ? CloudAccountCopy.headerSignedIn : CloudAccountCopy.headerSignedOut
}

// RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:605-607
public func cloudAccountSubtitle(_ snapshot: CloudAccountSnapshot) -> String {
    guard snapshot.hasAccount else { return CloudAccountCopy.subtitleSignedOut }
    if let email = snapshot.email, !email.isEmpty { return email }
    return snapshot.accountId ?? ""
}

// RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:575-582
public func cloudRoomPillLabel(_ state: CloudRoomState) -> String {
    switch state {
    case .connected: "Live"
    case .connecting: "Connecting"
    case .paused: "Paused"
    case .disconnected, .error: "Pen 2 E2EE"
    }
}

// RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:702-706
public func cloudMachineStatusLabel(_ machine: CloudAccountMachine) -> String {
    if machine.revokedAtMs != nil { return "Removed from machine" }
    if machine.online { return "Online on your account" }
    return "Offline"
}

// RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:49-52
public func formatCloudApprovalCode(_ code: String) -> String {
    let stripped = code.replacing(/\s+/, with: "")
    guard stripped.count == 6 else { return code }
    let split = stripped.index(stripped.startIndex, offsetBy: 3)
    return "\(stripped[..<split]) \(stripped[split...])"
}

// RN: apps/mobile/src/features/connection/MobileAccountSignInCard.tsx:711
public func isCloudMachineConnectEnabled(_ machine: CloudAccountMachine, busyNodeID: String?) -> Bool {
    busyNodeID == nil && machine.online
}

// RN: apps/mobile/src/features/cloud/mobileOAuth.ts:174-178 with millisecond fields.
public func cloudApprovalDeadlineMs(_ pending: CloudPendingApproval) -> Int64 {
    let added = pending.startedAtMs.addingReportingOverflow(600_000)
    let cap = added.overflow ? Int64.max : added.partialValue
    return min(pending.expiresAtMs ?? Int64.max, cap)
}

// RN: apps/mobile/src/features/cloud/mobileOAuth.ts:125-141
public func sanitizeCloudAccountError(
    _ raw: String?,
    fallback: String = CloudAccountCopy.signInFallback
) -> String {
    let source = raw ?? ""
    var cleaned = replacing(source, pattern: "eyJ[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]+\\.[A-Za-z0-9_-]*", template: "[redacted-jwt]")
    cleaned = replacing(cleaned, pattern: "Bearer\\s+[A-Za-z0-9._~+/-]+=*", template: "Bearer [redacted]", caseInsensitive: true)
    cleaned = replacing(
        cleaned,
        pattern: "\"(?:device_code|deviceCode|code_verifier|assertion|room_key|roomKey|token|entitlement|proof|noiseKey)\"\\s*:\\s*\"[^\"]*\"",
        template: "\"[redacted]\"",
        caseInsensitive: true
    )
    cleaned = replacing(
        cleaned,
        pattern: "(?:device_code|deviceCode|code_verifier|assertion|room_key|roomKey|token|entitlement|proof)=[^\\s&\"']+",
        template: "[redacted]",
        caseInsensitive: true
    )
    cleaned = cleaned.trimmingCharacters(in: .whitespacesAndNewlines)
    if cleaned.isEmpty { return fallback }
    let units = Array(cleaned.utf16)
    if units.count > 220 {
        let prefix = Array(units.prefix(217))
        let head = String(utf16CodeUnits: prefix, count: prefix.count)
        return head + "..."
    }
    return cleaned
}

private func replacing(_ text: String, pattern: String, template: String, caseInsensitive: Bool = false) -> String {
    var options: NSRegularExpression.Options = []
    if caseInsensitive { options.insert(.caseInsensitive) }
    guard let regex = try? NSRegularExpression(pattern: pattern, options: options) else { return text }
    let range = NSRange(text.startIndex..., in: text)
    return regex.stringByReplacingMatches(in: text, range: range, withTemplate: template)
}

