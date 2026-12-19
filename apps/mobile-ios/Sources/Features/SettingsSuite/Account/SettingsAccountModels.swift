import Foundation
#if canImport(UIKit)
import UIKit
#endif
#if canImport(AppKit)
import AppKit
#endif

/// Account identity (goat2AccountClient.ts MobileAccountIdentity).
public struct SettingsAccountIdentity: Equatable, Sendable {
    public var accountID: String
    public var email: String?
    public var displayName: String
    public var provider: String

    public init(accountID: String, email: String?, displayName: String, provider: String) {
        self.accountID = accountID
        self.email = email
        self.displayName = displayName
        self.provider = provider
    }
}

/// Account status the page branches on (goat2AccountClient.ts MobileAccountStatus).
public struct SettingsAccountStatus: Equatable, Sendable {
    public var authenticated: Bool
    public var account: SettingsAccountIdentity?
    public var earlyAccessTier: String?
    public var meshBound: Bool
    public var deletionPending: Bool
    public var pendingDeletionEmail: String?
    public var pendingDeletionAccountID: String?
    public var deletionHold: Bool
    public var activeRunsCount: Int?

    public init(
        authenticated: Bool,
        account: SettingsAccountIdentity?,
        earlyAccessTier: String?,
        meshBound: Bool,
        deletionPending: Bool,
        pendingDeletionEmail: String?,
        pendingDeletionAccountID: String?,
        deletionHold: Bool,
        activeRunsCount: Int?
    ) {
        self.authenticated = authenticated
        self.account = account
        self.earlyAccessTier = earlyAccessTier
        self.meshBound = meshBound
        self.deletionPending = deletionPending
        self.pendingDeletionEmail = pendingDeletionEmail
        self.pendingDeletionAccountID = pendingDeletionAccountID
        self.deletionHold = deletionHold
        self.activeRunsCount = activeRunsCount
    }
}

public struct SettingsAccountStep: Equatable, Sendable {
    public var step: String
    public var status: String
    public var detail: String?

    public init(step: String, status: String, detail: String?) {
        self.step = step
        self.status = status
        self.detail = detail
    }
}

public struct SettingsAccountDeleteOutcome: Equatable, Sendable {
    public var deleted: Bool
    public var inFlight: Bool
    public var message: String?
    public var steps: [SettingsAccountStep]
    public var partialWarnings: [SettingsAccountStep]
    public var status: SettingsAccountStatus?

    public init(deleted: Bool, inFlight: Bool, message: String?, steps: [SettingsAccountStep], partialWarnings: [SettingsAccountStep], status: SettingsAccountStatus?) {
        self.deleted = deleted
        self.inFlight = inFlight
        self.message = message
        self.steps = steps
        self.partialWarnings = partialWarnings
        self.status = status
    }
}

public struct SettingsAccountDeletedNotice: Equatable, Sendable {
    public var partialWarnings: [SettingsAccountStep]
    public var meshStillBound: Bool

    public init(partialWarnings: [SettingsAccountStep], meshStillBound: Bool) {
        self.partialWarnings = partialWarnings
        self.meshStillBound = meshStillBound
    }
}

public struct SettingsWebSession: Equatable, Sendable, Identifiable {
    public var id: String
    public var origin: String
    public var browserLabel: String?
    public var ipRegion: String?
    public var connected: Bool
    public var expiresAt: Date?

    public init(id: String, origin: String, browserLabel: String? = nil, ipRegion: String? = nil, connected: Bool, expiresAt: Date? = nil) {
        self.id = id
        self.origin = origin
        self.browserLabel = browserLabel
        self.ipRegion = ipRegion
        self.connected = connected
        self.expiresAt = expiresAt
    }
}

public struct SettingsWebSessionsState: Equatable, Sendable {
    public var sessions: [SettingsWebSession]
    public var pendingRevoke: Bool

    public init(sessions: [SettingsWebSession] = [], pendingRevoke: Bool = false) {
        self.sessions = sessions
        self.pendingRevoke = pendingRevoke
    }
}

public struct SettingsWebSessionRevokeResult: Equatable, Sendable {
    public var pending: Bool
    public init(pending: Bool) { self.pending = pending }
}

public struct SettingsMeshDevice: Equatable, Sendable, Identifiable {
    public enum Kind: String, Equatable, Sendable { case phone, computer }
    public var id: String
    public var name: String
    public var kind: Kind
    public var platform: String?
    public var connected: Bool

    public init(id: String, name: String, kind: Kind, platform: String? = nil, connected: Bool) {
        self.id = id
        self.name = name
        self.kind = kind
        self.platform = platform
        self.connected = connected
    }
}

public struct SettingsConfirm: Equatable, Sendable {
    public var title: String
    public var message: String
    public var confirmTitle: String
    public var cancelTitle: String
    public var isDestructive: Bool

    public init(title: String, message: String, confirmTitle: String, cancelTitle: String, isDestructive: Bool) {
        self.title = title
        self.message = message
        self.confirmTitle = confirmTitle
        self.cancelTitle = cancelTitle
        self.isDestructive = isDestructive
    }
}

public enum SettingsAccountPhase: Equatable, Sendable {
    case noMachine
    case checking
    case unavailable
    case failed(String)
    case ready
}

public enum SettingsAccountIDMask {
    /// maskMobileAccountId (goat2AccountClient.ts:123-126).
    public static func mask(_ accountID: String) -> String {
        let trimmed = accountID.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.count <= 10 { return trimmed }
        let prefixCount = min(5, trimmed.count - 4)
        return "\(trimmed.prefix(prefixCount))••••\(trimmed.suffix(4))"
    }
}

public enum SettingsAccountLabels {
    /// providerLabel (SettingsAccountRouteScreen.tsx:40-51). Unknown providers say Google, as RN does.
    public static func provider(_ provider: String) -> String {
        switch provider.lowercased() {
        case "github": "GitHub"
        case "apple": "Apple"
        default: "Google"
        }
    }

    /// tierLabel (SettingsAccountRouteScreen.tsx:97-107).
    public static func tier(_ tier: String) -> String {
        switch tier.lowercased() {
        case "ultra": "Ultra"
        case "pro": "Pro"
        case "free": "Free"
        default: "Waitlist"
        }
    }
}

public enum SettingsAccountCopy {
    public static let emptyTitle = "No paired machine connected"
    public static let emptyDetail = "Pair a GOAT 2 computer first to view your account, manage mesh binding, or delete your account."
    public static let emptyAction = "Pair a machine"
    public static let checking = "Checking account status…"
    public static let loadError = "Could not load account status."
    public static let retry = "Retry"
    public static let notSignedIn = "Not signed in"
    public static let notSignedInDetail = "Sign in on your GOAT desktop app to connect your cloud account and relay."
    public static let deletionHoldDetail = "Cloud relay remains disconnected on this machine until you sign in again."
    public static let signOut = "Sign out"
    public static let signingOut = "Signing out…"
    public static let signOutValue = "Signs out this machine only; local projects and threads stay."
    public static let refresh = "Refresh status"
    public static let bound = "Bound to account"
    public static let notBound = "Not bound"
    public static let showID = "Show account ID"
    public static let hideID = "Hide account ID"
    public static let copyID = "Copy account ID"
    public static let deletePhrase = "DELETE ACCOUNT"
    public static let deleteTitle = "Delete account"
    public static let completeTitle = "Complete account deletion"
    public static let reachComputer = "Could not reach your paired computer."
    public static let stillFinishing = "Account deletion is still finishing. Checking live status…"
    public static let couldNotFinish = "Could not finish deleting your account. Please try again."
}

@MainActor
public protocol SettingsTextCopying: AnyObject {
    func copy(_ value: String)
}

@MainActor
public final class SettingsPasteboardCopier: SettingsTextCopying {
    public init() {}
    public func copy(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}

/// Host account calls the native client does not expose. Nil hides the account sections.
@MainActor
public protocol SettingsAccountServing: AnyObject {
    func loadStatus(machineID: String) async throws -> SettingsAccountStatus
    func logout(machineID: String) async throws -> SettingsAccountStatus
    func unbind(machineID: String) async throws -> SettingsAccountStatus
    func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome
    func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState
    func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult
    func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult
    func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice]
    func revokeMeshDevice(machineID: String, deviceID: String) async throws
}
