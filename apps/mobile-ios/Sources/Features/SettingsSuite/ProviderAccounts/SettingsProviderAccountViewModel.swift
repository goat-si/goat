import Foundation
import Observation

@MainActor
protocol SettingsProviderAuthServing {
    func logout(environmentID: String, instanceID: String) async throws
}

/// Sign-out confirmation (apps/mobile/src/features/settings/SettingsProviderAccountsRouteScreen.tsx:492-515).
@Observable
@MainActor
final class SettingsProviderAccountViewModel {
    let environmentID: String
    let instanceID: String
    private(set) var signOutConfirmationPresented = false
    private(set) var errorMessage: String?
    private(set) var pending = false
    @ObservationIgnored private let auth: any SettingsProviderAuthServing
    @ObservationIgnored private let canManage: @MainActor () -> Bool
    init(environmentID: String, instanceID: String, auth: any SettingsProviderAuthServing,
         canManage: @escaping @MainActor () -> Bool) {
        self.environmentID = environmentID; self.instanceID = instanceID; self.auth = auth; self.canManage = canManage
    }
    func requestSignOut() {
        guard !pending, canManage() else { return }
        signOutConfirmationPresented = true
    }
    func cancelSignOut() { signOutConfirmationPresented = false }
    func confirmSignOut() async {
        guard signOutConfirmationPresented, !pending, canManage() else { return }
        signOutConfirmationPresented = false
        pending = true
        errorMessage = nil
        defer { pending = false }
        do { try await auth.logout(environmentID: environmentID, instanceID: instanceID) }
        catch { errorMessage = SettingsHostErrorText.message(error) }
    }
}
