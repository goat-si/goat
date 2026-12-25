import Foundation
#if canImport(UIKit)
import UIKit
#endif
#if canImport(AppKit)
import AppKit
#endif

public struct SettingsAccountIdentity: Equatable, Sendable {
    public var accountID, displayName, provider: String
    public var email: String?
    public init(accountID: String, email: String?, displayName: String, provider: String) {
        self.accountID = accountID; self.email = email; self.displayName = displayName; self.provider = provider
    }
}

public struct SettingsAccountStatus: Equatable, Sendable {
    public var authenticated, meshBound, deletionPending, deletionHold: Bool
    public var account: SettingsAccountIdentity?
    public var earlyAccessTier, pendingDeletionEmail, pendingDeletionAccountID: String?
    public var activeRunsCount: Int?
    public var pendingDeletionSteps: [SettingsAccountStep]
    public var pendingDeletionInFlight: Bool
    public var pendingDeletionError: String?
    public var billingPlanName: String?
    public var billingStatus: String?

    public init(
        authenticated: Bool, account: SettingsAccountIdentity?, earlyAccessTier: String?, meshBound: Bool,
        deletionPending: Bool, pendingDeletionEmail: String?, pendingDeletionAccountID: String?,
        deletionHold: Bool, activeRunsCount: Int?,
        pendingDeletionSteps: [SettingsAccountStep] = [],
        pendingDeletionInFlight: Bool = false,
        pendingDeletionError: String? = nil,
        billingPlanName: String? = nil,
        billingStatus: String? = nil
    ) {
        self.authenticated = authenticated; self.account = account; self.earlyAccessTier = earlyAccessTier
        self.meshBound = meshBound; self.deletionPending = deletionPending
        self.pendingDeletionEmail = pendingDeletionEmail; self.pendingDeletionAccountID = pendingDeletionAccountID
        self.deletionHold = deletionHold; self.activeRunsCount = activeRunsCount
        self.pendingDeletionSteps = pendingDeletionSteps
        self.pendingDeletionInFlight = pendingDeletionInFlight
        self.pendingDeletionError = pendingDeletionError
        self.billingPlanName = billingPlanName
        self.billingStatus = billingStatus
    }
}

public struct SettingsAccountStep: Equatable, Sendable {
    public var step, status: String
    public var detail: String?
    public init(step: String, status: String, detail: String?) { self.step = step; self.status = status; self.detail = detail }
}

public struct SettingsAccountDeleteOutcome: Equatable, Sendable {
    public var deleted, inFlight: Bool
    public var message: String?
    public var steps, partialWarnings: [SettingsAccountStep]
    public var status: SettingsAccountStatus?

    public init(deleted: Bool, inFlight: Bool, message: String?, steps: [SettingsAccountStep], partialWarnings: [SettingsAccountStep], status: SettingsAccountStatus?) {
        self.deleted = deleted; self.inFlight = inFlight; self.message = message
        self.steps = steps; self.partialWarnings = partialWarnings; self.status = status
    }
}

public struct SettingsAccountDeletedNotice: Equatable, Sendable {
    public var partialWarnings: [SettingsAccountStep]
    public var meshStillBound: Bool
    public init(partialWarnings: [SettingsAccountStep], meshStillBound: Bool) {
        self.partialWarnings = partialWarnings; self.meshStillBound = meshStillBound
    }
}

public struct SettingsWebSession: Equatable, Sendable, Identifiable {
    public var id, origin: String
    public var browserLabel, ipRegion: String?
    public var connected: Bool
    public var expiresAt: Date?

    public init(id: String, origin: String, browserLabel: String? = nil, ipRegion: String? = nil, connected: Bool, expiresAt: Date? = nil) {
        self.id = id; self.origin = origin; self.browserLabel = browserLabel; self.ipRegion = ipRegion; self.connected = connected; self.expiresAt = expiresAt
    }
}

public struct SettingsWebSessionsState: Equatable, Sendable {
    public var sessions: [SettingsWebSession]
    public var pendingRevoke: Bool
    public init(sessions: [SettingsWebSession] = [], pendingRevoke: Bool = false) {
        self.sessions = sessions; self.pendingRevoke = pendingRevoke
    }
}

public struct SettingsWebSessionRevokeResult: Equatable, Sendable {
    public var pending: Bool
    public init(pending: Bool) { self.pending = pending }
}

public struct SettingsMeshDevice: Equatable, Sendable, Identifiable {
    public enum Kind: String, Equatable, Sendable { case phone, computer }
    public var id, name: String
    public var kind: Kind
    public var platform: String?
    public var connected: Bool

    public init(id: String, name: String, kind: Kind, platform: String? = nil, connected: Bool) {
        self.id = id; self.name = name; self.kind = kind; self.platform = platform; self.connected = connected
    }
}

public struct SettingsConfirm: Equatable, Sendable {
    public var title, message, confirmTitle, cancelTitle: String
    public var isDestructive: Bool
    /// What the action applies to, when the question names one item of a list.
    public var targetID: String?
    public init(title: String, message: String, confirmTitle: String, cancelTitle: String, isDestructive: Bool, targetID: String? = nil) {
        self.title = title; self.message = message; self.confirmTitle = confirmTitle; self.cancelTitle = cancelTitle; self.isDestructive = isDestructive
        self.targetID = targetID
    }
}

public enum SettingsAccountPhase: Equatable, Sendable { case noMachine, checking, unavailable, failed(String), ready }

public enum SettingsAccountIDMask {
    public static func mask(_ accountID: String) -> String {
        let trimmed = accountID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > 10 else { return trimmed }
        return "\(trimmed.prefix(min(5, trimmed.count - 4)))••••\(trimmed.suffix(4))"
    }
}

public enum SettingsAccountLabels {
    public static func provider(_ provider: String) -> String {
        switch provider.lowercased() { case "github": "GitHub"; case "apple": "Apple"; default: "Google" }
    }
    public static func tier(_ tier: String) -> String {
        switch tier.lowercased() { case "ultra": "Ultra"; case "pro": "Pro"; case "free": GoatL10n.sourceText("Free"); default: GoatL10n.sourceText("Waitlist") }
    }
}

public enum SettingsAccountCopy {
    public static var emptyTitle: String { GoatL10n.sourceText("No paired machine connected") }
    public static var emptyDetail: String { GoatL10n.sourceText("Pair a GOAT 2 computer first to view your account, manage mesh binding, or delete your account.") }
    public static var emptyAction: String { GoatL10n.sourceText("Pair a computer") }
    public static var checking: String { GoatL10n.sourceText("Checking account status…") }
    public static var loadError: String { GoatL10n.sourceText("Could not load account status.") }
    public static var retry: String { GoatL10n.sourceText("Retry") }
    public static var notSignedIn: String { GoatL10n.sourceText("Not signed in") }
    public static var notSignedInDetail: String { GoatL10n.sourceText("Sign in on your GOAT desktop app to connect your cloud account and relay.") }
    public static var deletionHoldDetail: String { GoatL10n.sourceText("Cloud relay remains disconnected on this machine until you sign in again.") }
    public static var signOut: String { GoatL10n.sourceText("Sign out") }
    public static var signingOut: String { GoatL10n.sourceText("Signing out…") }
    public static var signOutValue: String { GoatL10n.sourceText("Signs out this machine only; local projects and threads stay.") }
    public static var refresh: String { GoatL10n.sourceText("Refresh status") }
    public static var bound: String { GoatL10n.sourceText("Bound to account") }
    public static var notBound: String { GoatL10n.sourceText("Not bound") }
    public static var showID: String { GoatL10n.sourceText("Show account ID") }
    public static var hideID: String { GoatL10n.sourceText("Hide account ID") }
    public static var copyID: String { GoatL10n.sourceText("Copy account ID") }
    /// The computer checks this phrase, so it stays the same in every language.
    public static let deletePhrase = "DELETE ACCOUNT"
    public static var deleteTitle: String { GoatL10n.sourceText("Delete account") }
    public static var completeTitle: String { GoatL10n.sourceText("Complete account deletion") }
    public static var reachComputer: String { GoatL10n.sourceText("Could not reach your paired computer.") }
    public static var stillFinishing: String { GoatL10n.sourceText("Account deletion is still finishing. Checking live status…") }
    public static var couldNotFinish: String { GoatL10n.sourceText("Could not finish deleting your account. Please try again.") }
}

@MainActor
public protocol SettingsTextCopying: AnyObject { func copy(_ value: String) }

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


enum SettingsAccountErrorCopy {
    static func display(_ message: String, locale: Locale) -> String {
        switch message {
        case "Could not sign out.":
            return GoatL10n.sourceText("Could not sign out.", locale: locale)
        case "Could not unbind mesh.":
            return GoatL10n.sourceText("Could not unbind mesh.", locale: locale)
        case "Could not update paired devices.":
            return GoatL10n.sourceText("Could not update paired devices.", locale: locale)
        case "Could not revoke web session.":
            return GoatL10n.sourceText("Could not revoke web session.", locale: locale)
        case "Could not revoke web sessions.":
            return GoatL10n.sourceText("Could not revoke web sessions.", locale: locale)
        case "Temporary web session revoked.":
            return GoatL10n.sourceText("Temporary web session revoked.", locale: locale)
        case "All temporary web sessions revoked.":
            return GoatL10n.sourceText("All temporary web sessions revoked.", locale: locale)
        case "Refresh Account on an owner-paired computer.":
            return GoatL10n.sourceText("Refresh Account on an owner-paired computer.", locale: locale)
        case "Could not load active web sessions.":
            return GoatL10n.sourceText("Could not load active web sessions.", locale: locale)
        case "Could not revoke device.":
            return GoatL10n.sourceText("Could not revoke device.", locale: locale)
        case "Sign out must be done directly on your GOAT desktop app. Paired phones cannot sign out a remote computer to prevent self-lockout.":
            return GoatL10n.sourceText("Sign out must be done directly on your GOAT desktop app. Paired phones cannot sign out a remote computer to prevent self-lockout.", locale: locale)
        case "Unbinding must be done directly on your GOAT desktop app. Paired phones cannot unbind a remote computer to prevent self-lockout.":
            return GoatL10n.sourceText("Unbinding must be done directly on your GOAT desktop app. Paired phones cannot unbind a remote computer to prevent self-lockout.", locale: locale)
        case "This account change must be done directly on your GOAT desktop app to prevent remote self-lockout.":
            return GoatL10n.sourceText("This account change must be done directly on your GOAT desktop app to prevent remote self-lockout.", locale: locale)
        default:
            if let status = failedRequestStatus(message) { return GoatL10n.sourceText("Account request failed (\(status)).", locale: locale) }
            return GoatCoreErrorText.shown(message, locale: locale)
        }
    }

    /// The HTTP status in the message LiveSettingsAccountService writes when the computer gives no reason.
    private static func failedRequestStatus(_ message: String) -> Substring? {
        let prefix = "Account request failed (", suffix = ")."
        guard message.hasPrefix(prefix), message.hasSuffix(suffix) else { return nil }
        let status = message.dropFirst(prefix.count).dropLast(suffix.count)
        return !status.isEmpty && status.allSatisfy({ $0.isASCII && $0.isNumber }) ? status : nil
    }
}
