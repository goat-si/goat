import Foundation
import Testing
@testable import GoatMobileiOSCore

/// A refused or failed channel connect says why, in RN's words (runConnectPlatformFlow, useMobileBotChannels.ts:278-373;
/// parseBotChannelOAuthCallback, mobileBotChannels.ts:49-121).
@MainActor
@Suite("Settings channel connect messages")
struct SettingsChannelConnectMessagesTests {
    private let state = "expected-state-123456"

    private func model(_ run: @escaping @MainActor (SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult,
                       authorize: @escaping @MainActor (URL) async throws -> URL = { _ in throw SettingsChannelAuthorizationError.cancelled },
                       openTelegram: @escaping @MainActor (URL) async throws -> Void = { _ in }) -> SettingsBotChannelsModel {
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: []) }, run: run)
        model.setAuthorizationHandlers(authorize: authorize, openTelegram: openTelegram)
        return model
    }

    @Test func refusedStartShowsTheHostMessage() async {
        let refused = model { _ in throw GoatCoreError.rpcFailure(message: "Slack is not set up on this computer.") }
        await refused.connect(.slack)
        #expect(refused.connectFailure(.slack) == "Slack is not set up on this computer.")

        let missingURL = model { _ in .message("Saved") }
        await missingURL.connect(.discord)
        #expect(missingURL.connectFailure(.discord) == "The computer did not return an onboarding URL.")
    }

    @Test func telegramFailuresUseRNCopy() async {
        let untrusted = model { _ in .oauthStart(url: URL(string: "https://example.com/bot")!, state: "s", botHandle: nil) }
        await untrusted.connect(.telegram)
        #expect(untrusted.connectFailure(.telegram) == "Telegram deep-link URL was rejected.")

        let unopened = model({ _ in .oauthStart(url: URL(string: "https://t.me/trygoat_ai_bot")!, state: "s", botHandle: nil) },
                             openTelegram: { _ in throw GoatCoreError.rpcFailure(message: "") })
        await unopened.connect(.telegram)
        #expect(unopened.connectFailure(.telegram) == "Couldn't open Telegram on this device.")
    }

    @Test func browserAndCallbackFailuresUseRNCopy() async {
        let start: @MainActor (SettingsBotChannelOperation) async throws -> SettingsBotChannelOperationResult = { [state] _ in
            .oauthStart(url: URL(string: "https://example.com/oauth")!, state: state, botHandle: nil)
        }
        let noBrowser = model(start, authorize: { _ in throw GoatCoreError.rpcFailure(message: "") })
        await noBrowser.connect(.slack)
        #expect(noBrowser.connectFailure(.slack) == "Couldn't open system browser.")

        let wrongState = model(start, authorize: { _ in URL(string: "goat2://oauth/callback?state=wrong&handoff=token")! })
        await wrongState.connect(.slack)
        #expect(wrongState.connectFailure(.slack) == "OAuth state mismatch. Please try connecting again.")

        let declined = model(start, authorize: { _ in URL(string: "goat2://oauth/callback?error=access_denied")! })
        await declined.connect(.slack)
        #expect(declined.connectFailure(.slack) == "access_denied")

        let noHandoff = model(start, authorize: { [state] _ in URL(string: "goat2://oauth/callback?state=\(state)")! })
        await noHandoff.connect(.slack)
        #expect(noHandoff.connectFailure(.slack) == "OAuth callback did not include a handoff code.")

        let otherRedirect = model(start, authorize: { _ in URL(string: "goat2://other/callback?handoff=token")! })
        await otherRedirect.connect(.slack)
        #expect(otherRedirect.connectFailure(.slack) == "OAuth callback did not match the allowlisted app redirect URI.")
    }

    @Test func completionFailuresUseRNCopy() async {
        func flow(_ complete: @escaping @MainActor () throws -> SettingsBotChannelOperationResult) -> SettingsBotChannelsModel {
            model({ [state] operation in
                if case .startOAuth = operation { return .oauthStart(url: URL(string: "https://example.com/oauth")!, state: state, botHandle: nil) }
                return try complete()
            }, authorize: { [state] _ in URL(string: "goat2://oauth/callback?state=\(state)&handoff=token")! })
        }
        let refused = flow { throw GoatCoreError.rpcFailure(message: "The bridge refused this workspace.") }
        await refused.connect(.slack)
        #expect(refused.connectFailure(.slack) == "The bridge refused this workspace.")

        let noConnection = flow { .message("done") }
        await noConnection.connect(.slack)
        #expect(noConnection.connectFailure(.slack) == "The computer finished OAuth without returning the connection.")
    }
}
