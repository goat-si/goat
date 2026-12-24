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
                let params = held.markReadParamsJson(
                    nodeId: nil, groupKey: try XCTUnwrap(text(read["groupKey"])), machineName: text(read["machineName"])
                )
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
}
