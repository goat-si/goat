import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build26BotToolsTests: XCTestCase {
    func testBO03CapabilitiesAreScopedAndResetWithConnection() {
        let broker = LiveBotWorkBroker()
        broker.handleHostStatus(["botTools": true, "botSkillsDenylist": true, "botCacheKeepwarm": true], environmentID: "one")
        XCTAssertTrue(broker.keepsBotTools(environmentID: "one"))
        XCTAssertTrue(broker.keepsSkillDenylist(environmentID: "one"))
        XCTAssertTrue(broker.keepsCacheWarm(environmentID: "one"))
        XCTAssertFalse(broker.keepsBotTools(environmentID: "two"))
        broker.clearEnvironment("one")
        XCTAssertFalse(broker.keepsBotTools(environmentID: "one"))
        XCTAssertFalse(broker.keepsSkillDenylist(environmentID: "one"))
        XCTAssertFalse(broker.keepsCacheWarm(environmentID: "one"))
    }
    func testD2NEW14ParsesSkillExceptionsAndRejectsUnknownShapes() {
        XCTAssertEqual(LiveGoatCoreClient.parseToolSelection(["except": ["review", "deploy"]]), .except(["review", "deploy"]))
        XCTAssertEqual(LiveGoatCoreClient.parseToolSelection(["except": ["review"], "future": true]), .unknown)
        let mixed: [Any] = ["review", 42]
        XCTAssertEqual(LiveGoatCoreClient.parseToolSelection(mixed), .unknown)
        XCTAssertEqual(LiveGoatCoreClient.parseToolSelection("future"), .unknown)
        XCTAssertEqual(LiveGoatCoreClient.parseToolSelection(["review"]), .names(["review"]))
        XCTAssertEqual(LiveGoatCoreClient.parseToolSelection(["except": ["server"]], allowExcept: false), .unknown)
        XCTAssertEqual(LiveGoatCoreClient.parseToolSelection(nil), .unknown)
    }

    func testD2NEW14ProfileKeepsExceptionAndMalformedToolsUnknown() throws {
        let profile = try XCTUnwrap(LiveGoatCoreClient.parseSettingsBotProfile([
            "botId": "goat", "tools": ["mcpServers": "all", "skills": ["except": ["review"]]]
        ]))
        XCTAssertEqual(profile.tools?.mcpServers, .all)
        XCTAssertEqual(profile.tools?.skills, .except(["review"]))
        let future = try XCTUnwrap(LiveGoatCoreClient.parseSettingsBotProfile(["botId": "goat", "tools": "future"]))
        XCTAssertEqual(future.tools?.skills, .unknown)
        let extra = try XCTUnwrap(LiveGoatCoreClient.parseSettingsBotProfile([
            "botId": "goat", "tools": ["mcpServers": "all", "skills": "all", "future": true]
        ]))
        XCTAssertEqual(extra.tools?.skills, .unknown)
        XCTAssertEqual(extra.tools?.mcpServers, .unknown)
    }
}
