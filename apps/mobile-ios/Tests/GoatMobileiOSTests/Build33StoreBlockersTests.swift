import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// App Store blockers of AUDIT-PreLaunch-1 and the pairing findings of AUDIT-PreLaunch-4, as the person meets them.
@MainActor
final class Build33StoreBlockersTests: XCTestCase {
    private let en = Locale(identifier: "en")

    private static func sources() throws -> [(name: String, text: String)] {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
        let files = try XCTUnwrap(FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil))
        return try files.compactMap { $0 as? URL }.filter { $0.pathExtension == "swift" }.map {
            ($0.lastPathComponent, try String(contentsOf: $0, encoding: .utf8))
        }
    }

    // MARK: 3.1.1, 3.1.3 and 2.2

    func testNoScreenSendsPeopleElsewhereToPayOrCallsItselfABeta() throws {
        let banned = [
            "Manage billing details", "plan upgrades", "Subscription & billing", "Subscription status", "결제 수단", "구독 및 결제",
            "Manage usage", "chatgpt.com/codex/settings", "Open ChatGPT with", "en: \"Beta", "ko: \"베타",
        ]
        let sources = try Self.sources()
        XCTAssertGreaterThan(sources.count, 500)
        for (name, text) in sources {
            for words in banned where text.contains(words) { XCTFail("\(name) still says \(words)") }
        }
    }

    // MARK: 1.2

    func testEveryAIReplyCanBeReportedAndNobodyReportsTheirOwnWords() {
        let reply = GoatBotMessageActionsResolver.actionsForBotMessage(text: "Hello", isStreaming: false, canQuote: true)
        XCTAssertEqual(reply.last?.rawValue, "report")
        XCTAssertFalse(GoatBotMessageActionsResolver.actionsForBotMessage(text: "Hel", isStreaming: true, canQuote: true).contains { $0.rawValue == "report" })
        func thread(_ role: ThreadMessageRole) -> [String] {
            ThreadMessageContextMenuSpec.actions(role: role, text: "Hello", hasFork: true, canRead: true).map(\.rawValue)
        }
        XCTAssertEqual(thread(.assistant).last, "report")
        XCTAssertFalse(thread(.user).contains("report"))
        XCTAssertFalse(thread(.system).contains("report"))
    }

    // MARK: 2.1(a)

    func testClosedGoogleAppsAreNotListedUnlessThereIsSomethingToDisconnect() {
        typealias F = ConnectAppsFixtures
        let google = ["gmail", "google-calendar", "google-drive", "google-docs", "google-sheets", "google-slides"]
        let catalog = SettingsConnectorCatalog(entries: F.entries, phoneCanInstall: true)
        func shown(_ connectors: [SettingsBotConnector]) -> [String] {
            ConnectAppsProjection.make(ConnectAppsInput(connectors: connectors, catalog: catalog)).apps.map(\.brandID).filter(google.contains)
        }
        XCTAssertEqual(shown([]), [])
        XCTAssertEqual(shown(google.map { F.connector($0, state: "needs_auth", health: "needs_auth") }), [])
        XCTAssertEqual(shown([F.connector("gmail", accounts: [F.account()])]), ["gmail"])
        XCTAssertEqual(shown([F.connector("google-drive", accounts: [F.account(needsSignIn: true)])]), ["google-drive"])
        XCTAssertFalse(ConnectAppsGoogle.googleDisconnectPurgeConfirmationUIImplemented, "The gate itself stays closed")
    }

    // MARK: Adding a computer never replaces one

    func testPairingWithoutAnIntentAddsAComputer() {
        XCTAssertEqual(ConnectHubIntent.resolve(requested: nil, routeFor: nil, savedEnvironmentCount: 0), .hub)
        XCTAssertEqual(ConnectHubIntent.resolve(requested: nil, routeFor: nil, savedEnvironmentCount: 1), .addServer)
        XCTAssertEqual(ConnectHubIntent.resolve(requested: .addRoute, routeFor: nil, savedEnvironmentCount: 2), .addServer)
        XCTAssertEqual(ConnectHubIntent.resolve(requested: .changeHub, routeFor: nil, savedEnvironmentCount: 1), .changeHub, "Only when asked for")
        XCTAssertEqual(ConnectHubIntent.resolve(requested: nil, routeFor: "env", savedEnvironmentCount: 1), .addRoute)
    }

    func testPlusOnTheEnvironmentsSheetAsksToAddAComputer() async throws {
        for (client, intent) in [(PreviewGoatCoreClient() as any GoatCoreClientProtocol, "add-server"), (UnconfiguredGoatCoreClient(), nil as String?)] {
            let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
            let workspace = WorkspaceViewModel(client: client, identity: .preview, navigator: navigator)
            GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
            await workspace.refresh()
            GoatAppDestinations.connectionsModel(workspace: workspace).add()
            let opened = try XCTUnwrap(navigator.presentations.last?.root)
            XCTAssertEqual(opened.name, .connectionsNew)
            XCTAssertEqual(opened.pairingParams?.values["intent"], intent)
        }
    }
}
