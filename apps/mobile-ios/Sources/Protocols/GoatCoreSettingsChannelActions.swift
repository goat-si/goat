import Foundation

// RN: MobileBotChannelsParts.tsx:202-232, 388-426; useMobileBotChannels.ts:271-367.
public enum SettingsBotChannelOperation: Equatable, Sendable {
    case startOAuth(platform: SettingsBotChannelPlatform, callbackOrigin: String?)
    case completeOAuth(platform: SettingsBotChannelPlatform, state: String, handoffCode: String)
    // Credentials are write-only; never log or persist the operation.
    case configureByob(platform: SettingsBotChannelPlatform, connectionID: String?, botToken: String, appToken: String?, signingSecret: String?)
    case updateRouting(platform: SettingsBotChannelPlatform, connectionID: String, bindings: [SettingsBotChannelBinding])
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
    case linkCode(code: String, expiresAt: String, deepLinkURL: URL?)
}
