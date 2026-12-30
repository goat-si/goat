import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build26ChannelsProactiveTests: XCTestCase {

    private nonisolated static func wire(_ id: String, _ status: String) -> [String: Any] {
        ["id": id, "botId": "goat", "status": status, "kind": "morning", "title": id,
         "items": [["causeKey": "c", "title": "T", "sourceKind": "github", "muteSourceId": "acme/repo"]]]
    }

    func testD2NEW12OneTapKeepsWhatAnotherDeviceChanged() async throws {
        let fixtures = Build22BotsFullParityTests(), environment = Build22BotsFullParityTests.hub
        let hub = try await fixtures.hub()
        func settings(_ values: [String: Any]) -> [String: Any] { ["type": "settings", "settings": ["proactiveBot": values]] }
        await fixtures.emit([settings(["enabled": true, "morningBriefingEnabled": true])], hub)
        let client: LiveGoatCoreClient = hub.client
        let model = SettingsBotProactiveModel(
            load: { try await client.loadSettingsBotProactive(environmentID: environment) },
            save: { _, _ in XCTFail("The page's own copy was saved") },
            savePatch: { try await client.saveSettingsBotProactive(environmentID: $0, change: $1) },
            live: { await client.liveSettingsBotProactive(environmentID: $0) }
        )
        await model.refresh()
        XCTAssertEqual(model.snapshot?.settings.morningBriefingEnabled, true)
        await fixtures.emit([settings(["enabled": true, "morningBriefingEnabled": false])], hub)
        await model.update { $0.nudgeCooldownMinutes = 45 }
        let sent = try XCTUnwrap(hub.calls("update_settings").last?["proactiveBot"] as? [String: Any])
        XCTAssertEqual(sent["morningBriefingEnabled"] as? Bool, false, "Turned off in chat while the page was open")
        XCTAssertEqual(sent["nudgeCooldownMinutes"] as? Int, 45)

        await fixtures.emit([settings(["enabled": false])], hub)
        let requests = hub.calls("proactive_action").count
        await model.followLiveSettings()
        XCTAssertEqual(model.snapshot?.settings.enabled, false, "The open page follows")
        XCTAssertEqual(hub.calls("proactive_action").count, requests, "Without asking again")
    }

    @MainActor
    private final class Host {
        var live = SettingsBotProactiveSnapshot.preview(environmentID: "home")
        var fails = false
    }

    func testD2NEW12SaveUsesLatestSettings() async {
        let host = Host()
        var saved: SettingsBotProactiveSettings?
        let model = SettingsBotProactiveModel(load: { host.live }, save: { _, value in saved = value })
        await model.refresh()
        var changed = host.live.settings
        changed.morningBriefingEnabled = false
        host.live = SettingsBotProactiveSnapshot(environmentID: host.live.environmentID, computer: host.live.computer,
            connected: host.live.connected, canWrite: host.live.canWrite, canOperate: host.live.canOperate,
            discordTokenConfigured: host.live.discordTokenConfigured, settings: changed, audit: host.live.audit,
            settingsLoaded: true)
        await model.update { $0.contextualNudgesEnabled = false }
        XCTAssertEqual(saved?.morningBriefingEnabled, false)
        XCTAssertEqual(saved?.contextualNudgesEnabled, false)
        if let saved {
            let wire = LiveGoatCoreClientBotSettingsStore.encodeProactiveSettings(saved)
            XCTAssertEqual(wire["morningBriefingEnabled"] as? Bool, false)
            XCTAssertEqual(wire["contextualNudgesEnabled"] as? Bool, false)
        } else {
            XCTFail("Expected a settings write")
        }
    }

    func testD2NEW12DoesNotSaveWhenLatestReadFails() async {
        let host = Host()
        var writes = 0
        let model = SettingsBotProactiveModel(load: {
            if host.fails { throw GoatCoreError.coreBindingNotAttached(operation: "load") }
            return .preview(environmentID: "home")
        }, save: { _, _ in writes += 1 })
        await model.refresh()
        host.fails = true
        await model.update { $0.enabled = false }
        XCTAssertEqual(writes, 0)
        XCTAssertNotNil(model.error)
    }

    func testD2NEW12PatchReceivesTheLiveSettingsAtWriteTime() async {
        let host = Host()
        var sent: SettingsBotProactiveSettings?
        let model = SettingsBotProactiveModel(
            load: { host.live },
            save: { _, value in sent = value },
            savePatch: { _, change in
                var current = host.live.settings
                change(&current)
                sent = current
            }
        )
        await model.refresh()
        var changed = host.live.settings
        changed.nudgeCooldownMinutes = 45
        host.live = SettingsBotProactiveSnapshot(environmentID: "home", computer: host.live.computer, connected: true,
            canWrite: true, canOperate: true, discordTokenConfigured: false, settings: changed, audit: [])
        await model.update { $0.timezone = "Asia/Seoul" }
        XCTAssertEqual(sent?.nudgeCooldownMinutes, 45)
        XCTAssertEqual(sent?.timezone, "Asia/Seoul")
    }
}
