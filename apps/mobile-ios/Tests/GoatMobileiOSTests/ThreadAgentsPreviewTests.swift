import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class ThreadAgentsPreviewTests: XCTestCase {
    func testPreviewTargetsExistInTheirEnvironments() async throws {
        let client = PreviewGoatCoreClient()
        let records = PreviewGoatCoreFixtures.sampleThreadRecords
        for try await roster in client.subscribeThreadAgents(environmentID: "mac-studio", threadID: "thr-ios-scaffold") {
            let targets = roster.agents.compactMap {
                resolveAgentOpenTarget($0, environmentID: "mac-studio", resolveHost: { roster.hostEnvironments[$0] })
            }
            XCTAssertFalse(targets.isEmpty)
            for target in targets {
                XCTAssertTrue(records.contains { $0.environmentID == target.environmentID && $0.threadID == target.threadID },
                    "Preview target must name an existing thread on its machine")
            }
            return
        }
        XCTFail("Preview roster did not arrive")
    }
}
