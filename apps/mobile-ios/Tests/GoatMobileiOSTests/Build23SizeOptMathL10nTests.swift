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

/// iOS-B23-L4: Release size settings, display math, work-log text size, 9-locale Settings and Notes text, and one GenUI
/// budget across folds.
@MainActor
final class Build23SizeOptMathL10nTests: XCTestCase {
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

    // MARK: - Release size

    /// Release settings only: Debug keeps its fast incremental, unoptimized build.
    func testReleaseIsBuiltForSizeAndDebugIsLeftAlone() throws {
        let project = try String(contentsOf: Self.root.appendingPathComponent("project.yml"), encoding: .utf8)
        let lines = project.components(separatedBy: "\n")
        let configs = try XCTUnwrap(lines.firstIndex(of: "  configs:"), "project-level settings per configuration")
        let block = lines[(configs + 1)...].prefix { $0.hasPrefix("    ") }
        XCTAssertEqual(block.first, "    Release:")
        XCTAssertFalse(block.contains("    Debug:"))
        for setting in [
            "SWIFT_OPTIMIZATION_LEVEL: -Osize", "SWIFT_COMPILATION_MODE: wholemodule", "DEAD_CODE_STRIPPING: YES",
            "STRIP_INSTALLED_PRODUCT: YES", "STRIP_SWIFT_SYMBOLS: YES",
        ] {
            XCTAssertTrue(block.contains { $0.contains(setting) }, setting)
            XCTAssertEqual(lines.filter { $0.contains(setting) }.count, 1, "\(setting) belongs to Release only")
        }
    }

    /// Xcode gives package targets none of the project's settings, and the package holds nearly all of the app's code.
    func testThePackageIsBuiltForSizeInReleaseOnly() throws {
        let package = try String(contentsOf: Self.root.appendingPathComponent("Package.swift"), encoding: .utf8)
        XCTAssertTrue(package.contains(#"let sizeOptimization: SwiftSetting = .unsafeFlags(["-Osize"], .when(configuration: .release))"#))
        XCTAssertEqual(package.components(separatedBy: "sizeOptimization,").count - 1, 2, "the app's core and the Rust bindings")
    }

    // MARK: - Display math

    func testAFractionIsSetTallerThanALineOfText() {
        let letter = Self.height("$$\na\n$$")
        XCTAssertGreaterThan(Self.height("$$\n\\frac{a}{b}\n$$"), letter + 8)
        XCTAssertGreaterThan(Self.height("$$\n\\begin{pmatrix} a \\\\ b \\\\ c \\end{pmatrix}\n$$"), letter + 30)
    }

    /// One of each construct Android NativeMathBlock.kt draws.
    func testTheSupportedLatexIsSet() {
        for tex in [
            #"\frac{a}{b}"#, #"x^{2}_{i}"#, #"x''"#, #"\alpha\beta\Gamma\Omega"#, #"\sum_{i=1}^{n} i"#, #"\int_0^1 x\,dx"#,
            #"\oint\limits_{C} F"#, #"\sqrt{x}"#, #"\sqrt[3]{x+1}"#, #"\begin{bmatrix} 1 & 0 \\ 0 & 1 \end{bmatrix}"#,
            #"\begin{cases} x & \text{if } x > 0 \\ 0 & \text{그 외} \end{cases}"#, #"\begin{align*} a &= b \\[4pt] c &= d \end{align*}"#,
            #"\left\{ x \mid x \ne 0 \right\}"#, #"\left. f \right|_{0}"#, #"\hat{x}\vec{v}\overline{AB}\ddot{q}"#,
            #"\mathbb{R}\mathbf{F}\mathrm{d}\mathsf{A}\mathtt{x}"#, #"a \pm b \le c \Rightarrow d \in E"#, #"\lim_{x \to 0} \sin x"#,
            "a = b \\\\ c = d", "x % a comment\n+ y", #"\nabla \cdot \partial \infty \forall \hbar"#,
        ] {
            XCTAssertNotNil(NativeMathFormula.make(tex, size: 18), tex)
        }
    }

    func testAnythingElseShowsItsSource() {
        for tex in [
            "", "  \n ", #"\unknown{x}"#, #"\frac{a}"#, "{a", "a}", "a & b", "^2", "x^2^3", #"\left( x"#, #"x \right)"#, "\\",
            #"\begin{pmatrix} a"#, #"\begin{pmatrix} a \end{bmatrix}"#, #"\begin{tabular} a \end{tabular}"#, #"\sqrt[3"#, "한글",
            String(repeating: "x", count: 4_097), String(repeating: "x", count: 600), String(repeating: "{", count: 5_000),
            String(repeating: "{", count: 40) + "x" + String(repeating: "}", count: 40),
            #"\begin{matrix}"# + String(repeating: "a & ", count: 12) + #"a \end{matrix}"#,
            #"\begin{matrix}"# + String(repeating: #"a \\ "#, count: 13) + #"\end{matrix}"#,
        ] {
            XCTAssertNil(NativeMathFormula.make(tex, size: 18), String(tex.prefix(60)))
        }
        XCTAssertGreaterThan(Self.height("$$\n\\unknown{x}\n$$"), 0)
        XCTAssertEqual(NativeMathBlockView.label("x^2", locale: Locale(identifier: "ko")), "수식: x^2")
        XCTAssertEqual(NativeMathBlockView.label("50%", locale: Locale(identifier: "de")), "Mathematischer Ausdruck: 50%")
    }

    func testPartsStandWhereTheyBelong() throws {
        // Fraction: one part above the bar, one below, both smaller than the formula.
        var box = try Self.layout(#"\frac{a}{b}"#)
        let bar = try XCTUnwrap(box.drawings.compactMap { if case .rule(let rect) = $0 { rect } else { nil } }.first)
        XCTAssertLessThan(try Self.baseline("a", box), bar.minY)
        XCTAssertGreaterThan(try Self.baseline("b", box) - (try Self.size("b", box)) * 0.7, bar.maxY)
        XCTAssertLessThan(try Self.size("a", box), 20)

        // Scripts of a letter sit beside it; those of a sum are stacked over and under it.
        box = try Self.layout("x^{2}_{i}")
        XCTAssertLessThan(try Self.baseline("2", box), 0)
        XCTAssertGreaterThan(try Self.baseline("i", box), 0)
        XCTAssertGreaterThan(try Self.x("2", box), try Self.x("x", box))
        box = try Self.layout(#"\sum_{i}^{n}"#)
        XCTAssertLessThan(try Self.baseline("n", box), try Self.baseline("\u{2211}", box) - 20)
        XCTAssertGreaterThan(try Self.baseline("i", box), try Self.baseline("\u{2211}", box))
        XCTAssertEqual(try Self.x("n", box), try Self.x("i", box), accuracy: 0.01)

        // An integral is tall and keeps its limits at the side until \limits asks otherwise.
        box = try Self.layout(#"\int_{a}^{b}"#)
        XCTAssertGreaterThan(try Self.size("\u{222B}", box), 30)
        XCTAssertGreaterThan(try Self.x("a", box), try Self.x("\u{222B}", box))
        box = try Self.layout(#"\int\limits_{a}^{b}"#)
        XCTAssertGreaterThan(try Self.baseline("a", box), try Self.baseline("\u{222B}", box))
        XCTAssertEqual(try Self.x("a", box), try Self.x("b", box), accuracy: 0.01)

        // Matrix cells share rows and columns.
        box = try Self.layout(#"\begin{matrix} a & b \\ c & d \end{matrix}"#)
        XCTAssertEqual(try Self.baseline("a", box), try Self.baseline("b", box), accuracy: 0.01)
        XCTAssertEqual(try Self.x("b", box), try Self.x("d", box), accuracy: 0.01)
        XCTAssertGreaterThan(try Self.baseline("c", box), try Self.baseline("a", box) + 15)
    }

    /// Only a length after a row end is spacing. "[A]" opens the next row, a concentration or an interval.
    func testABracketAfterARowEndIsKept() throws {
        let rate = try Self.texts(#"\begin{aligned} \frac{d[A]}{dt} &= -k[A] \\ [A] &= [A]_0 \end{aligned}"#)
        XCTAssertEqual(rate.filter { $0 == "[" }.count, 4)
        XCTAssertEqual(try Self.texts(#"\begin{pmatrix} 1 \\ [n] \end{pmatrix}"#), ["1", "[", "n", "]"])
        XCTAssertEqual(try Self.texts(#"a \\ [x+y] z"#).filter { $0 == "[" || $0 == "]" }.count, 2)
        for spacing in ["[4pt]", "[-0.5em]", "[ 2 mm ]", "[.5ex]"] {
            XCTAssertEqual(try Self.texts(#"a \\"# + spacing + " b"), ["a", "b"], spacing)
        }
    }

    func testANamedOperatorIsOneUprightWord() throws {
        XCTAssertEqual(try Self.texts(#"\operatorname{rank} A"#), ["rank", "A"])
        XCTAssertEqual(try Self.texts(#"\operatorname*{argmax}_{x} f"#), ["argmax", "x", "f"])
        let box = try Self.layout(#"\operatorname*{argmax}_{x} f"#)
        XCTAssertGreaterThan(try Self.baseline("x", box), 10, "the star puts its limit underneath")
        XCTAssertLessThan(try Self.x("x", box), try Self.x("f", box) - 30)
        XCTAssertEqual(try Self.size("argmax", box), 20)
    }

    func testMarkupInsideTextIsNeverDrawnAsLetters() throws {
        for tex in [#"\text{if $x>0$}"#, #"\operatorname{x_i}"#, #"\operatorname{{Var}}"#, #"\operatorname{a^b}"#] {
            XCTAssertNil(NativeMathFormula.make(tex, size: 18), tex)
        }
        XCTAssertEqual(try Self.texts(#"\text{costs \$5 {net}}"#), ["costs $5 {net}"])
        for row in [#"a \\* b"#, #"a \\*[4pt] b"#] { XCTAssertEqual(try Self.texts(row), ["a", "b"], row) }
    }

    /// Without braces an argument is one token, as in TeX.
    func testAnArgumentWithoutBracesIsOneToken() throws {
        let power = try Self.layout("x^12")
        XCTAssertLessThan(try Self.baseline("1", power), 0)
        XCTAssertEqual(try Self.baseline("2", power), 0)
        XCTAssertEqual(try Self.texts(#"\frac12"#).sorted(), ["1", "2"])
        XCTAssertEqual(try Self.texts(#"\sqrt12"#), ["1", "2"])
        XCTAssertEqual(try Self.texts(#"\mathbb R"#), ["\u{211D}"])
        let nested = String(repeating: #"\frac{1}{"#, count: 14) + "x" + String(repeating: "}", count: 14)
        XCTAssertNotNil(NativeMathFormula.make(nested, size: 18), "14 levels are within the limit of 16")
    }

    /// Glyphs of a canvas this wide were drawn on top of each other, so the source is shown.
    func testAVeryWideFormulaShowsItsSource() {
        XCTAssertNil(NativeMathFormula.make(#"\text{"# + String(repeating: "Wx", count: 1_500) + "}", size: 18))
        XCTAssertNotNil(NativeMathFormula.make(#"\text{"# + String(repeating: "Wx", count: 200) + "}", size: 18))
    }

    func testAMinusIsSpacedOnlyBetweenTerms() throws {
        let unary = try Self.layout("-x"), binary = try Self.layout("a-x")
        XCTAssertEqual(try Self.x("x", unary), 10, accuracy: 0.01)
        XCTAssertGreaterThan(try Self.x("x", binary), 25)
        XCTAssertEqual(try Self.x("x", try Self.layout("a=-x")) - (try Self.x("\u{2212}", try Self.layout("a=-x"))), 10, accuracy: 0.01)
    }

    func testAFormulaGrowsWithItsTextSizeAndStaysInsideItsBox() throws {
        let tex = #"f = \sqrt{\frac{\int_0^1 x^2}{\sum_{i} y_i}} \left( \begin{matrix} a \\ b \end{matrix} \right)"#
        let small = try XCTUnwrap(NativeMathFormula.make(tex, size: 18)).box
        let large = try XCTUnwrap(NativeMathFormula.make(tex, size: 36)).box
        XCTAssertEqual(large.width / small.width, 2, accuracy: 0.15)
        XCTAssertEqual(large.height / small.height, 2, accuracy: 0.15)

        // Drawn on a larger sheet, no ink falls outside the room the view gives it.
        let margin = 40, width = Int(ceil(large.width)) + margin * 2, height = Int(ceil(large.height)) + margin * 2
        var pixels = [UInt8](repeating: 0, count: width * height)
        try pixels.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue
            ))
            context.translateBy(x: 0, y: CGFloat(height))
            context.scaleBy(x: 1, y: -1)
            context.translateBy(x: CGFloat(margin), y: CGFloat(margin) + large.ascent)
            NativeMathCanvas.draw(large, in: context, color: CGColor(gray: 1, alpha: 1))
        }
        let inked = pixels.indices.filter { pixels[$0] > 40 }
        XCTAssertGreaterThan(inked.count, 1_000)
        let room = 4
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(inked.map { $0 % width }.min()), margin - room)
        XCTAssertLessThanOrEqual(try XCTUnwrap(inked.map { $0 % width }.max()), width - margin + room)
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(inked.map { $0 / width }.min()), margin - room)
        XCTAssertLessThanOrEqual(try XCTUnwrap(inked.map { $0 / width }.max()), height - margin + room)
    }

    // MARK: - Work log

    func testWorkLogDetailFollowsBothTextSizes() {
        XCTAssertEqual(ThreadWorkLogMetrics.detailFont, .system(size: 12, design: .monospaced))
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(22)
        XCTAssertEqual(ThreadWorkLogMetrics.detailFont, .system(size: 16.5, design: .monospaced))
        SettingsAppearancePageModel(preferences: preferences).setBaseFontSize(16)
        GoatReadingPreferences.shared.setSystemTextSize(.accessibility3)
        let expected = GoatDynamicTypeMetrics(dynamicTypeSize: .accessibility3).pointSize(12)
        XCTAssertGreaterThan(expected, 18)
        XCTAssertEqual(ThreadWorkLogMetrics.detailFont, .system(size: expected, design: .monospaced))
    }

    // MARK: - Nine locales

    func testSettingsTextIsTranslatedInEveryLocale() {
        let expected: [GoatSupportedLocale: String] = [
            .en: "Not signed in", .ko: "로그인 안 됨",
        ]
        for locale in GoatSupportedLocale.allCases {
            let text = SettingsL10n.pair(en: "Not signed in", ko: "로그인 안 됨", locale: Locale(identifier: locale.rawValue))
            if let fixed = expected[locale] { XCTAssertEqual(text, fixed) } else { XCTAssertNotEqual(text, "Not signed in", locale.rawValue) }
        }
    }

    func testNotesTextIsTranslatedInEveryLocale() {
        for locale in GoatSupportedLocale.allCases where locale != .en {
            let identifier = Locale(identifier: locale.rawValue)
            XCTAssertNotEqual(NotesL10n.syncing(locale: identifier), "Syncing…", locale.rawValue)
            XCTAssertNotEqual(NotesL10n.noteFileUnavailable(locale: identifier), "This file is not in your notes.", locale.rawValue)
            XCTAssertNotEqual(NotesL10n.runState("needs_input", locale: identifier), "Needs you", locale.rawValue)
        }
        XCTAssertEqual(NotesL10n.syncing(locale: Locale(identifier: "ko")), "동기화 중…")
    }

    func testANameKeepsItsPlaceInTranslatedText() {
        func text(_ name: String, _ locale: String) -> String {
            SettingsL10n.pair(en: "Clear cache for \(name)?", ko: "\(name) 캐시를 지울까요?", locale: Locale(identifier: locale))
        }
        XCTAssertEqual(text("Mac", "en"), "Clear cache for Mac?")
        XCTAssertEqual(text("Mac", "ko"), "Mac 캐시를 지울까요?")
        XCTAssertEqual(text("Mac", "de"), "Cache für Mac leeren?")
        XCTAssertEqual(text("100%1$@ %@", "de"), "Cache für 100%1$@ %@ leeren?", "a name is never read as a format")
    }

    /// Every literal passed to the two helpers has an entry, so changing the English without the catalog fails here.
    func testEverySourceTextInTheCodeHasACatalogEntry() throws {
        let sources = Self.root.appendingPathComponent("Sources")
        let data = try Data(contentsOf: Self.root.appendingPathComponent("Resources/Localizable.xcstrings"))
        let catalog = try XCTUnwrap((JSONSerialization.jsonObject(with: data) as? [String: Any])?["strings"] as? [String: Any])
        let literal = #""((?:[^"\\]|\\.)*)""#
        let settings = try NSRegularExpression(pattern: #"SettingsL10n\.pair\(\s*en:\s*"# + literal)
        let notes = try NSRegularExpression(pattern: #"\btext\(\s*"# + literal)
        let value = try NSRegularExpression(pattern: #"\\\([^)]*\)"#)
        var checked = 0
        for case let file as URL in try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        where file.pathExtension == "swift" {
            let code = try String(contentsOf: file, encoding: .utf8)
            let pattern = file.lastPathComponent == "NotesL10n+Build22.swift" ? notes : settings
            for match in pattern.matches(in: code, range: NSRange(code.startIndex..., in: code)) {
                var text = String(code[try XCTUnwrap(Range(match.range(at: 1), in: code))])
                var count = 0
                while let found = value.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
                      let range = Range(found.range, in: text) {
                    count += 1
                    text.replaceSubrange(range, with: "%\(count)$@")
                }
                XCTAssertNotNil(catalog["source:" + text], "\(file.lastPathComponent): \(text)")
                checked += 1
            }
        }
        XCTAssertGreaterThan(checked, 150)
    }

    /// English held in a constant takes the other overload.
    func testTextHeldInAConstantIsTranslatedToo() {
        let german = Locale(identifier: "de")
        let caches = "Environment caches"
        XCTAssertNotEqual(SettingsL10n.pair(en: caches, ko: "환경 캐시", locale: german), caches)
        XCTAssertNotEqual(CrashLogCopy.footer(locale: german), CrashLogCopy.footer)
        let unknown = "Not in the catalog"
        XCTAssertEqual(SettingsL10n.pair(en: unknown, ko: "없음", locale: german), unknown)
        XCTAssertEqual(SettingsL10n.pair(en: unknown, ko: "없음", locale: Locale(identifier: "ko")), "없음")
    }

    // MARK: - GenUI budget across folds

    /// The ninth card stays code inside a fold too. A code block and a card differ in height, so the fold is compared with
    /// one whose fence never was a card.
    func testAFoldDoesNotStartANewCardBudget() {
        func fence(_ info: String, _ id: Int) -> String {
            "~~~\(info)\n{\"version\":1,\"cardId\":\"c\(id)\",\"root\":{\"type\":\"text\",\"id\":\"t\",\"text\":\"x\"}}\n~~~\n\n"
        }
        func reply(cards: Int, fold: String) -> String {
            (0..<cards).map { fence("genui", $0) }.joined() + "<details open>\n<summary>More</summary>\n\n" + fence(fold, 99) + "</details>\n"
        }
        let actions = GenUiHostActions()
        XCTAssertNotEqual(
            Self.height(reply(cards: 7, fold: "genui"), host: actions), Self.height(reply(cards: 7, fold: "genuix"), host: actions),
            "the eighth card is drawn in the fold"
        )
        XCTAssertEqual(
            Self.height(reply(cards: 8, fold: "genui"), host: actions), Self.height(reply(cards: 8, fold: "genuix"), host: actions),
            "the ninth card is not"
        )
    }

    func testAFoldIsChargedForItsCardsAndBytes() throws {
        func card(_ size: Int) -> String { "~~~genui\n" + String(repeating: "x", count: size) + "\n~~~\n\n" }
        func fold(_ body: String) -> String { "<details>\n<summary>More</summary>\n\n" + body + "</details>\n\n" }
        func plan(_ markdown: String, open: Bool = false) -> (GenUiBlockPlan, [MarkdownBlock]) {
            let blocks = MarkdownBlockParser.parse(markdown)
            return (GenUiBlockPlan(blocks: blocks, lastBlockOpen: open), blocks)
        }
        // Three cards before the fold, two in it: the fold starts with five left and leaves three.
        let (counted, blocks) = plan(String(repeating: card(10), count: 3) + fold(card(10) + card(10)) + String(repeating: card(10), count: 4))
        let foldID = try XCTUnwrap(blocks.first { if case .details = $0 { true } else { false } }?.id)
        XCTAssertEqual(counted.foldBudgets[foldID]?.cards, 5)
        XCTAssertEqual(counted.cards.count, 8)
        XCTAssertEqual(blocks.filter { counted.cards[$0.id] != nil }.count, 6)
        // Bytes are shared the same way.
        XCTAssertEqual(plan(fold(card(200_000)) + card(200_000)).0.cards.count, 1)
        // A fold without cards spends nothing.
        XCTAssertEqual(plan(fold("Text\n\n") + card(10)).0.remaining.cards, 7)
        // A fence still arriving inside the fold is the open one.
        let open = plan(card(10) + "<details>\n<summary>More</summary>\n\n~~~genui\n{", open: true).0
        XCTAssertEqual(open.cards.values.filter(\.isFinal).count, 1)
        XCTAssertEqual(open.cards.values.filter { !$0.isFinal }.count, 1)
    }

    // MARK: - Helpers

    private static let root = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()

    /// A layout at 20 pt in which every character is half its size wide and 0.7 of it tall.
    private static func layout(_ tex: String) throws -> NativeMathBox {
        NativeMathLayout.layout(try NativeMathParser.parse(tex), size: 20) { text, size, _ in
            NativeMathMetrics(width: CGFloat(text.count) * size / 2, ascent: size * 0.7, descent: 0)
        }
    }

    private static func run(_ text: String, _ box: NativeMathBox) throws -> (size: CGFloat, x: CGFloat, baseline: CGFloat) {
        try XCTUnwrap(box.drawings.compactMap {
            if case .text(text, _, let size, let x, let baseline) = $0 { (size, x, baseline) } else { nil }
        }.first, text)
    }

    /// The runs of a formula in drawing order.
    private static func texts(_ tex: String) throws -> [String] {
        try layout(tex).drawings.compactMap { if case .text(let text, _, _, _, _) = $0 { text } else { nil } }
    }

    private static func size(_ text: String, _ box: NativeMathBox) throws -> CGFloat { try run(text, box).size }
    private static func x(_ text: String, _ box: NativeMathBox) throws -> CGFloat { try run(text, box).x }
    private static func baseline(_ text: String, _ box: NativeMathBox) throws -> CGFloat { try run(text, box).baseline }

    private static func height(_ markdown: String, host: GenUiHostActions? = nil) -> CGFloat {
        let view = ThreadMarkdownRendererView(markdown: markdown).environment(\.genUiHost, host).frame(width: 350)
        #if canImport(UIKit)
        return UIHostingController(rootView: view).sizeThatFits(in: CGSize(width: 350, height: CGFloat.greatestFiniteMagnitude)).height
        #else
        return NSHostingView(rootView: view).fittingSize.height
        #endif
    }
}
