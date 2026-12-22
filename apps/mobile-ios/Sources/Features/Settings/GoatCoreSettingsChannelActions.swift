import Foundation

// RN: MobileBotChannelsParts.tsx:202-232, 388-426; useMobileBotChannels.ts:271-367.
public enum SettingsBotChannelOperation: Equatable, Sendable {
    case startOAuth(platform: SettingsBotChannelPlatform, callbackOrigin: String?)
    case completeOAuth(platform: SettingsBotChannelPlatform, state: String, handoffCode: String)
    // Credentials are write-only; never log or persist the operation.
    case configureByob(platform: SettingsBotChannelPlatform, connectionID: String?, botToken: String, appToken: String?, signingSecret: String?)
    case updateRouting(platform: SettingsBotChannelPlatform, connectionID: String, bindings: [SettingsBotChannelBinding])
    case setScope(platform: SettingsBotChannelPlatform, connectionID: String, scope: SettingsBotChannelScope)
    /// The workspace and the values the card showed go along, so the computer refuses a save over a newer change.
    case setToolOptIns(connectionID: String, teamID: String, expected: SettingsSlackToolOptIns, toolOptIns: SettingsSlackToolOptIns)
    case testPing(platform: SettingsBotChannelPlatform, connectionID: String)
    case reconnect(platform: SettingsBotChannelPlatform, connectionID: String)
    case issueLinkCode(platform: SettingsBotChannelPlatform, connectionID: String)
    case unlinkUser(platform: SettingsBotChannelPlatform, connectionID: String, externalUserID: String)
    case legacyTestPing(connectionID: String)
    case legacyReconnect(connectionID: String)
    case legacyIssueLinkCode(connectionID: String)
    case legacyUnlinkUser(connectionID: String, slackUserID: String)
    case legacySetToolOptIns(connectionID: String, toolOptIns: SettingsSlackToolOptIns)
}

public enum SettingsBotChannelOperationResult: Equatable, Sendable {
    case oauthStart(url: URL, state: String, botHandle: String?)
    case oauthStartWithReference(url: URL, state: String, stateRef: String, botHandle: String?)
    case connection(SettingsBotChannelConnection)
    case message(String)
    /// What a test ping found. The connection carries the status it left behind, when the computer sent it.
    case ping(ok: Bool, message: String?, connection: SettingsBotChannelConnection?)
    case linkCode(code: String, expiresAt: String, deepLinkURL: URL?)
}
