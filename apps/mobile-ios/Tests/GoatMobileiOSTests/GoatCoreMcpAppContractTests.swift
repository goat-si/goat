import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class GoatCoreMcpAppContractTests: XCTestCase {
    /// The reason stays the wire value; the text is RN's user-facing message (`packages/contracts/src/mcpApps.ts:78-93`,
    /// independent review P3-3).
    func testRefusalPreservesWireReasonAndReadsLikeRN() {
        let error = GoatCoreError.mcpAppRefused(reason: "tool-not-callable")
        XCTAssertEqual(error, .mcpAppRefused(reason: "tool-not-callable"))
        XCTAssertEqual(error.errorDescription, "This app cannot call that tool.")
        XCTAssertEqual(GoatCoreError.mcpAppRefused(reason: "session-stopped").errorDescription,
                       "The app's thread is not running. Send a message in the thread that created it to use the app again.")
        XCTAssertEqual(GoatCoreError.mcpAppRefused(reason: "something-new").errorDescription, "The app's MCP server request failed.")
    }

    func testAbsentAndNullContextRemainDistinct() {
        let absent = GoatMcpAppRequest.updateModelContext(conversationThreadID: "thread", content: nil, structuredContent: nil)
        let null = GoatMcpAppRequest.updateModelContext(conversationThreadID: "thread", content: Data("null".utf8), structuredContent: nil)
        XCTAssertNotEqual(absent, null)
    }
}
