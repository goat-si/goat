import Foundation

extension SettingsBotConnectorsModel {
    enum InstructionsSave: Equatable { case saved(String), changedElsewhere(String), failed }

    /// Reads the computer's own text first, so an open page never puts old words back.
    func saveInstructions(_ text: String, connectorID: String, editedFrom original: String) async -> InstructionsSave {
        guard !busy else { return .failed }
        await refresh(preservingSnapshotOnFailure: true)
        guard error == nil, let current = instructions(of: connectorID) else { return .failed }
        guard current == original else { return .changedElsewhere(current) }
        let action = SettingsConnectorDetailAction.updateConnector(connectorID: connectorID, customInstructions: text, accountAction: nil)
        guard await performDetail(action) else { return .failed }
        // The computer may trim what it stores.
        return .saved(instructions(of: connectorID) ?? text)
    }

    private func instructions(of connectorID: String) -> String? {
        connectors.first { $0.id == connectorID }.map { $0.customInstructions ?? "" }
    }
}
