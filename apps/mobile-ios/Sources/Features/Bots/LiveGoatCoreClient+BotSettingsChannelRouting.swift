import Foundation

/// Read-only channel routing data used by Settings > Channels. The phone never asks the host for a
/// second bot list: bot names come from the profiles Settings already reads.
public protocol SettingsBotChannelRoutingServing: Sendable {
    func listBotChannelScopes(
        platform: SettingsBotChannelPlatform,
        connectionID: String
    ) async throws -> [SettingsBotChannelScopeOption]
    func listBotChannelBots() async throws -> [SettingsBotChannelBotOption]
}

extension LiveGoatCoreClient: SettingsBotChannelRoutingServing {
    public func listBotChannelScopes(
        platform: SettingsBotChannelPlatform,
        connectionID: String
    ) async throws -> [SettingsBotChannelScopeOption] {
        let state = resolveBotSettingsHomeState()
        guard let environmentID = state.channelsTargetID else {
            throw GoatCoreError.rpcFailure(message: "No paired computer available.")
        }
        let connected = try requireConnectedBotSettingsEnvironment(environmentID)
        let response = try await callBotChannelRPC(
            environmentID: connected,
            request: Self.listScopesRequest(platform: platform, connectionID: connectionID)
        )
        return try Self.parseBotChannelScopes(response)
    }

    /// The bots of the computer that has the connections, by the IDs it knows them by.
    public func listBotChannelBots() async throws -> [SettingsBotChannelBotOption] {
        guard let environmentID = resolveBotSettingsHomeState().channelsTargetID else {
            throw GoatCoreError.rpcFailure(message: "No paired computer available.")
        }
        let connected = try requireConnectedBotSettingsEnvironment(environmentID)
        return try await fetchRawBotProfiles(environmentID: connected)
            .compactMap(Self.parseSettingsBotProfile)
            .filter { !$0.archived }
            .map { SettingsBotChannelBotOption(id: $0.id, name: $0.name) }
            .sorted { lhs, rhs in
                let nameOrder = lhs.name.localizedCaseInsensitiveCompare(rhs.name)
                return nameOrder == .orderedSame ? lhs.id < rhs.id : nameOrder == .orderedAscending
            }
    }
}

extension MobileBotForwarding {
    public func listBotChannelScopes(
        platform: SettingsBotChannelPlatform,
        connectionID: String
    ) async throws -> [SettingsBotChannelScopeOption] {
        try await mobileLiveClient(self).listBotChannelScopes(platform: platform, connectionID: connectionID)
    }

    public func listBotChannelBots() async throws -> [SettingsBotChannelBotOption] {
        try await mobileLiveClient(self).listBotChannelBots()
    }
}

extension CutoverGatedGoatCoreClient: SettingsBotChannelRoutingServing {}
extension DeferredLiveGoatCoreClient: SettingsBotChannelRoutingServing {}
