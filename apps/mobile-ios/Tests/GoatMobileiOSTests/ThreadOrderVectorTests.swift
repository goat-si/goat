import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore

/// The cases that the core and the web share for the order of the shelf (crates/goat2-client-core/tests/fixtures/thread-order.json).
final class ThreadOrderVectorTests: XCTestCase {
    private struct Vectors: Decodable {
        struct Thread: Decodable { let id: String, createdAt, updatedAt: String? }
        struct Case: Decodable { let name: String, threads: [Thread], lastActivity, created: [String] }
        let cases: [Case]
    }

    func testThreadsComeInTheSharedOrder() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("crates/goat2-client-core/tests/fixtures/thread-order.json"))
        let vectors = try JSONDecoder().decode(Vectors.self, from: data)
        XCTAssertGreaterThan(vectors.cases.count, 20)
        for vector in vectors.cases {
            let threads = vector.threads.map {
                FfiOrderedThread(id: $0.id, createdMs: LiveGoatCoreClientFrames.parseRFC3339Ms($0.createdAt), updatedMs: LiveGoatCoreClientFrames.parseRFC3339Ms($0.updatedAt))
            }
            func ids(_ order: FfiThreadOrder) -> [String] { orderThreads(threads: threads, order: order).map { threads[Int($0)].id } }
            XCTAssertEqual(ids(.lastActivity), vector.lastActivity, vector.name)
            XCTAssertEqual(ids(.created), vector.created, vector.name)
        }
    }
}
#endif
