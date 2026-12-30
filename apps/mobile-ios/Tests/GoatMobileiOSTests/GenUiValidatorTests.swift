import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The checks the app repeats after the templates of a card are filled in. The rules of the card itself are tested in Rust
/// (crates/goat2-contracts/src/genui/tests.rs and crates/goat2-client-rich/src/genui).
final class GenUiValidatorTests: XCTestCase {
    func testWithoutTheCoreACardAndAChartShowTheirSource() {
        #if canImport(GoatClientCore)
        XCTAssertNotNil(try? GenUiValidator.parse(GenUiFixtures.contractFullCard).get())
        #else
        for streaming in [false, true] {
            guard case .failure(let failure) = GenUiValidator.parse(GenUiFixtures.contractFullCard, streaming: streaming) else {
                return XCTFail("only the core accepts a card")
            }
            XCTAssertEqual(failure.incomplete, streaming)
        }
        let chart = #"{"type":"bar","labels":["A"],"values":[1]}"#
        guard case .fallback(_, let source) = GoatChartParser.parse(chart) else { return XCTFail("only the core reads a chart") }
        XCTAssertEqual(source, chart)
        #endif
    }

    /// Swift's String `contains`, `hasPrefix` and `split` compare whole graphemes, where U+0301 joins the character before it.
    /// The app checks bytes, as the contract does.
    func testACombiningMarkCannotHideAPathPart() {
        for path in ["/\u{301}etc/passwd", "a/../\u{301}b", "~\u{301}/x", "file:\u{301}x", "a/%2e\u{301}%2e/b", "C:\u{301}x",
                     "mailto:\u{301}x", "a/.\u{301}/./b", "a//\u{301}b", "a\\..\\\u{301}b"] {
            XCTAssertThrowsError(try GenUiValidator.relativePath(path), path)
        }
        XCTAssertEqual(try? GenUiValidator.relativePath("docs\\e\u{301}.md"), "docs/e\u{301}.md")
        XCTAssertThrowsError(try GenUiValidator.relativePath("a/%2f\u{301}b"))
    }

    /// The contract limits a path to 512 UTF-8 bytes (validate.rs:153); RN counts UTF-16 units. RN's refusal of any URI scheme
    /// stays (the contract refuses only file:), and case is folded for ASCII only.
    func testRelativePathTakesTheStricterLimits() {
        XCTAssertThrowsError(try GenUiValidator.relativePath(String(repeating: "\u{AC00}", count: 200)), "600 UTF-8 bytes")
        XCTAssertNoThrow(try GenUiValidator.relativePath(String(repeating: "\u{AC00}", count: 170)), "510 UTF-8 bytes")
        XCTAssertThrowsError(try GenUiValidator.relativePath("MAILTO:x"))
        XCTAssertThrowsError(try GenUiValidator.relativePath("FILE:x"))
        XCTAssertNoThrow(try GenUiValidator.relativePath("src/\u{212A}elvin.swift"))
    }

    func testForbiddenKeysFoldASCIICaseOnly() {
        XCTAssertFalse(GenUiValidator.isValidIdentifier("__PROTO__"))
        XCTAssertFalse(GenUiValidator.isValidIdentifier("ValueOf"))
        XCTAssertTrue(GenUiValidator.isValidIdentifier("value_of"))
    }

    /// Paths RN refuses beyond the shared cases: schemes, drives, encoded separators, empty and dot segments, control characters.
    func testRelativePathRefusals() {
        for path in ["file:///etc/passwd", "C:/Windows/system.ini", "c:foo", "a/%2e%2e/b", "a%2Fb", "a%5cb", "a//b", "./a", "a/.", "a\u{1}b", "", "\\\\server\\share",
                     "/etc/passwd", "~", "~other/notes.md"] {
            XCTAssertThrowsError(try GenUiValidator.relativePath(path), path)
        }
        XCTAssertEqual(try GenUiValidator.relativePath("src\\main.rs"), "src/main.rs")
    }
}
