import Foundation

/// Typed async service boundary for the M4-C Settings surface.
public protocol SettingsServiceProtocol: Sendable {
    func loadSettings() async throws -> SettingsSnapshot
    func updateAppearance(_ preference: AppearancePreference) async throws -> SettingsSnapshot
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> SettingsSnapshot
    func setPushNotificationsEnabled(_ enabled: Bool) async throws -> SettingsSnapshot
    func setQuietHoursEnabled(_ enabled: Bool) async throws -> SettingsSnapshot
    func setShowAgentCursor(_ enabled: Bool) async throws -> SettingsSnapshot
    func setRequireBiometricLock(_ enabled: Bool) async throws -> SettingsSnapshot
    func setProtectedAppEnabled(appID: String, isProtected: Bool) async throws -> SettingsSnapshot
    func signOut() async throws -> SettingsSnapshot
    func signBackIn() async throws -> SettingsSnapshot
}

/// Fail-closed default used when M1-INT UniFFI native bindings are not attached.
public struct UnconfiguredSettingsService: SettingsServiceProtocol {
    public init() {}

    public func loadSettings() async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "loadSettings")
    }

    public func updateAppearance(_ preference: AppearancePreference) async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "updateAppearance(\(preference.rawValue))")
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "updateNotificationPrivacy(\(mode.rawValue))")
    }

    public func setPushNotificationsEnabled(_ enabled: Bool) async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setPushNotificationsEnabled(\(enabled))")
    }

    public func setQuietHoursEnabled(_ enabled: Bool) async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setQuietHoursEnabled(\(enabled))")
    }

    public func setShowAgentCursor(_ enabled: Bool) async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setShowAgentCursor(\(enabled))")
    }

    public func setRequireBiometricLock(_ enabled: Bool) async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setRequireBiometricLock(\(enabled))")
    }

    public func setProtectedAppEnabled(appID: String, isProtected: Bool) async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setProtectedAppEnabled(\(appID))")
    }

    public func signOut() async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "signOut")
    }

    public func signBackIn() async throws -> SettingsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "signBackIn")
    }
}

/// Enforces `BootstrapCutoverGate` before EVERY Settings read or write (fail-closed).
public final class CutoverGatedSettingsService: SettingsServiceProtocol, Sendable {
    private let underlying: any SettingsServiceProtocol
    public let cutoverGate: BootstrapCutoverGate

    public init(underlying: any SettingsServiceProtocol, cutoverGate: BootstrapCutoverGate) {
        self.underlying = underlying
        self.cutoverGate = cutoverGate
    }

    public func loadSettings() async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "loading settings")
        return try await underlying.loadSettings()
    }

    public func updateAppearance(_ preference: AppearancePreference) async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating appearance")
        return try await underlying.updateAppearance(preference)
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating notification privacy")
        return try await underlying.updateNotificationPrivacy(mode)
    }

    public func setPushNotificationsEnabled(_ enabled: Bool) async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating push notifications")
        return try await underlying.setPushNotificationsEnabled(enabled)
    }

    public func setQuietHoursEnabled(_ enabled: Bool) async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating quiet hours")
        return try await underlying.setQuietHoursEnabled(enabled)
    }

    public func setShowAgentCursor(_ enabled: Bool) async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating agent cursor visibility")
        return try await underlying.setShowAgentCursor(enabled)
    }

    public func setRequireBiometricLock(_ enabled: Bool) async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating biometric lock")
        return try await underlying.setRequireBiometricLock(enabled)
    }

    public func setProtectedAppEnabled(appID: String, isProtected: Bool) async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating protected apps")
        return try await underlying.setProtectedAppEnabled(appID: appID, isProtected: isProtected)
    }

    public func signOut() async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "signing out")
        return try await underlying.signOut()
    }

    public func signBackIn() async throws -> SettingsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "signing back in")
        return try await underlying.signBackIn()
    }
}

/// Deterministic stateful Settings service for preview shells and unit tests.
public final class PreviewSettingsService: SettingsServiceProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var snapshot: SettingsSnapshot
    private var savedAccountProfile: (displayName: String, email: String, initials: String, workspaceLabel: String)
    public var forcedError: M4CServiceError?

    public init(snapshot: SettingsSnapshot = PreviewSettingsService.defaultSnapshot) {
        self.snapshot = snapshot
        switch snapshot.account {
        case .signedIn(let name, let email, let initials, let workspace):
            self.savedAccountProfile = (name, email, initials, workspace)
        case .signedOut(let lastEmail):
            self.savedAccountProfile = ("Jun", lastEmail, "J", "GOAT Personal")
        }
    }

    public static var defaultSnapshot: SettingsSnapshot {
        SettingsSnapshot(
            appearance: .system,
            notificationPrivacy: .safeGeneric,
            pushNotificationsEnabled: true,
            quietHoursEnabled: false,
            quietHoursSummary: "22:00 – 07:00",
            showAgentCursor: true,
            requireBiometricLock: true,
            protectedApps: [
                ProtectedAppItem(
                    id: "app-1password",
                    name: "1Password",
                    bundleIdentifier: "com.1password.1password",
                    categoryLabel: "Password Manager",
                    isProtected: true
                ),
                ProtectedAppItem(
                    id: "app-keychain",
                    name: "Keychain Access",
                    bundleIdentifier: "com.apple.keychainaccess",
                    categoryLabel: "System Credentials",
                    isProtected: true
                ),
                ProtectedAppItem(
                    id: "app-banking",
                    name: "Mercury Banking",
                    bundleIdentifier: "com.mercury.mobile",
                    categoryLabel: "Finance",
                    isProtected: true
                ),
                ProtectedAppItem(
                    id: "app-messages",
                    name: "Messages",
                    bundleIdentifier: "com.apple.MobileSMS",
                    categoryLabel: "Private Comms",
                    isProtected: false
                ),
            ],
            account: .signedIn(
                displayName: "Jun",
                email: "jun@goat.si",
                initials: "J",
                workspaceLabel: "GOAT Personal"
            ),
            isOffline: false
        )
    }

    private func throwIfForced() throws {
        if let err = lock.withLock({ forcedError }) {
            throw err
        }
    }

    public func setOffline(_ offline: Bool) {
        lock.withLock {
            snapshot = snapshot.updating(isOffline: offline)
        }
    }

    public func loadSettings() async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock { snapshot }
    }

    public func updateAppearance(_ preference: AppearancePreference) async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock {
            snapshot = snapshot.updating(appearance: preference)
            return snapshot
        }
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock {
            snapshot = snapshot.updating(notificationPrivacy: mode)
            return snapshot
        }
    }

    public func setPushNotificationsEnabled(_ enabled: Bool) async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock {
            snapshot = snapshot.updating(pushNotificationsEnabled: enabled)
            return snapshot
        }
    }

    public func setQuietHoursEnabled(_ enabled: Bool) async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock {
            snapshot = snapshot.updating(quietHoursEnabled: enabled)
            return snapshot
        }
    }

    public func setShowAgentCursor(_ enabled: Bool) async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock {
            snapshot = snapshot.updating(showAgentCursor: enabled)
            return snapshot
        }
    }

    public func setRequireBiometricLock(_ enabled: Bool) async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock {
            snapshot = snapshot.updating(requireBiometricLock: enabled)
            return snapshot
        }
    }

    public func setProtectedAppEnabled(appID: String, isProtected: Bool) async throws -> SettingsSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard snapshot.protectedApps.contains(where: { $0.id == appID }) else {
                throw M4CServiceError.notFound(resource: "Protected app \(appID)")
            }
            let updated = snapshot.protectedApps.map { app in
                app.id == appID
                    ? ProtectedAppItem(
                        id: app.id,
                        name: app.name,
                        bundleIdentifier: app.bundleIdentifier,
                        categoryLabel: app.categoryLabel,
                        isProtected: isProtected
                    )
                    : app
            }
            snapshot = snapshot.updating(protectedApps: updated)
            return snapshot
        }
    }

    public func signOut() async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock {
            let email: String
            switch snapshot.account {
            case .signedIn(_, let currentEmail, _, _):
                email = currentEmail
            case .signedOut(let lastEmail):
                email = lastEmail
            }
            snapshot = snapshot.updating(account: .signedOut(lastEmail: email))
            return snapshot
        }
    }

    public func signBackIn() async throws -> SettingsSnapshot {
        try throwIfForced()
        return lock.withLock {
            snapshot = snapshot.updating(
                account: .signedIn(
                    displayName: savedAccountProfile.displayName,
                    email: savedAccountProfile.email,
                    initials: savedAccountProfile.initials,
                    workspaceLabel: savedAccountProfile.workspaceLabel
                )
            )
            return snapshot
        }
    }
}
