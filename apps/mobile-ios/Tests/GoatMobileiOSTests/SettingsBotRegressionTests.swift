import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings bot callback and refresh regressions")
struct SettingsBotRegressionTests {
    @Test func unsolicitedConnectorCallbackIsIgnored() async {
        var reads = 0
        let model = SettingsBotConnectorsModel(load: { reads += 1; return .noComputer }, canOpen: { _ in false }, onOpen: { _ in })
        await model.handleOAuthReturn(URL(string: "goat2://oauth/connector-callback?state=foreign&result=error")!)
        #expect(reads == 0)
        #expect(model.error == nil)
    }

    @Test func foreignChannelStateReferenceIsRejectedWhenTheStartNamedOne() {
        let url = URL(string: "goat2://oauth/callback?state_ref=foreign&handoff=fixture")!
        #expect(throws: GoatCoreError.self) {
            _ = try SettingsChannelOAuthCallback.parse(url, expectedScheme: "goat2", expectedState: "active-state-0123456789", expectedStateRef: "reference")
        }
    }

    /// RN accepts a bridge reference with a strong expected state; the host redeems the original state
    /// (mobileBotChannels.ts:115-120). The host's start response does not name the reference today.
    @Test func aBridgeReferenceIsAcceptedWhenTheStartNamedNone() throws {
        let url = URL(string: "goat2://oauth/callback?state_ref=bridge&handoff=fixture")!
        let result = try SettingsChannelOAuthCallback.parse(url, expectedScheme: "goat2", expectedState: "active-state-0123456789")
        #expect(result.state == "active-state-0123456789")
    }

    @Test func matchingChannelStateReferenceIsAccepted() throws {
        let url = URL(string: "goat2://oauth/callback?state_ref=reference&handoff=fixture")!
        let result = try SettingsChannelOAuthCallback.parse(url, expectedScheme: "goat2", expectedState: "active-state-0123456789", expectedStateRef: "reference")
        #expect(result.state == "active-state-0123456789")
    }

    @Test func channelRefreshFailureKeepsLoadedViewAndDoesNotSucceed() async {
        var reads = 0
        let model = SettingsBotChannelsModel(load: {
            reads += 1
            if reads > 1 { throw GoatCoreError.rpcFailure(message: "offline") }
            return .available(computer: "Studio", connections: [])
        }, run: { _ in .message("Saved") })
        await model.refresh()
        let result = await model.run(.configureByob(platform: .discord, connectionID: nil, botToken: "fixture", appToken: nil, signingSecret: nil))
        #expect(!result)
        #expect(model.showsPlatforms)
        #expect(model.actionFeedback == nil)
        #expect(model.actionError == "The action could not be completed. Try again.")
    }

    @Test func connectorRefreshFailureKeepsLoadedViewAndDoesNotSucceed() async {
        var reads = 0
        let model = SettingsBotConnectorsModel(load: {
            reads += 1
            if reads > 1 { throw GoatCoreError.rpcFailure(message: "offline") }
            return .available(connectors: [])
        }, canOpen: { _ in false }, onOpen: { _ in }, perform: { _ in nil })
        await model.refresh()
        let result = await model.perform(.revokeGrant(id: "fixture"))
        #expect(!result)
        #expect(model.showsLoadedContent)
        #expect(model.error == "The action could not be completed. Try again.")
    }
}

extension SettingsBotRegressionTests {
    @Test func previewAvatarCanBeGeneratedReadAndAdopted() async throws {
        let client = PreviewGoatCoreClient()
        let candidate = try await client.generateSettingsBotAvatar(environmentID: "studio", prompt: "A bot", model: nil)
        let image = try await client.loadSettingsBotAvatar(environmentID: "studio", path: candidate.previewURL)
        #expect(!image.isEmpty)
        let path = try await client.adoptSettingsBotAvatar(environmentID: "studio", mediaID: candidate.mediaID)
        #expect(try await client.loadSettingsBotAvatar(environmentID: "studio", path: path) == image)
        await #expect(throws: GoatCoreError.self) { _ = try await client.adoptSettingsBotAvatar(environmentID: "studio", mediaID: candidate.mediaID) }
    }

    @Test func previewResetsOnlyTheSelectedBotMemoryAndSession() async throws {
        let client = PreviewGoatCoreClient()
        client.previewBotMemory["member"] = ["keep"]
        try await client.resetSettingsBotMemory(environmentID: "studio", botID: "main")
        #expect(client.previewBotMemory["main"] == [])
        #expect(client.previewBotMemory["member"] == ["keep"])
        let messageCount = client.messagesByThreadID["thr-ios-scaffold"]?.count
        try await client.resetSettingsBotSession(environmentID: "studio", threadID: "thr-ios-scaffold")
        #expect(client.previewBotSessionContexts["thr-ios-scaffold"]?.isEmpty == true)
        #expect(client.messagesByThreadID["thr-ios-scaffold"]?.count == messageCount)
        await #expect(throws: GoatCoreError.self) { try await client.resetSettingsBotMemory(environmentID: "studio", botID: "missing") }
    }
}
