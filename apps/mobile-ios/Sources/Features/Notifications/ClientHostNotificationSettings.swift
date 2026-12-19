import Foundation

/// The computer's notification settings through the core client (RN HostNotificationSettingsSection.tsx:58-139).
/// RN reads from the GOAT Bot home machine, else the first connected one, and shows nothing unless that machine is
/// connected and answers. The client exposes no GOAT Bot home yet, so the target is the first connected machine.
@MainActor
public final class ClientHostNotificationSettings: HostNotificationSettingsServing {
    private let client: any GoatCoreClientProtocol
    private let machines: @MainActor () -> [SettingsMachineRecord]

    public init(client: any GoatCoreClientProtocol, machines: @escaping @MainActor () -> [SettingsMachineRecord]) {
        self.client = client
        self.machines = machines
    }

    /// First connected machine (online or degraded), else none: RN returns null while the target is not connected.
    nonisolated static func target(in machines: [SettingsMachineRecord]) -> String? {
        machines.first { $0.status == .online || $0.status == .degraded }?.id
    }

    public func read() async -> HostNotificationSettingsSnapshot? {
        guard let environmentID = Self.target(in: machines()) else { return nil }
        return try? await client.loadHostNotificationSettings(environmentID: environmentID)
    }

    public func update(_ settings: HostNotificationSettings) async -> HostNotificationSettingsUpdate {
        guard let environmentID = Self.target(in: machines()) else { return .failed(message: nil) }
        do {
            return .saved(try await client.updateHostNotificationSettings(environmentID: environmentID, settings: settings))
        } catch let GoatCoreError.rpcFailure(message) where !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return .failed(message: message)
        } catch {
            return .failed(message: nil)
        }
    }
}
