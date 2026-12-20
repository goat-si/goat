#if DEBUG
import Foundation

@MainActor
private final class SettingsAccountPreviewService: SettingsAccountServing {
    /// Sign out and Unbind change it the way the host does (RN goat2AccountClient.ts), so a demo walk sees the tap land.
    private var status: SettingsAccountStatus
    /// Revoke removes a session or device, so a device walk sees the tap land.
    private var sessions = [
        SettingsWebSession(id: "web-1", origin: "https://goat.example", browserLabel: "Safari", ipRegion: "Seoul", connected: true, expiresAt: Date().addingTimeInterval(3600)),
    ]
    private var devices = [SettingsMeshDevice(id: "phone-1", name: "Jun's iPhone", kind: .phone, platform: "ios", connected: true)]
    init(_ status: SettingsAccountStatus) { self.status = status }
    func loadStatus(machineID: String) async throws -> SettingsAccountStatus { status }
    func logout(machineID: String) async throws -> SettingsAccountStatus {
        status = SettingsAccountPreviewFixtures.signedOutStatus
        return status
    }
    func unbind(machineID: String) async throws -> SettingsAccountStatus {
        status.meshBound = false
        return status
    }
    func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
        SettingsAccountDeleteOutcome(deleted: false, inFlight: false, message: nil, steps: [], partialWarnings: [], status: status)
    }
    func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState {
        SettingsWebSessionsState(sessions: sessions, pendingRevoke: false)
    }
    func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult {
        sessions.removeAll { $0.id == sessionID }
        return SettingsWebSessionRevokeResult(pending: false)
    }
    func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult {
        sessions.removeAll()
        return SettingsWebSessionRevokeResult(pending: false)
    }
    func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] { devices }
    func revokeMeshDevice(machineID: String, deviceID: String) async throws { devices.removeAll { $0.id == deviceID } }
}

@MainActor
private final class SettingsAccountPreviewCopier: SettingsTextCopying {
    func copy(_ value: String) {}
}

public enum SettingsAccountPreviewFixtures {
    public static let machine = SettingsMachineRecord(id: "studio", label: "Mac Studio", hostAddress: "studio.local", status: .online)
    public static let signedInStatus = SettingsAccountStatus(
        authenticated: true,
        account: SettingsAccountIdentity(accountID: "acct_1234567890", email: "ada@trygoat.ai", displayName: "Ada Lovelace", provider: "github"),
        earlyAccessTier: "pro",
        meshBound: true,
        deletionPending: false,
        pendingDeletionEmail: nil,
        pendingDeletionAccountID: nil,
        deletionHold: false,
        activeRunsCount: 1
    )
    public static let signedOutStatus = SettingsAccountStatus(
        authenticated: false, account: nil, earlyAccessTier: nil, meshBound: false, deletionPending: false,
        pendingDeletionEmail: nil, pendingDeletionAccountID: nil, deletionHold: false, activeRunsCount: nil
    )

    /// The signed-in account the preview demo launch shows (keeper device walks: Revoke a web session).
    @MainActor
    public static func demoService() -> any SettingsAccountServing { SettingsAccountPreviewService(signedInStatus) }

    @MainActor
    public static func signedInModel() async -> SettingsAccountViewModel {
        let model = SettingsAccountViewModel(
            machine: machine, service: SettingsAccountPreviewService(signedInStatus), copier: SettingsAccountPreviewCopier(), onOpen: { _ in }
        )
        await model.load()
        return model
    }

    @MainActor
    public static func signedOutModel() async -> SettingsAccountViewModel {
        let model = SettingsAccountViewModel(
            machine: machine, service: SettingsAccountPreviewService(signedOutStatus), copier: SettingsAccountPreviewCopier(), onOpen: { _ in }
        )
        await model.load()
        return model
    }

    @MainActor
    public static func deleteModel() async -> SettingsAccountDeleteViewModel {
        let model = SettingsAccountDeleteViewModel(machine: machine, status: signedInStatus, service: SettingsAccountPreviewService(signedInStatus))
        model.acknowledged = true
        model.typedEmail = "ada@trygoat.ai"
        model.typedPhrase = "DELETE ACCOUNT"
        return model
    }
}
#endif
