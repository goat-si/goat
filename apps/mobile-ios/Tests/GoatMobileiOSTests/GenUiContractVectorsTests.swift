import CryptoKit
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The contract's shared conformance vectors (crates/goat2-contracts/src/genui/text_vectors.json at goat2 6c9e189b4f, #6768),
/// copied to apps/mobile-ios/Tests/ContractFixtures and pinned by the same SHA-256 and counts as tests.rs and validate.test.ts,
/// so a later contract change shows here. Each test mirrors the tests.rs case of the same name.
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

    private func titled(_ text: String) -> Result<GenUiCardSpec, GenUiParseFailure> {
        GenUiValidator.parse(GenUiFixtures.changed(GenUiFixtures.contractFullCard) { $0["title"] = text })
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

    /// shared_zero_egress_text_vectors_match_the_typescript_validator
    func testSharedTextVectors() throws {
        for case let vector as [String: Any] in try XCTUnwrap(vectors()["text"] as? [Any]) {
            let text = try XCTUnwrap(vector["text"] as? String)
            let blocked = try XCTUnwrap(vector["blocked"] as? Bool)
            switch titled(text) {
            case .success: XCTAssertFalse(blocked, text.debugDescription)
            case .failure(let failure):
                XCTAssertTrue(blocked, "\(text.debugDescription): \(failure.code) \(failure.message)")
                if blocked { XCTAssertEqual(failure.code, "egress_or_script_blocked", text.debugDescription) }
            }
        }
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

    /// text_length_counts_characters_like_the_typescript_validator
    func testTextLengthCountsCharacters() {
        XCTAssertNotNil(try? titled(String(repeating: "\u{1F642}", count: 4_096)).get())
        guard case .failure(let failure) = titled(String(repeating: "\u{1F642}", count: 4_097)) else { return XCTFail("accepted") }
        XCTAssertEqual(failure.code, "string_too_long")
    }

    /// every_unicode_white_space_scalar_is_a_protocol_relative_boundary
    func testEveryUnicodeWhiteSpaceScalarIsABoundary() throws {
        let listed = try XCTUnwrap(vectors()["whitespace"] as? [Int])
        let unicode = (0...0x10FFFF).compactMap { Unicode.Scalar(UInt32($0)) }.filter { $0.properties.isWhitespace }.map { Int($0.value) }
        XCTAssertEqual(listed, unicode, "the listed scalars are exactly Unicode White_Space")
        for value in listed {
            guard let scalar = Unicode.Scalar(UInt32(value)) else { return XCTFail("scalar") }
            let space = String(Character(scalar))
            guard case .failure(let failure) = titled("\(space)//evil.example") else {
                XCTFail(String(format: "U+%04X accepted", value)); continue
            }
            XCTAssertEqual(failure.code, "egress_or_script_blocked")
            XCTAssertNotNil(try? titled("note\(space)// comment").get(), String(format: "U+%04X", value))
        }
    }
}
