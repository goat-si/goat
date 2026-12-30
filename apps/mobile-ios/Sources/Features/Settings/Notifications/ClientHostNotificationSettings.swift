import Foundation

/// The computer's notification settings through the core client (RN HostNotificationSettingsSection.tsx:58-139).
/// Prefers the GOAT Bot home machine when connected, else falls back to the first connected machine.
@MainActor
public final class ClientHostNotificationSettings: HostNotificationSettingsServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let preferences: SettingsPreferences?

    public init(
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord],
        preferences: SettingsPreferences? = nil
    ) {
        self.client = client
        self.machines = machines
        self.preferences = preferences
    }

    /// Preferred connected GOAT Bot home machine, else first connected machine (online or degraded).
    nonisolated static func target(in machines: [SettingsMachineRecord], preferredID: String? = nil) -> String? {
        if let preferredID,
           let preferred = machines.first(where: { $0.id == preferredID && ($0.status == .online || $0.status == .degraded) }) {
            return preferred.id
        }
        return machines.first { $0.status == .online || $0.status == .degraded }?.id
    }

    public func read() async -> HostNotificationSettingsSnapshot? {
        guard let environmentID = Self.target(in: machines(), preferredID: preferences?.document.goatBotEnvironmentId) else { return nil }
        return try? await client.loadHostNotificationSettings(environmentID: environmentID)
    }

    public func update(_ settings: HostNotificationSettings) async -> HostNotificationSettingsUpdate {
        guard let environmentID = Self.target(in: machines(), preferredID: preferences?.document.goatBotEnvironmentId) else { return .failed(message: nil) }
        do {
            return .saved(try await client.updateHostNotificationSettings(environmentID: environmentID, settings: settings))
        } catch let GoatCoreError.rpcFailure(message) where !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return .failed(message: message)
        } catch {
            return .failed(message: nil)
        }
    }
}

/// Unattached clients fail honestly; Settings > Notifications then hides the computer's sections, as RN does until
/// goat2.notifications.get answers (HostNotificationSettingsSection.tsx:98-100).
public extension GoatCoreClientProtocol {
    func loadHostNotificationSettings(environmentID: String) async throws -> HostNotificationSettingsSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadHostNotificationSettings")
    }
    func updateHostNotificationSettings(environmentID: String, settings: HostNotificationSettings) async throws -> HostNotificationSettings {
        throw GoatCoreError.coreBindingNotAttached(operation: "updateHostNotificationSettings")
    }
}
