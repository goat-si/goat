import Foundation

/// Connect Apps on the Bots tab.
@MainActor
enum BotsConnectApps {
    static func model(for workspace: WorkspaceViewModel, routes: BotsTabRoutes) -> SettingsBotConnectorsModel {
        SettingsPageDestinations.connectorsModel(
            client: workspace.client, callbackScheme: workspace.identity.urlScheme, canOpen: { routes.canOpenSettingsPage($0) },
            open: { routes.openSettingsPage($0.name) }, preferredComputerID: workspace.fleetUI.selectedEnvironmentId
        )
    }
}

/// The dot needs the connectors of one computer. They are read when the tab shows, and not again for a while.
struct BotsConnectAppsClock {
    static let pause: TimeInterval = 300
    private var reads: [String: Date] = [:]

    func isDue(_ id: String, now: Date = Date()) -> Bool { reads[id].map { now.timeIntervalSince($0) >= Self.pause } ?? true }
    mutating func markRead(_ id: String, now: Date = Date()) { reads = [id: now] }
}

extension SettingsBotConnectorsModel {
    /// Reads the picked computer, or the one on screen when none is picked.
    func show(computerID: String?) async {
        if let computerID, computerID != selectedComputerID, computers.contains(where: { $0.id == computerID }) {
            await selectComputer(computerID)
        } else {
            await refresh(preservingSnapshotOnFailure: true)
        }
    }
}
