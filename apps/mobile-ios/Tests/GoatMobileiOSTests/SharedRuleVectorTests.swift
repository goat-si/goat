import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Replays vectors of crates/goat2-client-core/tests/fixtures, as the Rust tests do. With the Rust library in the build this checks the
/// bindings. Without it, it holds the stand-ins to the same answers.
private struct RuleVectors<Input: Decodable, Expected: Decodable>: Decodable {
    struct Case: Decodable { var name: String, input: Input, expect: Expected? }
    var sections: [String: [Case]]
}

private func ruleFixture(_ name: String) throws -> Data {
    var root = URL(fileURLWithPath: #filePath)
    for _ in 0..<5 { root.deleteLastPathComponent() }
    return try Data(contentsOf: root.appendingPathComponent("crates/goat2-client-core/tests/fixtures/" + name))
}

final class ComposerScoringVectorTests: XCTestCase {
    private struct Row: Decodable {
        struct Field: Decodable { var text: String, weight: Double }
        var query: String, primary: String, aliases: [String], secondary: [Field]
    }

    func testRowsScoreAsInTheCore() throws {
        let cases = try JSONDecoder().decode(RuleVectors<Row, Double>.self, from: ruleFixture("composer-scoring.json")).sections["scores"] ?? []
        XCTAssertGreaterThan(cases.count, 50)
        for row in cases {
            let score = scoreTriggerCandidate(
                query: row.input.query, primary: row.input.primary, aliases: row.input.aliases,
                secondary: row.input.secondary.map { ($0.text, $0.weight) })
            XCTAssertEqual(score.map { ($0 * 1e6).rounded() / 1e6 }, row.expect, row.name)
        }
    }
}

final class ApprovalQrVectorTests: XCTestCase {
    private struct Input: Decodable { var raw: String?, nowMs: Int64?, origin: String?, allowLoopback: Bool? }
    private struct Scan: Decodable, Equatable {
        var scan: String, id: String? = nil, expSec: Int64? = nil, target: String? = nil, reason: String? = nil
    }
    /// A section expects a scan or a yes or no.
    private enum Answer: Decodable, Equatable {
        case scan(Scan), flag(Bool)
        init(from decoder: any Decoder) throws {
            let value = try decoder.singleValueContainer()
            if let flag = try? value.decode(Bool.self) { self = .flag(flag) } else { self = .scan(try value.decode(Scan.self)) }
        }
    }

    private func cases(_ section: String) throws -> [RuleVectors<Input, Answer>.Case] {
        try JSONDecoder().decode(RuleVectors<Input, Answer>.self, from: ruleFixture("approval-qr.json")).sections[section] ?? []
    }

    private func scan(_ raw: String, _ nowMs: Int64) -> Scan {
        switch classifyQrApprovalScan(raw, nowMs: nowMs) {
        case .approval(let request): Scan(scan: request.kind.rawValue, id: request.challengeID, expSec: request.payloadExpiresAtMs / 1000)
        case .expired(let target, let expSec, _): Scan(scan: "expired", expSec: expSec, target: target.rawValue)
        case .invalid(let reason): Scan(scan: "invalid", reason: reason)
        case .notApprovalQR: Scan(scan: "none")
        }
    }

    func testCodesReadAsInTheCore() throws {
        let cases = try cases("scan")
        XCTAssertGreaterThan(cases.count, 50)
        for code in cases {
            XCTAssertEqual(.scan(scan(try XCTUnwrap(code.input.raw), try XCTUnwrap(code.input.nowMs))), code.expect, code.name)
        }
    }

    func testOutsideLinksAndWebOriginsAsInTheCore() throws {
        for link in try cases("blockedLink") {
            XCTAssertEqual(.flag(isBlockedExternalApprovalDeepLink(try XCTUnwrap(link.input.raw))), link.expect, link.name)
        }
        for web in try cases("webOrigin") {
            let options = QrTempWebOriginOptions(allowLoopbackForTests: try XCTUnwrap(web.input.allowLoopback))
            XCTAssertEqual(.flag(isAllowedTempWebOrigin(try XCTUnwrap(web.input.origin), options: options)), web.expect, web.name)
        }
    }

    /// Where the core alone would answer something else than this app always did.
    func testAByteOrderMarkAndANegativeClock() throws {
        let code = try XCTUnwrap(cases("scan").first), raw = try XCTUnwrap(code.input.raw), now = try XCTUnwrap(code.input.nowMs)
        XCTAssertEqual(classifyQrApprovalScan("\u{FEFF}" + raw, nowMs: now), .notApprovalQR)
        XCTAssertEqual(classifyQrApprovalScan(raw + "\u{FEFF}", nowMs: now), .invalid("QR URI must not contain whitespace or control characters"))
        XCTAssertEqual(classifyQrApprovalScan(raw, nowMs: -1), .invalid("nowMs must be a non-negative finite number"))
        XCTAssertEqual(classifyQrApprovalScan("goat2://pair?pen=abc\u{FEFF}", nowMs: now), .notApprovalQR)
        XCTAssertEqual(classifyQrApprovalScan("goat2://pair?pen=abc", nowMs: -1), .notApprovalQR)
    }
}
