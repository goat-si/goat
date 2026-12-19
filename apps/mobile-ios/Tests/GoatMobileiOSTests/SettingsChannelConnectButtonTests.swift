import Foundation
import Testing
@testable import GoatMobileiOSCore

/// MobileBotChannelsParts.tsx:528-538: the primary pill reads "Connecting..." only while that platform's connect runs.
@MainActor
@Suite("Settings channel connect button")
struct SettingsChannelConnectButtonTests {
    @Test func titleReadsConnectingOnlyWhileThatPlatformConnects() async throws {
        let gate = AsyncStream<Void>.makeStream()
        let model = SettingsBotChannelsModel(load: { .available(computer: "Studio", connections: []) }, run: { _ in
            for await _ in gate.stream { break }
            throw GoatCoreError.rpcFailure(message: "Sign in to your GOAT account for 1-Click channel onboarding, or use BYOB mode.")
        })
        await model.refresh()
        #expect(model.connectButtonTitle(.discord, count: 0) == "Connect Discord")
        let connecting = Task { await model.connect(.telegram) }
        while !model.isConnecting(.telegram) { await Task.yield() }
        #expect(model.connectButtonTitle(.telegram, count: 0) == "Connecting...")
        #expect(model.connectButtonTitle(.discord, count: 1) == "Add Discord Server")
        gate.continuation.yield()
        await connecting.value
        #expect(model.connectButtonTitle(.telegram, count: 0) == "Connect Telegram")
        #expect(model.connectFailure(.telegram) == "Sign in to your GOAT account for 1-Click channel onboarding, or use BYOB mode.")
    }
}
