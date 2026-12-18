import Foundation
import Observation

/// Presentation ViewModel for the M4-C Settings surface managing appearance, notification
/// preferences, privacy/security toggles (`showAgentCursor`, biometric lock, protected apps),
/// and sign-out confirmation with sign-back-in reverse state.
@Observable
@MainActor
public final class SettingsViewModel {
    public let service: any SettingsServiceProtocol
    public let biometricAuthorizer: any BiometricApprovalAuthorizer

    public private(set) var loadState: SettingsLoadState = .idle
    public var pendingConfirmation: PendingSettingsConfirmation?
    public private(set) var isMutating: Bool = false
    public private(set) var statusBannerMessage: String?
    public private(set) var actionErrorMessage: String?

    private var loadGeneration: UInt64 = 0
    private var appearanceGeneration: UInt64 = 0
    private var privacyGeneration: UInt64 = 0

    public init(
        service: any SettingsServiceProtocol,
        biometricAuthorizer: any BiometricApprovalAuthorizer = FailClosedBiometricAuthorizer()
    ) {
        self.service = service
        self.biometricAuthorizer = biometricAuthorizer
    }

    public var snapshot: SettingsSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public func load(preserveBanner: Bool = false) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        loadState = .loading
        actionErrorMessage = nil
        if !preserveBanner {
            statusBannerMessage = nil
        }
        do {
            let loaded = try await service.loadSettings()
            guard gen == loadGeneration else { return }
            loadState = .loaded(loaded)
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func updateAppearance(_ preference: AppearancePreference) async {
        appearanceGeneration &+= 1
        let gen = appearanceGeneration
        actionErrorMessage = nil
        do {
            let updated = try await service.updateAppearance(preference)
            guard gen == appearanceGeneration else { return }
            loadState = .loaded(updated)
            statusBannerMessage = "Appearance set to \(preference.rawValue)."
        } catch {
            guard gen == appearanceGeneration else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    public func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async {
        privacyGeneration &+= 1
        let gen = privacyGeneration
        actionErrorMessage = nil
        do {
            let updated = try await service.updateNotificationPrivacy(mode)
            guard gen == privacyGeneration else { return }
            loadState = .loaded(updated)
            statusBannerMessage = "Lock-screen privacy set to \(mode.displayTitle)."
        } catch {
            guard gen == privacyGeneration else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    public func setPushNotificationsEnabled(_ enabled: Bool) async {
        actionErrorMessage = nil
        do {
            let updated = try await service.setPushNotificationsEnabled(enabled)
            loadState = .loaded(updated)
            statusBannerMessage = enabled ? "Push notifications enabled." : "Push notifications paused."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func setQuietHoursEnabled(_ enabled: Bool) async {
        actionErrorMessage = nil
        do {
            let updated = try await service.setQuietHoursEnabled(enabled)
            loadState = .loaded(updated)
            statusBannerMessage = enabled ? "Quiet hours enabled." : "Quiet hours disabled."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func setShowAgentCursor(_ enabled: Bool) async {
        actionErrorMessage = nil
        do {
            let updated = try await service.setShowAgentCursor(enabled)
            loadState = .loaded(updated)
            statusBannerMessage = enabled
                ? "Agent cursor overlay enabled."
                : "Agent cursor overlay hidden."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    /// Changing biometric lock status fails closed unless biometric authentication succeeds.
    public func setRequireBiometricLock(_ enabled: Bool) async {
        guard !isMutating else { return }
        actionErrorMessage = nil
        isMutating = true
        defer { isMutating = false }

        let reason = enabled
            ? "Authenticate to require biometrics for GOAT approvals and lock."
            : "Authenticate to disable biometric lock on this device."
        let outcome = await biometricAuthorizer.authorizeApproval(reason: reason)
        switch outcome {
        case .authorized:
            do {
                let updated = try await service.setRequireBiometricLock(enabled)
                loadState = .loaded(updated)
                statusBannerMessage = enabled
                    ? "Biometric lock enabled."
                    : "Biometric lock disabled."
            } catch {
                actionErrorMessage = error.localizedDescription
            }
        case .cancelled:
            actionErrorMessage = "Biometric verification cancelled; lock setting unchanged."
        case .denied(let detail):
            actionErrorMessage = "Biometric verification denied: \(detail)"
        case .unavailable(let detail):
            actionErrorMessage = "Biometric lock change blocked: \(detail)"
        }
    }

    public func toggleProtectedApp(appID: String) async {
        guard let current = snapshot?.protectedApps.first(where: { $0.id == appID }) else { return }
        actionErrorMessage = nil
        do {
            let nextProtected = !current.isProtected
            let updated = try await service.setProtectedAppEnabled(appID: appID, isProtected: nextProtected)
            loadState = .loaded(updated)
            statusBannerMessage = nextProtected
                ? "\(current.name) added to protected apps."
                : "\(current.name) removed from protected apps."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func requestSignOutConfirmation() {
        guard case .signedIn(_, let email, _, _) = snapshot?.account else { return }
        pendingConfirmation = .signOut(email: email)
    }

    public func cancelConfirmation() {
        pendingConfirmation = nil
    }

    public func confirmSignOut() async {
        guard let pending = pendingConfirmation, !isMutating else { return }
        pendingConfirmation = nil
        guard case .signOut = pending else { return }
        isMutating = true
        actionErrorMessage = nil
        defer { isMutating = false }

        do {
            let updated = try await service.signOut()
            loadState = .loaded(updated)
            statusBannerMessage = "Signed out of this device."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    /// Reverse state for sign-out so the user is never stranded on a dead-end surface.
    public func signBackIn() async {
        guard !isMutating else { return }
        isMutating = true
        actionErrorMessage = nil
        defer { isMutating = false }

        do {
            let updated = try await service.signBackIn()
            loadState = .loaded(updated)
            statusBannerMessage = "Signed back in."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }
}
