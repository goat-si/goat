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

    func testSummaryLinesHaveTheCoresParts() throws {
        for item in try list("summaries") {
            let counts = try XCTUnwrap(item["counts"] as? [String: Int])
            func count(_ name: String) -> UInt64 { UInt64(counts[name] ?? 0) }
            let parts = groupSummaryParts(isJob: flag(item["isJob"]), counts: FfiGroupCounts(
                total: count("total"), running: count("running"), needsYou: count("needsYou"), unread: count("unread")
            )).map { part -> String in
                switch part {
                case .threads(let count): "threads \(count)"
                case .needsYou(let count): "needsYou \(count)"
                case .running(let count): "running \(count)"
                case .unread(let count): "unread \(count)"
                case .job: "job"
                }
            }
            XCTAssertEqual(parts, item["parts"] as? [String])
        }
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

    func testAGroupIsReadOnlyUpToTheCountsThatWereDrawn() throws {
        let held = ThreadGroupsHandle()
        func frame(_ seq: Int, latest: Int) throws -> String {
            let row: Object = ["groupKey": "g", "kind": "thread", "ownerThreadId": "t", "total": 2, "running": 0, "needsYou": 0, "unread": 1, "latestSeq": latest]
            return try json(["nodeId": "n", "epoch": "e", "seq": seq, "reset": seq == 1, "rows": [row]] as Object)
        }
        XCTAssertTrue(held.applyFrameJson(frameJson: try frame(1, latest: 7)))
        let drawn = try XCTUnwrap(held.threadGroups(nodeId: "n").first)
        XCTAssertTrue(held.applyFrameJson(frameJson: try frame(2, latest: 900)))
        XCTAssertEqual(held.threadGroups(nodeId: "n").first?.latestSeq, 900)
        try assertJSON(markGroupReadParamsJson(shown: drawn, machineName: "N"), equals: [
            "groupKey": "g", "untilSeq": 7, "epoch": "e", "machine": ["nodeId": "n", "name": "N"],
        ] as Object)
        try assertJSON(markGroupReadParamsJson(shown: drawn, machineName: nil), equals: [
            "groupKey": "g", "untilSeq": 7, "epoch": "e", "machine": ["nodeId": "n", "name": "n"],
        ] as Object)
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

    func testAThreadSheetOrdersFiltersAndPagesLikeTheCore() throws {
        for item in try list("groupSheets") {
            let sheet = GroupSheetHandle()
            var token: UInt64 = 0
            for step in try XCTUnwrap(item["steps"] as? [Object]) {
                let at = "\(item["name"] ?? "") \(step)"
                if let new = step["upsert"] {
                    sheet.upsert(threads: try threads(new))
                } else if let id = text(step["remove"]) {
                    sheet.remove(key: FfiSheetThreadKey(machineId: "m", threadId: id))
                } else if let begins = step["begin"] {
                    let load = sheet.beginLoad()
                    XCTAssertEqual(load != nil, flag(begins), at)
                    if let load {
                        XCTAssertEqual(load.cursor, text(step["cursor"]), at)
                        token = load.token
                    }
                } else if let page = step["finish"] {
                    let taken = sheet.finishLoad(
                        token: token, threads: try threads(page), nextCursor: text(step["nextCursor"]),
                        remaining: UInt32(try XCTUnwrap(step["remaining"] as? Int))
                    )
                    XCTAssertEqual(taken, flag(step["taken"]), at)
                } else if step["fail"] != nil {
                    XCTAssertTrue(sheet.failLoad(token: token), at)
                } else if step["close"] != nil {
                    sheet.dismiss()
                } else {
                    let filter: FfiGroupFilter = switch text(step["view"]) {
                    case "running": .running
                    case "unread": .unread
                    default: .all
                    }
                    let view = sheet.view(filter: filter)
                    XCTAssertEqual(view.threads.map(\.threadId), step["threads"] as? [String], at)
                    if step["hasMore"] != nil {
                        XCTAssertEqual(view.hasMore, flag(step["hasMore"]), at)
                        XCTAssertEqual(view.loadFailed, flag(step["loadFailed"]), at)
                    }
                }
            }
        }
    }

    func testJobsAreShownOnlyForAHostThatHasThem() throws {
        for item in try list("jobs") {
            let held = ExternalJobsHandle()
            held.setSupported(supported: flag(item["supported"]))
            XCTAssertEqual(held.applyFrameJson(frameJson: try json(try XCTUnwrap(item["frame"]))), item["changed"] as? [String])
            XCTAssertEqual(held.active().map(\.jobId), item["active"] as? [String])
            if let statuses = item["statuses"] as? [String] {
                XCTAssertEqual(held.active().map { "\($0.status)" }, statuses)
            }
            for ask in try XCTUnwrap(item["places"] as? [Object]) {
                let place = held.place(jobId: text(ask["jobId"]), quiet: flag(ask["quiet"]), pinned: flag(ask["pinned"]))
                XCTAssertEqual("\(place)", text(ask["place"]), "\(ask)")
            }
        }
    }

    func testAJobSheetKeepsItsSectionsAndPagesLikeTheCore() throws {
        for item in try list("jobSheets") {
            let sheet = JobSheetHandle(jobId: "a")
            var token: UInt64 = 0
            for step in try XCTUnwrap(item["steps"] as? [Object]) {
                let at = "\(item["name"] ?? "") \(step)"
                if let begins = step["beginRefresh"] ?? step["beginMore"] {
                    let load = step["beginMore"] != nil ? sheet.beginMore() : sheet.beginRefresh()
                    XCTAssertEqual(load != nil, flag(begins), at)
                    if let load {
                        XCTAssertEqual(load.cursor, text(step["cursor"]), at)
                        token = load.token
                    }
                } else if let detail = step["finish"] {
                    XCTAssertEqual(sheet.finishLoadJson(token: token, detailJson: try json(detail)), flag(step["taken"]), at)
                } else if step["fail"] != nil {
                    XCTAssertTrue(sheet.failLoad(token: token), at)
                } else {
                    let view = sheet.view()
                    func ids(_ cards: [String]) throws -> [String] {
                        try cards.map { try XCTUnwrap((JSONSerialization.jsonObject(with: Data($0.utf8)) as? Object)?["id"] as? String) }
                    }
                    XCTAssertEqual(try ids(view.needsYou), step["needsYou"] as? [String], at)
                    XCTAssertEqual(try ids(view.running), step["running"] as? [String], at)
                    XCTAssertEqual(try ids(view.completed), step["completed"] as? [String], at)
                    XCTAssertEqual(view.hasMore, flag(step["hasMore"]), at)
                    XCTAssertEqual(view.pullRequests.map { Int($0.number) }, step["pullRequests"] as? [Int], at)
                    XCTAssertEqual(view.artifacts.map(\.title), step["artifacts"] as? [String], at)
                }
            }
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

    func testAThreadThatAPageListsTwiceIsThereOnce() throws {
        func detail(_ ids: [String], next: Any) throws -> String {
            try json([
                "job": ["jobId": "a", "title": "Job", "originClient": ["label": "Client", "kind": "other"], "updatedAt": "2026-12-24T08:00:00Z",
                        "totalThreads": 4, "runningThreads": 0, "needsYouThreads": 0, "failedThreads": 0, "unreadThreads": 0] as Object,
                "activeThreads": [Object](), "completedThreads": ids.map { ["id": $0] }, "completedNextCursor": next,
                "pullRequests": [Object](), "artifacts": [Object](),
            ] as Object)
        }
        let sheet = JobSheetHandle(jobId: "a")
        XCTAssertTrue(sheet.finishLoadJson(token: try XCTUnwrap(sheet.beginRefresh()).token, detailJson: try detail(["1"], next: "c")))
        XCTAssertTrue(sheet.finishLoadJson(token: try XCTUnwrap(sheet.beginMore()).token, detailJson: try detail(["2", "1", "2"], next: NSNull())))
        XCTAssertEqual(sheet.view().completed.count, 2)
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
