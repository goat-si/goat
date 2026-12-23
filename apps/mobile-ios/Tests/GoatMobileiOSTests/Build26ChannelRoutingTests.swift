import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class Build26ChannelRoutingTests: XCTestCase {
    func testBO12ListScopesRequestUsesOnlyThePhoneSafeFields() throws {
        let request = LiveGoatCoreClient.listScopesRequest(platform: .slack, connectionID: "slack-1")
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])

        XCTAssertEqual(object["op"] as? String, "list_scopes")
        XCTAssertEqual(object["platform"] as? String, "slack")
        XCTAssertEqual(object["connectionId"] as? String, "slack-1")
        XCTAssertEqual(object.count, 3)
        XCTAssertNil(object["machine"])
    }

    func testBO12ParsesScopesWithAndWithoutKind() throws {
        let response: [String: Any] = [
            "kind": "scopes",
            "scopes": [
                ["id": "C123", "name": "General", "isPrivate": false, "isMember": true, "kind": "channel"],
                ["id": "D456", "name": "Direct", "isPrivate": true, "isMember": false],
            ],
        ]

        let scopes = try LiveGoatCoreClient.parseBotChannelScopes(response)

        XCTAssertEqual(scopes, [
            SettingsBotChannelScopeOption(id: "C123", name: "General", isPrivate: false, isMember: true, kind: "channel"),
            SettingsBotChannelScopeOption(id: "D456", name: "Direct", isPrivate: true, isMember: false, kind: nil),
        ])
    }

    func testBO12FiltersChannelsAndBotsByNameOrID() {
        let channels = [
            SettingsBotChannelScopeOption(id: "C-GENERAL", name: "General"),
            SettingsBotChannelScopeOption(id: "C-OPS", name: "Operations"),
        ]
        let bots = [
            SettingsBotChannelBotOption(id: "goat", name: "GOAT"),
            SettingsBotChannelBotOption(id: "writer", name: "Release Writer"),
        ]

        XCTAssertEqual(SettingsChannelRoutingSelection.filtered(channels, query: "ops").map(\.id), ["C-OPS"])
        XCTAssertEqual(SettingsChannelRoutingSelection.filtered(channels, query: "general").map(\.id), ["C-GENERAL"])
        XCTAssertEqual(SettingsChannelRoutingSelection.filtered(bots, query: "writer").map(\.id), ["writer"])
        XCTAssertEqual(SettingsChannelRoutingSelection.filtered(bots, query: "goat").map(\.id), ["goat"])
    }

    func testBO12UnknownConfiguredChannelSurvivesAListSave() {
        var draft = SettingsChannelScopeDraft(.init(isListed: true, channelIDs: ["C-VANISHED"]))

        XCTAssertTrue(draft.isReadyToSave(platform: .slack))
        XCTAssertEqual(draft.scope.channelIDs, ["C-VANISHED"])
        XCTAssertNil(draft.problem)
    }

    func testBO12UpdateRoutingSendsExistingBindingsAndLabelsBack() throws {
        let request = LiveGoatCoreClient.updateRoutingRequest(
            platform: .discord,
            connectionID: "discord-1",
            bindings: [
                .init(scopeID: "guild-1", botID: "goat", label: "Support"),
                .init(scopeID: "guild-2", botID: "writer", label: nil),
            ]
        )
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let bindings = try XCTUnwrap(object["botBindings"] as? [[String: Any]])

        XCTAssertEqual(bindings.count, 2)
        XCTAssertEqual(bindings[0]["scopeId"] as? String, "guild-1")
        XCTAssertEqual(bindings[0]["botId"] as? String, "goat")
        XCTAssertEqual(bindings[0]["label"] as? String, "Support")
        XCTAssertEqual(bindings[1]["scopeId"] as? String, "guild-2")
        XCTAssertEqual(bindings[1]["botId"] as? String, "writer")
        XCTAssertNil(bindings[1]["label"])
    }

    func testBO12FailedListStillAcceptsATypedChannelID() {
        let state = SettingsChannelRoutingLoadState.failed

        XCTAssertEqual(state, .failed)
        XCTAssertEqual(SettingsChannelRoutingSelection.typedID("  c-typed  ", platform: .slack), "C-TYPED")
        XCTAssertEqual(SettingsChannelRoutingSelection.typedID("  -100123  ", platform: .telegram), "-100123")
        XCTAssertNil(SettingsChannelRoutingSelection.typedID("   ", platform: .discord))
    }
}
