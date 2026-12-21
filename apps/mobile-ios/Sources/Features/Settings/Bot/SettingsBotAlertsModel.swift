import Foundation
import Observation

/// RN: SettingsGoatBotRouteScreen.tsx:221-268 and useMobileGoatBotModel.ts:94-150.
@Observable @MainActor
final class SettingsBotAlertsModel {
    private let load: @MainActor () async throws -> [SettingsBotAlertComputer]
    private let save: @MainActor (String, SettingsBotAlertChoice) async throws -> Void
    private(set) var computers: [SettingsBotAlertComputer] = []
    private(set) var error: String?
    private(set) var savingID: String?

    init(load: @escaping @MainActor () async throws -> [SettingsBotAlertComputer],
         save: @escaping @MainActor (String, SettingsBotAlertChoice) async throws -> Void) {
        self.load = load; self.save = save
    }

    func refresh() async {
        do {
            computers = try await load().filter { $0.connected && $0.supportsAttention }
            error = nil
        } catch {
            computers = []
            self.error = SettingsBotErrorFormatter.message(error, fallback: error.localizedDescription)
        }
    }

    func select(_ choice: SettingsBotAlertChoice, computerID: String) async {
        guard savingID == nil, let computer = computers.first(where: { $0.id == computerID }),
              computer.connected, computer.supportsAttention, computer.writable else { return }
        savingID = computerID
        error = nil
        do {
            try await save(computerID, choice)
            await refresh()
        } catch {
            self.error = SettingsBotErrorFormatter.message(error, fallback: error.localizedDescription)
        }
        savingID = nil
    }
}
