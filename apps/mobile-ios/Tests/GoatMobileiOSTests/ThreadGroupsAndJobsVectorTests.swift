import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The core's own vectors (crates/goat2-client-ffi/tests/fixtures/thread-groups-and-jobs.json). They hold the stand-in of
/// `swift test` to the same rules as the library.
final class ThreadGroupsAndJobsVectorTests: XCTestCase {
    private typealias Object = [String: Any]

    private func vectors(_ name: String) throws -> Any {
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { root.deleteLastPathComponent() }
        let data = try Data(contentsOf: root.appendingPathComponent("crates/goat2-client-ffi/tests/fixtures/thread-groups-and-jobs.json"))
        return try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? Object)?[name])
    }

    private func list(_ name: String) throws -> [Object] { try XCTUnwrap(vectors(name) as? [Object]) }
    private func json(_ value: Any) throws -> String {
        String(decoding: try JSONSerialization.data(withJSONObject: value, options: .fragmentsAllowed), as: UTF8.self)
    }
    private func text(_ value: Any?) -> String? { value as? String }
    private func flag(_ value: Any?) -> Bool { value as? Bool == true }

    private func assertJSON(_ text: String?, equals expected: Any?, _ note: String = "", line: UInt = #line) throws {
        let actual = try text.map { try JSONSerialization.jsonObject(with: Data($0.utf8)) as? NSDictionary } ?? nil
        XCTAssertEqual(actual, expected as? NSDictionary, note, line: line)
    }

    func testRequestsHoldOnlyWhatTheHostAnnounced() throws {
        for item in try list("initialPages") {
            try assertJSON(initialCardsPageJson(capabilities: item["capabilities"] as? [String] ?? []), equals: item["page"])
        }
        for item in try list("groupPages") {
            let filter: FfiGroupPageFilter = switch text(item["filter"]) {
            case "active": .active
            case "completed": .completed
            default: .all
            }
            let page = groupPageJson(
                groupKey: try XCTUnwrap(text(item["groupKey"])), nodeId: text(item["nodeId"]), filter: filter, before: text(item["before"])
            )
            try assertJSON(page, equals: item["page"])
        }
    }

    func testGroupCountsFollowTheHostsFrames() throws {
        let held = ThreadGroupsHandle()
        for step in try XCTUnwrap((vectors("groups") as? Object)?["steps"] as? [Object]) {
            if let frame = step["apply"] {
                XCTAssertEqual(held.applyFrameJson(frameJson: try json(frame)), flag(step["taken"]))
            } else if let read = step["markRead"] as? Object {
                let key = try XCTUnwrap(text(read["groupKey"]))
                let params = held.threadGroups(nodeId: nil).first { $0.groupKey == key }
                    .map { markGroupReadParamsJson(shown: $0, machineName: text(read["machineName"])) }
                try assertJSON(params, equals: step["params"])
            }
            if let totals = step["totals"] as? [String: Int] {
                let now = Dictionary(uniqueKeysWithValues: held.threadGroups(nodeId: nil).map { ($0.groupKey, Int($0.counts.total)) })
                XCTAssertEqual(now, totals)
            }
        }
    }

    private func threads(_ value: Any?) throws -> [FfiSheetThread] {
        try XCTUnwrap(value as? [Object]).map { item in
            FfiSheetThread(
                machineId: try XCTUnwrap(text(item["machineId"])), threadId: try XCTUnwrap(text(item["threadId"])),
                running: flag(item["running"]), needsYou: flag(item["needsYou"]), unread: flag(item["unread"]),
                archived: flag(item["archived"]), updatedAtMs: Int64(try XCTUnwrap(item["updatedAtMs"] as? Int)),
                cardSeq: UInt64(try XCTUnwrap(item["cardSeq"] as? Int))
            )
        }
    }

    func testAnUnreadableJobAnswerIsAFailureThatCanBeRetried() throws {
        let sheet = JobSheetHandle(jobId: "a")
        let first = try XCTUnwrap(sheet.beginRefresh())
        XCTAssertFalse(sheet.finishLoadJson(token: first.token, detailJson: "{}"))
        XCTAssertTrue(sheet.view().loadFailed)
        XCTAssertFalse(sheet.view().isLoading)
        XCTAssertNotNil(sheet.beginRefresh())
    }

    // MARK: What the library reads and refuses

    /// A stand-in that takes more than the library hides a frame that the app would drop.
    func testAFrameNeedsExactlyTheFieldsThePhoneUses() throws {
        let row: Object = ["groupKey": "g", "kind": "thread", "ownerThreadId": "t", "total": 2, "running": 1, "needsYou": 0, "unread": 0, "latestSeq": 3]
        let groups = ThreadGroupsHandle()
        XCTAssertTrue(groups.applyFrameJson(frameJson: try json(["epoch": "e", "seq": 1, "reset": true, "rows": [row]] as Object)))
        XCTAssertFalse(groups.applyFrameJson(frameJson: try json(["epoch": "e", "seq": 2, "rows": [row.filter { $0.key != "latestSeq" }]] as Object)))

        let jobs = ExternalJobsHandle()
        jobs.setSupported(supported: true)
        let frame: Object = ["active": [Object](), "activeTotal": 0, "pastTotal": 1, "archivedTotal": 0, "changedJobIds": [String]()]
        XCTAssertEqual(jobs.applyFrameJson(frameJson: try json(frame)), [])
        for name in frame.keys {
            XCTAssertNil(jobs.applyFrameJson(frameJson: try json(frame.filter { $0.key != name })), name)
        }
        XCTAssertEqual(jobs.pastTotal(), 1)
    }

    func testAJobAnswerNeedsExactlyTheFieldsThePhoneUses() throws {
        let job: Object = [
            "jobId": "a", "title": "Job", "originClient": ["label": "Client", "kind": "other"], "updatedAt": "2026-12-24T08:00:00Z",
            "totalThreads": 1, "runningThreads": 0, "needsYouThreads": 0, "failedThreads": 1, "unreadThreads": 1,
        ]
        let pull: Object = ["threadId": "t", "pullRequest": ["number": 7, "url": "https://example.com/7", "state": "open", "title": "Fix"] as Object]
        let artifact: Object = ["artifactId": "n", "title": "Notes", "kind": "markdown"]
        let detail: Object = [
            "job": job, "activeThreads": [Object](), "completedThreads": [["id": "t"]], "pullRequests": [pull], "artifacts": [artifact],
        ]
        func isTaken(_ detail: Object) throws -> Bool {
            let sheet = JobSheetHandle(jobId: "a")
            return sheet.finishLoadJson(token: try XCTUnwrap(sheet.beginRefresh()).token, detailJson: try json(detail))
        }
        XCTAssertTrue(try isTaken(detail))
        for name in detail.keys { XCTAssertFalse(try isTaken(detail.filter { $0.key != name }), name) }
        for name in job.keys { XCTAssertFalse(try isTaken(detail.merging(["job": job.filter { $0.key != name }]) { $1 }), name) }
        for name in pull.keys { XCTAssertFalse(try isTaken(detail.merging(["pullRequests": [pull.filter { $0.key != name }]]) { $1 }), name) }
        for name in artifact.keys { XCTAssertFalse(try isTaken(detail.merging(["artifacts": [artifact.filter { $0.key != name }]]) { $1 }), name) }

        try assertJSON(pastJobsParamsJson(cursor: nil), equals: ["state": "past", "limit": 25])
        try assertJSON(pastJobsParamsJson(cursor: "c"), equals: ["state": "past", "limit": 25, "cursor": "c"])
        let list: Object = ["jobs": [job], "total": 26, "nextCursor": "c"]
        let page = try XCTUnwrap(parseJobListJson(listJson: try json(list)))
        XCTAssertEqual(page.jobs.map(\.status), [.failed])
        XCTAssertEqual(page.total, 26)
        XCTAssertEqual(page.nextCursor, "c")
        XCTAssertNil(try XCTUnwrap(parseJobListJson(listJson: try json(["jobs": [job], "total": 1] as Object))).nextCursor)
        for name in ["jobs", "total"] { XCTAssertNil(parseJobListJson(listJson: try json(list.filter { $0.key != name })), name) }
    }

    /// A field that may be missing may still not be null.
    func testAFieldThatMayBeMissingIsNotNull() throws {
        let groups = ThreadGroupsHandle()
        for name in ["reset", "stale"] {
            let frame: Object = ["epoch": "e", "seq": 1, "reset": true, "rows": [Object]()]
            XCTAssertFalse(groups.applyFrameJson(frameJson: try json(frame.merging([name: NSNull()]) { $1 })), name)
        }
        let job: Object = [
            "jobId": "a", "title": "Job", "originClient": ["label": "Client", "kind": "other"], "updatedAt": "2026-12-24T08:00:00Z",
            "totalThreads": 1, "runningThreads": 0, "needsYouThreads": 0, "failedThreads": 0, "unreadThreads": 0, "unavailableThreads": NSNull(),
        ]
        XCTAssertNil(parseJobListJson(listJson: try json(["jobs": [job], "total": 1] as Object)))
        XCTAssertNotNil(parseJobListJson(listJson: try json(["jobs": [job.filter { $0.key != "unavailableThreads" }], "total": 1] as Object)))
    }

    /// The sheet of a coordinator closes and then takes nothing more.
    func testAClosedSheetTakesNoMoreAnswers() throws {
        let group = GroupSheetHandle(), job = JobSheetHandle(jobId: "a")
        let page = try XCTUnwrap(group.beginLoad()), load = try XCTUnwrap(job.beginRefresh())
        group.dismiss()
        job.dismiss()
        XCTAssertFalse(group.finishLoad(token: page.token, threads: [], nextCursor: nil, remaining: 0))
        XCTAssertFalse(group.failLoad(token: page.token))
        XCTAssertFalse(job.failLoad(token: load.token))
        XCTAssertNil(group.beginLoad())
        XCTAssertNil(job.beginRefresh())
        XCTAssertFalse(group.view(filter: .all).hasMore)
    }
}
