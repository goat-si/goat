import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build26ConnectorsTests: XCTestCase {
    private func connector(allows: [SettingsConnectorBotReadOnlyAllow] = []) -> SettingsBotConnector {
        SettingsBotConnector(
            id: "mail",
            displayName: "Mail",
            enabled: true,
            onboardingState: "connected",
            health: "healthy",
            customInstructions: "Keep replies brief.",
            accounts: [SettingsConnectorAccount(id: "personal", label: "Personal", authKind: "oauth", isDefault: true)],
            connectorTools: [SettingsConnectorToolSummary(toolName: "list_messages", actionClass: "read_only")],
            toolTiers: [SettingsConnectorToolTier(toolName: "list_messages", tier: "always_allow", updatedAtMs: 1)],
            botReadOnlyAllows: allows,
            defaultWriteTier: "needs_approval"
        )
    }

    private func snapshot(_ connector: SettingsBotConnector) -> SettingsBotConnectorsSnapshot {
        .detailed(connectors: [connector], bots: [], grants: [], approvals: [], builtIns: [])
    }

    func testConnectorSnapshotParsesToolsTiersAccountsInstructionsAndReadOnlyAllows() throws {
        let parsed = LiveGoatCoreClient.parseConnectorSnapshot([
            "connectors": [[
                "id": "mail",
                "displayName": "Mail",
                "enabled": true,
                "onboardingState": "connected",
                "health": "healthy",
                "customInstructions": "Keep replies brief.",
                "accounts": [["id": "personal", "label": "Personal", "authKind": "oauth", "isDefault": true]],
            ]],
            "connectorTools": ["mail": [["toolName": "list_messages", "actionClass": "read_only"]]],
            "toolTiers": [["connectorId": "mail", "toolName": "list_messages", "tier": "future_tier", "updatedAtMs": 7]],
            "botReadOnlyAllows": [["botId": "helper", "connectorId": "mail", "accountId": "personal", "toolName": "list_messages"]],
            "defaultWriteTier": "future_default"
        ])

        let connector = try XCTUnwrap(parsed.first)
        XCTAssertEqual(connector.customInstructions, "Keep replies brief.")
        XCTAssertEqual(connector.accounts.first?.label, "Personal")
        XCTAssertEqual(connector.connectorTools.first?.actionClass, "read_only")
        XCTAssertEqual(connector.toolTiers.first?.tier, "future_tier")
        XCTAssertEqual(connector.botReadOnlyAllows.first?.botID, "helper")
        XCTAssertEqual(connector.defaultWriteTier, "future_default")
    }

    func testInstructionsChangedElsewhereAreNotReplacedUnseen() async {
        var stored = "Reply in Korean."
        var sent: [SettingsConnectorDetailAction] = []
        let model = SettingsBotConnectorsModel(
            load: { .available(connectors: [SettingsBotConnector(
                id: "mail", displayName: "Mail", enabled: true, onboardingState: "connected", health: "healthy", customInstructions: stored
            )]) },
            canOpen: { _ in false },
            onOpen: { _ in },
            performDetail: { action in
                sent.append(action)
                if case .updateConnector(_, let text?, _) = action { stored = text.trimmingCharacters(in: .whitespaces) }
            }
        )
        await model.refresh()
        stored = "Reply in German."
        let first = await model.saveInstructions("Be brief. ", connectorID: "mail", editedFrom: "Reply in Korean.")
        XCTAssertEqual(first, .changedElsewhere("Reply in German."))
        XCTAssertEqual(sent, [])
        XCTAssertEqual(model.error, SettingsConnectorL10n.instructionsChanged(GoatL10n.activeLocale))
        let second = await model.saveInstructions("Be brief. ", connectorID: "mail", editedFrom: "Reply in German.")
        XCTAssertEqual(second, .saved("Be brief."), "What the computer stored")
        XCTAssertEqual(sent, [.updateConnector(connectorID: "mail", customInstructions: "Be brief. ", accountAction: nil)])
    }

    func testCountsAreWrittenInEveryLanguage() {
        for language in GoatSupportedLocale.allCases {
            let text = SettingsConnectorL10n.toolSummary(Locale(identifier: language.rawValue), tools: 12, ask: 3)
            XCTAssertTrue(text.contains("12") && text.contains("3") && !text.contains("(tools)"), text)
        }
    }

    func testSuccessfulRevokeRemovesTheReadOnlyAllowRow() async throws {
        let allow = SettingsConnectorBotReadOnlyAllow(botID: "helper", connectorID: "mail", accountID: "personal", toolName: "list_messages")
        var current = snapshot(connector(allows: [allow]))
        var sent: [SettingsConnectorDetailAction] = []
        let model = SettingsBotConnectorsModel(
            load: { current },
            canOpen: { _ in false },
            onOpen: { _ in },
            performDetail: { action in
                sent.append(action)
                current = self.snapshot(self.connector())
            }
        )

        await model.refresh()
        let succeeded = await model.performDetail(.revokeBotReadOnlyAllow(allow))
        XCTAssertTrue(succeeded)
        guard case let .detailed(connectors, _, _, _, _) = model.snapshot else {
            return XCTFail("Expected connector details")
        }
        XCTAssertTrue(connectors.first?.botReadOnlyAllows.isEmpty == true)
        XCTAssertEqual(sent, [.revokeBotReadOnlyAllow(allow)])
    }

    func testFailedRevokeKeepsTheReadOnlyAllowRowAndSurfacesError() async throws {
        let allow = SettingsConnectorBotReadOnlyAllow(botID: "helper", connectorID: "mail", accountID: "personal", toolName: "list_messages")
        let model = SettingsBotConnectorsModel(
            load: { self.snapshot(self.connector(allows: [allow])) },
            canOpen: { _ in false },
            onOpen: { _ in },
            performDetail: { _ in throw GoatCoreError.rpcFailure(message: "The host refused the revoke.") }
        )

        await model.refresh()
        let succeeded = await model.performDetail(.revokeBotReadOnlyAllow(allow))
        XCTAssertFalse(succeeded)
        guard case let .detailed(connectors, _, _, _, _) = model.snapshot else {
            return XCTFail("Expected connector details")
        }
        XCTAssertEqual(connectors.first?.botReadOnlyAllows, [allow])
        XCTAssertEqual(model.error, "The host refused the revoke.")
    }

    func testConnectorMutationsUseHostWireNamesAndCallbackUrlOnly() {
        let allow = SettingsConnectorBotReadOnlyAllow(botID: "helper", connectorID: "mail", accountID: "personal", toolName: "list_messages")
        let cases: [(SettingsConnectorDetailAction, String, [String: Any])] = [
            (.revokeBotReadOnlyAllow(allow), "/api/connectors/bot-readonly-allows/revoke", ["botId": "helper", "connectorId": "mail", "accountId": "personal", "toolName": "list_messages"]),
            (.setToolTier(connectorID: "mail", toolName: "send_message", tier: "blocked"), "/api/connectors/tool-tiers", ["connectorId": "mail", "toolName": "send_message", "tier": "blocked"]),
            (.setDefaultWriteTier("auto_review"), "/api/connectors/default-write-tier", ["tier": "auto_review"]),
            (.updateConnector(connectorID: "mail", customInstructions: "Keep replies brief.", accountAction: .setDefault(accountID: "personal")), "/api/connectors/update", ["connectorId": "mail", "customInstructions": "Keep replies brief.", "accountAction": ["action": "set_default", "accountId": "personal"]]),
            (.completeOAuthCallback(callbackURL: "https://computer.example/callback?state=s&code=c"), "/api/connectors/oauth/complete", ["callbackUrl": "https://computer.example/callback?state=s&code=c"]),
        ]

        for (action, path, expected) in cases {
            let request = LiveGoatCoreClient.connectorDetailRequest(action)
            XCTAssertEqual(request.path, path)
            XCTAssertEqual(request.body as NSDictionary, expected as NSDictionary)
        }
        let callback = LiveGoatCoreClient.connectorDetailRequest(.completeOAuthCallback(callbackURL: "https://computer.example/callback?state=s&code=c"))
        XCTAssertNil(callback.body["state"])
        XCTAssertNil(callback.body["code"])
    }

    func testPastedCallbackRequiresStateAndCodeOrProviderErrorWithoutReturningCredentials() {
        XCTAssertNil(SettingsConnectorOAuthReturn.pastedCallbackURL("https://computer.example/callback?code=secret"))
        let accepted = SettingsConnectorOAuthReturn.pastedCallbackURL("https://computer.example/callback?state=opaque&error=access_denied")
        XCTAssertEqual(accepted?.url, "https://computer.example/callback?state=opaque&error=access_denied")
        XCTAssertTrue(accepted?.hasProviderError == true)
        XCTAssertFalse(accepted?.description.contains("opaque") == true)
    }
}
