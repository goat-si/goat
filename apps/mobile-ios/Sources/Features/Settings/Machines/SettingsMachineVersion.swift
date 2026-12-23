import Foundation

/// Reads the GOAT version a computer runs.
public protocol SettingsMachineVersionReading: Sendable {
    func goatVersion(environmentID: String) async throws -> String?
}

struct LiveSettingsMachineVersion: SettingsMachineVersionReading {
    let client: any GoatCoreClientProtocol

    /// The computer's own server row of its update check. A phone may only ask a computer about itself (phone_policy.rs), and
    /// without `force` the computer answers from its last check.
    func goatVersion(environmentID: String) async throws -> String? {
        let raw = try await mobileLiveClient(client).performCanonicalRPC(
            environmentID: environmentID, method: "fleet_update_check",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["hosts": ["local"], "includeRuntimes": false]),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let check = root["fleetUpdateCheck"] as? [String: Any] ?? root
        let own = (check["appAndServers"] as? [[String: Any]] ?? []).first { $0["isLocal"] as? Bool == true || $0["host"] as? String == "local" }
        return (own?["currentVersion"] as? String)?.trimmedNonEmpty
    }
}

enum SettingsMachinePageL10n {
    static var goatVersion: String { SettingsL10n.pair(en: "GOAT version", ko: "GOAT 버전") }
    static var worktrees: String { SettingsL10n.pair(en: "Worktrees", ko: "워크트리") }
}
