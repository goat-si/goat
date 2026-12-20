import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// A client that provides the bot list; every other bot call keeps the failing default.
extension TestGoatCoreClient: GoatBotClientCalls {
    func goatBotList() async throws -> [GoatBotFullBot] { GoatBotFullFixtures.bots }
}

/// Review fix: the shipping GOAT Bot service forwards to the client's bot calls and fails closed only for the calls
/// the client does not provide.
@MainActor
final class GoatBotClientServiceTests: XCTestCase {
    func testShippingServiceForwardsToClientBotCalls() async throws {
        let service = ClientGoatBotFullService(client: TestGoatCoreClient())
        let bots = try await service.listBots()
        XCTAssertEqual(bots.map(\.id), GoatBotFullFixtures.bots.map(\.id))
        do {
            _ = try await service.loadHome(botID: bots.first?.id ?? "")
            XCTFail("A call the client does not provide must fail closed")
        } catch {
            XCTAssertEqual(error as? GoatCoreError, .coreBindingNotAttached(operation: "loadHome"))
        }
    }

    func testClientWithoutBotCallsFailsClosed() async {
        let service = ClientGoatBotFullService(client: UnconfiguredGoatCoreClient())
        do {
            _ = try await service.listBots()
            XCTFail("No bot calls: must fail closed")
        } catch {
            XCTAssertEqual(error as? GoatCoreError, .coreBindingNotAttached(operation: "listBots"))
        }
    }

    /// The empty machine pill leads only to Add Environment, so it is hidden while that screen is unregistered.
    func testEmptyMachinePillIsHiddenNotDisabled() throws {
        let file = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/Tab/BotsTabView.swift")
        let source = try String(contentsOf: file, encoding: .utf8)
        XCTAssertTrue(source.contains("if machines.isEmpty && !routes.addEnvironmentAvailable() {\n                Spacer(minLength: 0)\n            } else {"))
        XCTAssertFalse(source.contains(".disabled(machines.isEmpty"))
    }
}
