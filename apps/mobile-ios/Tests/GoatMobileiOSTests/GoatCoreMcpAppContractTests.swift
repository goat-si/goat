import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class GoatCoreMcpAppContractTests: XCTestCase {
    func testRefusalPreservesWireReason() {
        let error = GoatCoreError.mcpAppRefused(reason: "tool-not-callable")
        XCTAssertEqual(error, .mcpAppRefused(reason: "tool-not-callable"))
        XCTAssertEqual(error.errorDescription, "tool-not-callable")
    }

    func testAbsentAndNullContextRemainDistinct() {
        let absent = GoatMcpAppRequest.updateModelContext(conversationThreadID: "thread", content: nil, structuredContent: nil)
        let null = GoatMcpAppRequest.updateModelContext(conversationThreadID: "thread", content: Data("null".utf8), structuredContent: nil)
        XCTAssertNotEqual(absent, null)
    }
}
