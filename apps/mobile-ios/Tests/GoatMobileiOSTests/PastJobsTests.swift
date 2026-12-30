import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The jobs that ended, and reading a whole job.
@MainActor
final class PastJobsTests: XCTestCase {
    private typealias Host = LaunchedHost

    private func ids(_ model: PastJobsModel) -> [String] { model.jobs.map(\.job.jobId) }

    // MARK: Reading a job

    func testTheHostIsAskedForPastJobsAndToReadAJob() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "cards_changed", "cards": [Host.card("d1", unread: true)]])
        let answer = LiveGoatCoreClientProjections.encodeJSON(["externalJobList": ["jobs": [Host.job("a", running: 0)], "total": 1]])
        host.fake.rpcStructuredResponder = { method, _ in (true, method == "external_job_list" ? answer : "{}", nil, nil) }
        let model = PastJobsModel(hosts: [PastJobsCount(environmentID: Host.env, count: 1)], client: host.client)
        await model.loadMore()
        XCTAssertEqual(ids(model), ["a"])
        let seen = host.client.launchedThreads(cards: [LiveGoatCoreClientProjections.encodeJSON(Host.card("d1", unread: true))], environmentID: Host.env)
        let failed = try await host.client.markExternalJobRead(environmentID: Host.env, jobID: "a", seen: seen.compactMap(\.read))
        XCTAssertEqual(failed, [])
        let calls = host.fake.recordedRPCs.filter { $0.method.hasPrefix("external_job") }
        XCTAssertEqual(calls.map(\.method), ["external_job_list", "external_job_mark_read"])
        let params = calls.map { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) as NSDictionary? }
        XCTAssertEqual(params, [["state": "past", "limit": 25] as NSDictionary, ["jobId": "a"] as NSDictionary])
        XCTAssertEqual(host.client.frames.liveThreads().map(\.unreadCount), [0])
    }
}
