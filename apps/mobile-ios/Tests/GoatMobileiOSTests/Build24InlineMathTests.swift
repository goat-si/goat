import CoreGraphics
import Foundation
import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

/// iOS-B24-L3: inline formulas are set as mathematics (RM-11), and the parser knows the extended commands (RM-18).
@MainActor
final class Build24InlineMathTests: XCTestCase {
    private var savedDocument: Any?
    private var preferences: SettingsPreferences!

    override func setUp() async throws {
        try await super.setUp()
        GoatReadingPreferences.shared.setSystemTextSize(.large)
        savedDocument = UserDefaults.standard.object(forKey: UserDefaultsPreferenceStorage.key)
        UserDefaults.standard.removeObject(forKey: UserDefaultsPreferenceStorage.key)
        preferences = SettingsPreferences(storage: UserDefaultsPreferenceStorage())
    }

    override func tearDown() async throws {
        GoatReadingPreferences.shared.setSystemTextSize(.large)
        if let savedDocument {
            UserDefaults.standard.set(savedDocument, forKey: UserDefaultsPreferenceStorage.key)
        } else {
            UserDefaults.standard.removeObject(forKey: UserDefaultsPreferenceStorage.key)
        }
        try await super.tearDown()
    }

    // MARK: - RM-11, as the feed draws it

    /// A fraction is taller than a line of text; its source in a chip is not.
    func testAnInlineFractionIsSetInTheFeed() throws {
        let line = try Self.render("Mean a here").height
        XCTAssertGreaterThan(try Self.render(#"Mean $\frac{a}{b}$ here"#).height, line + 3)
        XCTAssertGreaterThan(try Self.render(#"- Mean $\frac{a}{b}$ here"#).height, line + 3)
    }

    /// The source of this formula is several times wider than the formula.
    func testAnInlineFormulaTakesTheRoomOfItsGlyphs() throws {
        let formula = try Self.inkWidth(#"$\alpha\beta\gamma\delta$"#)
        XCTAssertGreaterThan(formula, 20)
        XCTAssertLessThan(formula, 70)
    }

    func testUnsupportedLatexKeepsItsSourceInTheFeed() throws {
        let line = try Self.render("Mean a here").height
        XCTAssertEqual(try Self.render(#"Mean $\unknown{x}$ here"#).height, line, accuracy: 3)
        XCTAssertGreaterThan(try Self.inkWidth(#"$\unknown{x}$"#), 70)
    }

    // MARK: - RM-18

    func testTheExtendedCommandsAreSet() {
        for tex in [
            #"\mathcal{L}(\theta)"#, #"\mathfrak{g}"#, #"\mathscr{F}"#, #"\mathcal L"#, #"\binom{n}{k}"#, #"\dbinom{n}{k} + \tbinom{a}{b}"#,
            #"\boxed{E = mc^2}"#, #"\underbrace{a + b}_{n}"#, #"\overbrace{a + b}^{n}"#, #"\overset{!}{=}"#, #"\underset{x}{y}"#,
            #"\stackrel{d}{\to}"#, #"E = mc^2 \tag{1}"#, #"a \tag*{A}"#, #"a \notag"#,
            #"\begin{gathered} a = b \\ c = d \end{gathered}"#, #"\begin{gather*} a \\ b \end{gather*}"#,
            #"\begin{split} a &= b \\ &= c \end{split}"#,
        ] {
            XCTAssertNotNil(NativeMathFormula.make(tex, size: 18), tex)
        }
    }

    func testLettersOfAnyScriptAreSetOutsideText() {
        for tex in ["한글", #"속도 = \frac{거리}{시간}"#, "점수_{평균}^2", "é + ñ", "α + β", "Ω", "変数 + 1", "ж", "x ≤ y × 2 → ∞", "∑_{i}^{n} i"] {
            XCTAssertNotNil(NativeMathFormula.make(tex, size: 18), tex)
        }
    }

    func testWhatIsStillUnsupportedShowsItsSource() {
        for tex in [
            #"\binom{n}"#, #"\boxed"#, #"\underbrace"#, #"\overset{a}"#, #"\tag"#, #"\mathcal"#, #"\begin{gathered} a"#, "🙂", "a，b",
            String(repeating: #"\boxed{"#, count: 20) + "x" + String(repeating: "}", count: 20),
            String(repeating: #"\binom{a}{b}"#, count: 300),
        ] {
            XCTAssertNil(NativeMathFormula.make(tex, size: 18), String(tex.prefix(60)))
        }
    }

    // MARK: - Helpers

    private struct Sheet {
        let height: CGFloat
        let width: Int
        let rows: Int
        /// RGBA, two pixels to a point.
        let pixels: [UInt8]

        /// Columns holding ink that differs from the white sheet, first to last.
        var inkColumns: ClosedRange<Int>? {
            var first = Int.max, last = -1
            for index in stride(from: 0, to: pixels.count, by: 4) where pixels[index] < 128 {
                let column = index / 4 % width
                first = min(first, column)
                last = max(last, column)
            }
            return last < 0 ? nil : first...last
        }
    }

    private static func render(_ markdown: String, width: CGFloat = 360, palette: GoatColorPalette = .light) throws -> Sheet {
        let renderer = ImageRenderer(content: ThreadMarkdownRendererView(markdown: markdown)
            .environment(\.goatPalette, palette)
            .environment(\.threadFeedStaticRendering, true)
            .frame(width: width, alignment: .leading)
            .background(Color.white))
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage)
        var pixels = [UInt8](repeating: 0, count: image.width * image.height * 4)
        try pixels.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(CGContext(
                data: buffer.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ))
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        }
        return Sheet(height: CGFloat(image.height) / 2, width: image.width, rows: image.height, pixels: pixels)
    }

    /// Width in points of the dark ink of a one-line paragraph.
    private static func inkWidth(_ markdown: String) throws -> CGFloat {
        let columns = try XCTUnwrap(try render(markdown).inkColumns)
        return CGFloat(columns.count) / 2
    }
}
