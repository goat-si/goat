import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif
#if canImport(UIKit)
import UIKit
#endif

/// The core's own vectors (crates/goat2-client-ffi/tests/fixtures/terminal-ergonomics.json). They hold the stand-in of
/// `swift test` to the same rules as the library.
@MainActor
final class TerminalErgonomicsTests: XCTestCase {
    private struct Vectors: Decodable {
        struct KeyBar: Decodable { var isMac: Bool, keys: [Key] }
        struct Key: Decodable, Equatable { var id: String, bytes: String? }
        struct Pinch: Decodable { var start: Double, scale: Double, size: Double }
        var keyBars: [KeyBar], pinches: [Pinch]
    }

    private func vectors() throws -> Vectors {
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { root.deleteLastPathComponent() }
        let file = root.appendingPathComponent("crates/goat2-client-ffi/tests/fixtures/terminal-ergonomics.json")
        return try JSONDecoder().decode(Vectors.self, from: Data(contentsOf: file))
    }

    func testKeyBarsMatchTheCore() throws {
        for bar in try vectors().keyBars {
            XCTAssertEqual(terminalKeyBar(isMac: bar.isMac).map { Vectors.Key(id: $0.id, bytes: $0.bytes) }, bar.keys)
        }
    }

    func testPinchSizesMatchTheCore() throws {
        for pinch in try vectors().pinches {
            XCTAssertEqual(terminalPinchFontSize(startPt: pinch.start, scale: pinch.scale), pinch.size, "\(pinch)")
        }
        XCTAssertEqual(terminalPinchFontSize(startPt: 12, scale: .nan), 12)
        XCTAssertEqual(terminalPinchFontSize(startPt: 12, scale: .infinity), 12)
        XCTAssertEqual(terminalPinchFontSize(startPt: .nan, scale: 1), 6)
    }

    func testEveryKeyOfTheBarHasALabelAndItsBytes() throws {
        for bar in try vectors().keyBars {
            let labels = terminalKeyBarKeys(isMac: bar.isMac)
            XCTAssertEqual(labels.count, bar.keys.count, "a key without a label would be missing on the bar")
            for (label, key) in zip(labels, bar.keys) {
                if let bytes = key.bytes { XCTAssertEqual(terminalKeySequence(label), bytes, key.id) }
            }
        }
    }
}
