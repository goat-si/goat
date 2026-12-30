import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The cases that Rust, web, iOS and Android share for waiting reads and for Priority.
final class ThreadReadVectorTests: XCTestCase {
    private struct Reads: Decodable {
        struct Case: Decodable { let name: String, unread: Bool, appliedSeq: UInt64, seq: UInt64?, shown: Bool }
        let cases: [Case]
    }

    private struct Priority: Decodable {
        struct Row: Decodable {
            let key: String, needsPerson, isRemoteTask, isRunning, isUnread: Bool?, launchLift: String?, isSettled: Bool?, promptedAtMs: Int64?
        }
        struct Step: Decodable { let rows: [Row], released: [String]?, shown: [String] }
        struct Case: Decodable { let name: String, steps: [Step] }
        let cases: [Case]
    }

    private func read<Vectors: Decodable>(_ path: String) throws -> Vectors {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        return try JSONDecoder().decode(Vectors.self, from: Data(contentsOf: root.appendingPathComponent(path)))
    }

    func testAWaitingReadShowsAsOnDesktop() throws {
        let vectors: Reads = try read("crates/goat2-client-core/tests/fixtures/thread-reads.json")
        XCTAssertGreaterThanOrEqual(vectors.cases.count, 6)
        for vector in vectors.cases {
            XCTAssertEqual(vector.unread && !LiveThreadReadQueue.covers(vector.appliedSeq, readHere: vector.seq), vector.shown, vector.name)
        }
    }

    #if canImport(GoatClientCore)
    func testPriorityShowsTheSameRowsInTheSameOrder() throws {
        let vectors: Priority = try read("crates/goat2-client-wire/tests/fixtures/priority-rows.json")
        XCTAssertGreaterThanOrEqual(vectors.cases.count, 6)
        let lifts: [String: FfiPriorityLift] = ["approval": .approval, "input": .input, "working": .working, "unseen": .unseen]
        for vector in vectors.cases {
            var held: [String: Bool] = [:]
            for (index, step) in vector.steps.enumerated() {
                for key in step.released ?? [] { held[key] = nil }
                let rows = step.rows.map { row in
                    FfiPriorityRow(
                        key: row.key, needsPerson: row.needsPerson ?? false, isRemoteTask: row.isRemoteTask ?? false, isRunning: row.isRunning ?? false,
                        isUnread: row.isUnread ?? false, launchLift: row.launchLift.flatMap { lifts[$0] }, isSettled: row.isSettled ?? false,
                        heldSettled: held[row.key], promptedAtMs: row.promptedAtMs ?? 0
                    )
                }
                let shown = placePriorityRows(rows: rows).map { rows[Int($0.row)] }
                XCTAssertEqual(shown.map(\.key), step.shown, "\(vector.name), step \(index)")
                held = Dictionary(uniqueKeysWithValues: shown.map { ($0.key, $0.isSettled) })
            }
        }
    }
    #endif
}
