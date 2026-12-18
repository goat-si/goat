import Foundation

/// Explicit fail-closed error domain shared across all M4-C feature services.
public enum M4CServiceError: Error, Sendable, Equatable, LocalizedError {
    case coreBindingNotAttached(operation: String)
    case cutoverBlocked(reason: String)
    case offline(message: String)
    case biometricRejected(reason: String)
    case validationFailed(message: String)
    case notFound(resource: String)
    case redactionFailed(reason: String)
    case rpcFailure(message: String)

    public var errorDescription: String? {
        switch self {
        case .coreBindingNotAttached(let operation):
            return "GOAT native core bridge is not attached for \(operation)."
        case .cutoverBlocked(let reason):
            return reason
        case .offline(let message):
            return message
        case .biometricRejected(let reason):
            return reason
        case .validationFailed(let message):
            return message
        case .notFound(let resource):
            return "\(resource) was not found."
        case .redactionFailed(let reason):
            return reason
        case .rpcFailure(let message):
            return message
        }
    }
}

/// Shared fail-closed helper enforcing `BootstrapCutoverGate` before any M4-C read or write.
public enum M4CCutoverGuard {
    public static func ensureAllowed(
        gate: BootstrapCutoverGate,
        operation: String
    ) async throws {
        let (bootstrapState, uiState) = await gate.awaitMigration(waitForUnlock: false)
        guard bootstrapState.allowsClientStartup else {
            switch uiState {
            case .waitingForDeviceUnlock:
                throw M4CServiceError.cutoverBlocked(
                    reason: "Unlock your iPhone to complete Keychain cutover before \(operation)."
                )
            case .postponed(let report):
                throw M4CServiceError.cutoverBlocked(reason: report.summaryText)
            case .failed(let message):
                throw M4CServiceError.cutoverBlocked(reason: message)
            default:
                throw M4CServiceError.cutoverBlocked(
                    reason: "Keychain cutover migration must complete before \(operation)."
                )
            }
        }
    }
}

/// Application protected from agent screen/input automation unless explicitly unshielded.
public struct ProtectedAppItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let name: String
    public let bundleIdentifier: String
    public let categoryLabel: String
    public let isProtected: Bool

    public init(
        id: String,
        name: String,
        bundleIdentifier: String,
        categoryLabel: String,
        isProtected: Bool
    ) {
        self.id = id
        self.name = name
        self.bundleIdentifier = bundleIdentifier
        self.categoryLabel = categoryLabel
        self.isProtected = isProtected
    }
}

/// Signed-in / signed-out account session state supporting safe sign-out and sign-back-in reverse flows.
public enum AccountSessionState: Sendable, Equatable {
    case signedIn(displayName: String, email: String, initials: String, workspaceLabel: String)
    case signedOut(lastEmail: String)

    public var isSignedIn: Bool {
        if case .signedIn = self { return true }
        return false
    }
}

/// Full Settings surface snapshot projected from the Settings service seam.
public struct SettingsSnapshot: Sendable, Equatable {
    public let appearance: AppearancePreference
    public let notificationPrivacy: NotificationPrivacyMode
    public let pushNotificationsEnabled: Bool
    public let quietHoursEnabled: Bool
    public let quietHoursSummary: String
    public let showAgentCursor: Bool
    public let requireBiometricLock: Bool
    public let protectedApps: [ProtectedAppItem]
    public let account: AccountSessionState
    public let isOffline: Bool

    public init(
        appearance: AppearancePreference = .system,
        notificationPrivacy: NotificationPrivacyMode = .safeGeneric,
        pushNotificationsEnabled: Bool = true,
        quietHoursEnabled: Bool = false,
        quietHoursSummary: String = "22:00 – 07:00",
        showAgentCursor: Bool = true,
        requireBiometricLock: Bool = true,
        protectedApps: [ProtectedAppItem] = [],
        account: AccountSessionState,
        isOffline: Bool = false
    ) {
        self.appearance = appearance
        self.notificationPrivacy = notificationPrivacy
        self.pushNotificationsEnabled = pushNotificationsEnabled
        self.quietHoursEnabled = quietHoursEnabled
        self.quietHoursSummary = quietHoursSummary
        self.showAgentCursor = showAgentCursor
        self.requireBiometricLock = requireBiometricLock
        self.protectedApps = protectedApps
        self.account = account
        self.isOffline = isOffline
    }

    public var protectedAppCount: Int {
        protectedApps.filter(\.isProtected).count
    }

    public func updating(
        appearance: AppearancePreference? = nil,
        notificationPrivacy: NotificationPrivacyMode? = nil,
        pushNotificationsEnabled: Bool? = nil,
        quietHoursEnabled: Bool? = nil,
        showAgentCursor: Bool? = nil,
        requireBiometricLock: Bool? = nil,
        protectedApps: [ProtectedAppItem]? = nil,
        account: AccountSessionState? = nil,
        isOffline: Bool? = nil
    ) -> SettingsSnapshot {
        SettingsSnapshot(
            appearance: appearance ?? self.appearance,
            notificationPrivacy: notificationPrivacy ?? self.notificationPrivacy,
            pushNotificationsEnabled: pushNotificationsEnabled ?? self.pushNotificationsEnabled,
            quietHoursEnabled: quietHoursEnabled ?? self.quietHoursEnabled,
            quietHoursSummary: self.quietHoursSummary,
            showAgentCursor: showAgentCursor ?? self.showAgentCursor,
            requireBiometricLock: requireBiometricLock ?? self.requireBiometricLock,
            protectedApps: protectedApps ?? self.protectedApps,
            account: account ?? self.account,
            isOffline: isOffline ?? self.isOffline
        )
    }
}

public enum SettingsLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(SettingsSnapshot)
    case failed(String)
}

public enum PendingSettingsConfirmation: Identifiable, Sendable, Equatable {
    case signOut(email: String)

    public var id: String {
        switch self {
        case .signOut(let email):
            return "sign-out:\(email)"
        }
    }

    public var title: String {
        switch self {
        case .signOut:
            return "Sign out of GOAT?"
        }
    }

    public var message: String {
        switch self {
        case .signOut(let email):
            return "Local session credentials for \(email) will be revoked on this device. Paired hosts remain intact and you can sign back in anytime."
        }
    }

    public var confirmButtonTitle: String {
        switch self {
        case .signOut:
            return "Sign Out"
        }
    }
}
