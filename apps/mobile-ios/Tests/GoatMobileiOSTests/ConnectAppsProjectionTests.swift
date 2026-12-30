import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Connect Apps: what each answer of the computer becomes on screen.
final class ConnectAppsProjectionTests: XCTestCase {
    private typealias F = ConnectAppsFixtures

    private func app(_ connector: SettingsBotConnector, _ activity: ConnectAppsActivity? = nil, approvals: [SettingsConnectorApproval] = []) throws -> ConnectApp {
        let projection = ConnectAppsProjection.make(ConnectAppsInput(
            connectors: [connector], builtIns: F.builtIns(), catalog: F.catalog(), approvals: approvals,
            activity: activity.map { [connector.id: $0] } ?? [:]
        ))
        return try XCTUnwrap(projection.apps.first { $0.connector?.id == connector.id })
    }

    func testAnUnknownAnswerIsNeverCalledConnected() throws {
        XCTAssertEqual(try app(F.connector("notion", health: "new_health")).state, .notConnected)
        XCTAssertEqual(try app(F.connector("notion", state: "new_state")).state, .notConnected)
    }
}

final class ConnectAppsCatalogParsingTests: XCTestCase {
    func testTheCatalogOfAPresentComputerIsRead() throws {
        let catalog = LiveGoatCoreClient.parseConnectorCatalog(["catalog": [
            ["id": "notion", "displayName": "Notion", "category": "official_remote_mcp", "tier": "tier1_mcp", "availability": "ready",
             "authMode": "oauth_dcr", "description": "Search Notion.", "oauthSupported": true, "macosOnly": false],
            ["id": "slack", "displayName": "Slack", "availability": "ready", "authMode": "first_party_channel", "channelPlatform": "slack"],
            ["id": "apple-apps", "displayName": "Apple Apps (macOS)", "availability": "ready", "authMode": "local_stdio", "macosOnly": true],
            ["displayName": "No id"],
        ]])
        XCTAssertEqual(catalog.entries.map(\.id), ["notion", "slack", "apple-apps"])
        let notion = try XCTUnwrap(catalog.entries.first)
        XCTAssertTrue(notion.oauthSupported)
        XCTAssertEqual(notion.summary, "Search Notion.")
        XCTAssertNil(notion.topic)
        XCTAssertFalse(notion.featured)
        XCTAssertEqual(catalog.entries[1].channelPlatform, "slack")
        XCTAssertTrue(catalog.entries[2].macOSOnly)
        XCTAssertFalse(catalog.phoneCanInstall, "a computer that does not say so does not allow it")
        XCTAssertEqual(catalog.recommendedIDs, [])
    }

    func testNewerFieldsAreRead() {
        let catalog = LiveGoatCoreClient.parseConnectorCatalog([
            "catalog": [["id": "notion", "displayName": "Notion", "availability": "ready", "authMode": "oauth_dcr", "topic": "productivity", "featured": true]],
            "recommendedIds": ["notion", 4, ""], "phoneCanInstallCatalog": true,
        ])
        XCTAssertEqual(catalog.entries.first?.topic, "productivity")
        XCTAssertEqual(catalog.entries.first?.featured, true)
        XCTAssertEqual(catalog.recommendedIDs, ["notion"])
        XCTAssertTrue(catalog.phoneCanInstall)
    }

    func testAWrongShapeIsNoCatalog() {
        XCTAssertEqual(LiveGoatCoreClient.parseConnectorCatalog([:]), .empty)
        XCTAssertEqual(LiveGoatCoreClient.parseConnectorCatalog(["catalog": "none", "recommendedIds": 3, "phoneCanInstallCatalog": "yes"]), .empty)
    }

    func testTheAccountAddressIsRead() throws {
        let parsed = LiveGoatCoreClient.parseConnectorSnapshot(["connectors": [["id": "gmail", "accounts": [
            ["id": "default", "label": "default", "displayEmail": "minji@example.com"], ["id": "b", "label": "b", "email": "b@example.com"], ["id": "c"],
        ]]]])
        XCTAssertEqual(try XCTUnwrap(parsed.first).accounts.map(\.email), ["minji@example.com", "b@example.com", nil])
    }
}
