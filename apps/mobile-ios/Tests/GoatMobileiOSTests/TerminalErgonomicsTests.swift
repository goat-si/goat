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

    func testAPinchedSizeIsTheSizeInSettings() {
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        let terminal = TerminalViewModel(client: PreviewGoatCoreClient(), preferences: preferences)
        terminal.setTextSize(12.5)
        XCTAssertEqual(terminal.textSize, 12.5)
        XCTAssertEqual(SettingsAppearancePageModel(preferences: preferences).terminalFontSize, 12.5)
        terminal.setTextSize(99)
        XCTAssertEqual(terminal.textSize, 14)
    }

    #if canImport(UIKit) && canImport(GhosttyKit)
    private func pinchable() -> (view: GoatTerminalCoreView, sizes: () -> [CGFloat], previews: () -> [CGFloat?]) {
        final class Log { var sizes: [CGFloat] = [], previews: [CGFloat?] = [] }
        let view = GoatTerminalCoreView(frame: CGRect(x: 0, y: 0, width: 320, height: 480)), log = Log()
        view.fontSize = 10
        view.onFontSizeChange = { log.sizes.append($0) }
        view.onPinchPreview = { log.previews.append($0) }
        return (view, { log.sizes }, { log.previews })
    }

    func testAPinchScalesTheTerminalAndAppliesOneSize() {
        let (view, sizes, previews) = pinchable()
        view.pinch(scale: 1, state: .began)
        view.pinch(scale: 1.1, state: .changed)
        view.pinch(scale: 1.2, state: .changed)
        XCTAssertEqual(view.terminalViewport.transform.a, 1.2, accuracy: 0.001)
        XCTAssertFalse(view.scrollPanGesture.isEnabled)
        XCTAssertEqual(sizes(), [], "nothing is resized while the fingers move")
        view.pinch(scale: 1.2, state: .ended)
        XCTAssertEqual(sizes(), [12])
        XCTAssertEqual(previews(), [11, 12, nil])
        XCTAssertTrue(view.terminalViewport.transform.isIdentity)
        XCTAssertTrue(view.scrollPanGesture.isEnabled)
    }

    func testACancelledPinchKeepsTheSize() {
        let (view, sizes, previews) = pinchable()
        view.pinch(scale: 1.4, state: .began)
        view.pinch(scale: 1.4, state: .cancelled)
        XCTAssertEqual(sizes(), [])
        XCTAssertEqual(previews(), [14, nil])
        XCTAssertTrue(view.terminalViewport.transform.isIdentity)
        XCTAssertTrue(view.scrollPanGesture.isEnabled)
    }

    func testTwoFingersThatScrollAreNoPinch() {
        let (view, sizes, previews) = pinchable()
        view.pinch(scale: 1, state: .began)
        view.pinch(scale: 1.05, state: .changed)
        view.pinch(scale: 1.05, state: .ended)
        XCTAssertEqual(sizes(), [])
        XCTAssertEqual(previews(), [])
        XCTAssertTrue(view.scrollPanGesture.isEnabled)
        XCTAssertEqual(view.scrollPanGesture.maximumNumberOfTouches, 2)
    }
    #endif
}
