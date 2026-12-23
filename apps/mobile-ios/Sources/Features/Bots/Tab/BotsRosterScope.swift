import Foundation

/// Shared fleet selection for the Bots tab. An empty selection means All machines; a non-empty id is kept even when
/// that computer is offline or temporarily absent from the machine list so its cached roster remains addressable.
public enum BotsRosterScope {
    public static func filtered(_ bots: [BotRosterItem], selectedMachineID: String?) -> [BotRosterItem] {
        guard let selected = selectedMachineID?.trimmingCharacters(in: .whitespacesAndNewlines), !selected.isEmpty else {
            return bots
        }
        return bots.filter { $0.machineID == selected }
    }
}
