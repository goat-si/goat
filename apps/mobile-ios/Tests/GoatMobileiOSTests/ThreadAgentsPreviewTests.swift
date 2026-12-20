import XCTest
@testable import GoatMobileiOSCore

/// The demo's Agents sheet: each agent opens its own child thread, and a background Stop leaves the agents list in
/// agreement with the background work (keeper walk of #6719, items 3 and 4).
@MainActor
final class ThreadAgentsPreviewTests: XCTestCase {
    private func firstRoster(_ client: PreviewGoatCoreClient, _ environmentID: String, _ threadID: String) async throws -> ThreadAgentRoster? {
        for try await roster in client.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) { return roster }
        return nil
    }

    func testEachAgentOpensItsOwnChildThreadWithItsOwnFeed() async throws {
        let client = PreviewGoatCoreClient()
        let first = try await firstRoster(client, "cc-linux-01", "thr-ci-nightly")
        let roster = try XCTUnwrap(first)
        let targets = roster.agents.compactMap { agent in
            resolveAgentOpenTarget(agent, environmentID: "cc-linux-01", resolveHost: { roster.hostEnvironments[$0] }).map { (agent, $0) }
        }
        XCTAssertGreaterThanOrEqual(targets.count, 3, "every non-workflow agent opens a thread")
        for (agent, target) in targets {
            XCTAssertNotEqual(target.threadID, "thr-ci-nightly")
            let detail = try await client.loadThreadDetail(threadID: target.threadID, machineID: target.environmentID)
            XCTAssertEqual(detail.summary.title, agent.title, "the child is the agent's own thread")
            XCTAssertFalse(detail.messages.isEmpty, "the child shows the agent's prompt and progress")
            let childRoster = try await firstRoster(client, target.environmentID, target.threadID)
            XCTAssertEqual(childRoster?.agents.isEmpty, true, "a child thread has no agents of its own")
        }
    }

    func testABackgroundStopStopsTheWorkingAgentsInTheOpenList() async throws {
        let client = PreviewGoatCoreClient()
        let seen = RosterLog()
        let listener = Task { @MainActor in
            for try await roster in client.subscribeThreadAgents(environmentID: "cc-linux-01", threadID: "thr-ci-nightly") {
                seen.working.append(roster.agents.filter { $0.status.isActive }.count)
            }
        }
        defer { listener.cancel() }
        try await waitUntil { (seen.working.first ?? 0) > 0 }
        try await client.interruptThreadTurn(environmentID: "cc-linux-01", threadID: "thr-ci-nightly")
        try await waitUntil { seen.working.last == 0 }
        XCTAssertEqual(seen.working.last, 0, "no agent reads Working after the stop")
    }

    private func waitUntil(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        // discipline-allow: test-fixed-sleep bounded poll of a condition (at most 2 s), no read after a fixed sleep
        for _ in 0..<200 where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition(), "condition not met within 2 s", file: file, line: line)
    }
}

@MainActor private final class RosterLog { var working: [Int] = [] }
