import XCTest
@testable import GoatMobileiOSCore

/// Build 26, lane 7: what Settings sends when a bot's tools (BO-03) or cache time (BO-05) change.
@MainActor
final class Build26BotToolsSaveTests: XCTestCase {
    private static let environment = Build22BotsFullParityTests.hub

    /// A paired computer whose Helper has these settings.
    private func hub(
        _ settings: [String: Any], status: [String: Any] = ["botTools": true, "botSkillsDenylist": true, "botTurnEconomy": true, "botCacheKeepwarm": true]
    ) async throws -> Build22BotsFullParityTests.Hub {
        let fixtures = Build22BotsFullParityTests()
        let bot: [String: Any] = ["botId": "helper", "role": "member", "name": "Helper", "sessionThreadId": "thr-helper"]
        let hub = try await fixtures.hub([
            ["type": "host_status"].merging(status) { $1 }, ["type": "bot_changed", "subId": "c", "bot": bot.merging(settings) { $1 }],
        ])
        return hub
    }

    private func sent(_ hub: Build22BotsFullParityTests.Hub) -> NSDictionary? { hub.calls("update_bot").last as NSDictionary? }

    func testSavingOneListSendsBothAsTheComputerHasThem() async throws {
        let hub = try await hub(["tools": ["mcpServers": ["linear"], "skills": ["except": ["deploy"]]]])
        try await hub.client.saveSettingsBotTools(environmentID: Self.environment, botID: "helper", kind: .mcpServers, selection: .names(["linear", "github"]), editedFrom: .names(["linear"]))
        XCTAssertEqual(sent(hub), ["botId": "helper", "tools": ["mcpServers": ["linear", "github"], "skills": ["except": ["deploy"]]]])

        try await hub.client.saveSettingsBotTools(environmentID: Self.environment, botID: "helper", kind: .skills, selection: .all, editedFrom: .except(["deploy"]))
        XCTAssertEqual(sent(hub), ["botId": "helper", "tools": ["mcpServers": ["linear"], "skills": "all"]])
    }

    func testABotWithoutLimitsKeepsTheOtherListOpen() async throws {
        let hub = try await hub([:])
        try await hub.client.saveSettingsBotTools(environmentID: Self.environment, botID: "helper", kind: .skills, selection: .except(["deploy"]), editedFrom: .all)
        XCTAssertEqual(sent(hub), ["botId": "helper", "tools": ["mcpServers": "all", "skills": ["except": ["deploy"]]]])
    }

    func testAnUnknownFormAndAnOlderComputerSendNothing() async throws {
        let future = try await hub(["tools": ["mcpServers": ["prefix": "git"], "skills": "all"]])
        let old = try await hub([:], status: [:])
        for hub in [future, old] {
            do {
                try await hub.client.saveSettingsBotTools(environmentID: Self.environment, botID: "helper", kind: .skills, selection: .names([]), editedFrom: .all)
                XCTFail("The save went through")
            } catch {}
            XCTAssertTrue(hub.calls("update_bot").isEmpty)
        }
        let snapshot = try await old.client.loadSettingsBotTools(environmentID: Self.environment)
        XCTAssertFalse(snapshot.supportsTools)
        XCTAssertFalse(snapshot.supportsExcept)
        XCTAssertFalse(snapshot.supportsCache)
    }

    func testAListChangedElsewhereIsNotReplacedUnseen() async throws {
        let hub = try await hub(["tools": ["mcpServers": ["linear"], "skills": "all"]])
        let model = SettingsBotToolsModel(environmentID: Self.environment, service: hub.client)
        await model.refresh()
        await Build22BotsFullParityTests().emit([["type": "bot_changed", "subId": "c", "bot": [
            "botId": "helper", "role": "member", "name": "Helper", "sessionThreadId": "thr-helper",
            "tools": ["mcpServers": ["linear", "github"], "skills": "all"],
        ]]], hub)
        let first = await model.save(.names(["linear", "slack"]), kind: .mcpServers, botID: "helper", editedFrom: .names(["linear"]))
        XCTAssertFalse(first)
        XCTAssertTrue(hub.calls("update_bot").isEmpty)
        await model.refresh()
        XCTAssertEqual(model.saveError, BotL10n.toolsChanged(GoatL10n.activeLocale), "It stays while the page follows the computer")
        let current = try XCTUnwrap(model.snapshot?.bots.first { $0.id == "helper" }?.tools.mcpServers)
        XCTAssertEqual(current, .names(["linear", "github"]), "The page now has the computer's list")
        let second = await model.save(.names(["linear", "slack"]), kind: .mcpServers, botID: "helper", editedFrom: current)
        XCTAssertTrue(second, "Saving again replaces it knowingly")
        XCTAssertNil(model.saveError)
        XCTAssertEqual(sent(hub), ["botId": "helper", "tools": ["mcpServers": ["linear", "slack"], "skills": "all"]])
    }

    func testTheCacheTimeKeepsTheChoiceToCompact() async throws {
        let hub = try await hub(["cachePolicy": ["keepwarmWindowMinutes": 180, "expiryCompactionEnabled": true]])
        let snapshot = try await hub.client.loadSettingsBotTools(environmentID: Self.environment)
        XCTAssertTrue(snapshot.supportsCache)
        XCTAssertEqual(snapshot.bots.first { $0.id == "helper" }?.cacheWindow, 180)
        try await hub.client.saveSettingsBotCacheWindow(environmentID: Self.environment, botID: "helper", minutes: 720)
        XCTAssertEqual(sent(hub), ["botId": "helper", "cachePolicy": ["keepwarmWindowMinutes": 720, "expiryCompactionEnabled": true]])
        try await hub.client.saveSettingsBotCacheWindow(environmentID: Self.environment, botID: "helper", minutes: nil)
        XCTAssertEqual(sent(hub), ["botId": "helper", "cachePolicy": ["expiryCompactionEnabled": true]], "Off leaves the field out")
    }

    func testOnlyALossOfToolsAsksBeforeItStopsWork() {
        func narrows(_ next: SettingsBotToolSelection, _ saved: SettingsBotToolSelection, _ kind: SettingsBotToolKind = .mcpServers) -> Bool {
            next.narrows(saved, kind: kind)
        }
        XCTAssertTrue(narrows(.names(["a"]), .all))
        XCTAssertTrue(narrows(.names(["a"]), .names(["a", "b"])))
        XCTAssertFalse(narrows(.names(["a", "b"]), .names(["a"])))
        XCTAssertFalse(narrows(.all, .names([])))
        XCTAssertFalse(narrows(.except([]), .all, .skills))
        XCTAssertTrue(narrows(.except(["a", "b"]), .except(["a"]), .skills))
        XCTAssertFalse(narrows(.except(["a"]), .except(["a", "b"]), .skills))
        XCTAssertTrue(narrows(.names(["a"]), .except(["b"]), .skills))
        XCTAssertFalse(narrows(.names(["deploy"]), .names(["goat:deploy"]), .skills), "The bare name covers the GOAT skill")
        XCTAssertTrue(narrows(.names(["goat:deploy"]), .names(["deploy"]), .skills), "The other way round loses the bare one")
    }

    func testNamesAreReadPerLineAndHeldToTheHostsLimits() {
        XCTAssertEqual(SettingsBotToolSelection.names(in: " linear \n\ngithub\r\nlinear"), ["linear", "github"])
        let english = Locale(identifier: "en")
        XCTAssertNil(SettingsBotToolsModel.problem(.names((0..<256).map(String.init)), locale: english))
        XCTAssertNotNil(SettingsBotToolsModel.problem(.names((0..<257).map(String.init)), locale: english))
        XCTAssertNotNil(SettingsBotToolsModel.problem(.except([String(repeating: "a", count: 257)]), locale: english))
        XCTAssertEqual(SettingsBotToolsSection.windows(including: 90), [0, 90, 180, 360, 720, 1_440])
    }
}
