import CryptoKit
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The contract's shared conformance vectors (crates/goat2-contracts/src/genui/text_vectors.json at goat2 6c9e189b4f, #6768),
/// copied to apps/mobile-ios/Tests/ContractFixtures and pinned by the same SHA-256 and counts as tests.rs and validate.test.ts,
/// so a later contract change shows here. The app checks only paths itself. The text vectors run in Rust.
final class GenUiContractVectorsTests: XCTestCase {
    private static let pinnedSHA256 = "6aacdcd8957cc78a13c9fa1bb8d0e597f82a321e1b453732dc47975252c0ae72"

    private func vectorsData() throws -> Data {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("ContractFixtures/genui_text_vectors.json")
        return try Data(contentsOf: url)
    }

    private func vectors() throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: vectorsData()) as? [String: Any])
    }

    /// shared_vector_file_is_the_pinned_one
    func testTheVectorFileIsThePinnedOne() throws {
        let digest = SHA256.hash(data: try vectorsData()).map { String(format: "%02x", $0) }.joined()
        XCTAssertEqual(digest, Self.pinnedSHA256)
        let file = try vectors()
        XCTAssertEqual((file["text"] as? [Any])?.count, 52)
        XCTAssertEqual((file["paths"] as? [Any])?.count, 12)
        XCTAssertEqual((file["whitespace"] as? [Any])?.count, 25)
    }

    /// shared_relative_path_vectors_match_the_typescript_validator
    func testSharedPathVectors() throws {
        for case let vector as [String: Any] in try XCTUnwrap(vectors()["paths"] as? [Any]) {
            let path = try XCTUnwrap(vector["path"] as? String)
            let ok = try XCTUnwrap(vector["ok"] as? Bool)
            XCTAssertEqual((try? GenUiValidator.relativePath(path)) != nil, ok, path.debugDescription)
        }
        XCTAssertNoThrow(try GenUiValidator.relativePath(String(repeating: "\u{e9}", count: 256)))
        XCTAssertThrowsError(try GenUiValidator.relativePath(String(repeating: "\u{e9}", count: 257)))
    }
}
