import CoreGraphics
import CoreText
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

    // MARK: - Inline layout

    func testLimitsStandBesideTheirOperatorInALineOfText() throws {
        for tex in [#"\sum_{i}^{n}"#, #"\prod_{i}^{n}"#, #"\sum\limits_{i}^{n}"#] {
            let inline = try Self.layout(tex, display: false), display = try Self.layout(tex, display: true)
            let sign = tex.contains("prod") ? "\u{220F}" : "\u{2211}"
            let edge = try Self.run(sign, inline).x + (try Self.run(sign, inline).size) / 2
            XCTAssertGreaterThanOrEqual(try Self.run("i", inline).x, edge, tex)
            XCTAssertGreaterThanOrEqual(try Self.run("n", inline).x, edge, tex)
            XCTAssertLessThan(try Self.run("i", display).x, try Self.run(sign, display).x + (try Self.run(sign, display).size) / 2, tex)
            XCTAssertLessThan(inline.height, display.height - 10, tex)
        }
        let limit = try Self.layout(#"\lim_{x} f"#, display: false)
        XCTAssertGreaterThanOrEqual(try Self.run("x", limit).x, 30, "after the three letters of lim")
        XCTAssertLessThan(try Self.run("x", limit).x, try Self.run("f", limit).x)
        XCTAssertLessThan(try Self.layout(#"\frac{a}{b}"#, display: false).height, try Self.layout(#"\frac{a}{b}"#, display: true).height)
    }

    /// What "\overset" and a brace put over or under their body stays there in a line of text.
    func testStackedMarksStayStackedInALineOfText() throws {
        let overset = try Self.layout(#"\overset{a}{b}"#, display: false)
        XCTAssertLessThan(try Self.run("a", overset).baseline, (try Self.run("b", overset).baseline) - 10)
        let brace = try Self.layout(#"\underbrace{x}_{n}"#, display: false)
        XCTAssertGreaterThan(try Self.run("n", brace).baseline, 10)
        XCTAssertLessThan(try Self.run("n", brace).x, 10)
    }

    func testALongFormulaIsCutAfterItsOuterOperators() throws {
        let tex = #"a + b = \frac{c + d}{e} + f"#
        let node = try NativeMathParser.parse(tex)
        let whole = NativeMathLayout.inlinePieces(node, size: 20, unbrokenWidth: 1_000, measure: Self.measure)
        let pieces = NativeMathLayout.inlinePieces(node, size: 20, unbrokenWidth: 50, measure: Self.measure)
        XCTAssertEqual(whole.count, 1)
        XCTAssertEqual(pieces.map(Self.texts), [["a", "+"], ["b", "="], ["c", "+", "d", "e", "+"], ["f"]])
        XCTAssertEqual(pieces.reduce(0) { $0 + $1.width }, whole[0].width, accuracy: 0.01, "cutting changes no spacing")
        let matrix = try NativeMathParser.parse(#"\begin{matrix} a + b & c + d \end{matrix}"#)
        XCTAssertEqual(NativeMathLayout.inlinePieces(matrix, size: 20, unbrokenWidth: 10, measure: Self.measure).count, 1)
    }

    // MARK: - Attachments

    func testAFormulaStandsOnTheBaseline() throws {
        for tex in ["x", "x_i", #"\frac{a}{b}"#, #"\sum_{i=1}^{n} x_i"#] {
            let box = try XCTUnwrap(NativeInlineMath.boxes(tex, size: 16, unbrokenWidth: 1_000).first)
            let bounds = try XCTUnwrap(Self.attachments(Self.attributed(tex)).first).bounds
            XCTAssertEqual(bounds.minY, -ceil(box.descent + 1), tex)
            XCTAssertEqual(bounds.maxY, ceil(box.ascent + 1), tex)
        }
        // A letter alone makes no line taller.
        let plain = Self.lines(NSAttributedString(string: "Mean a", attributes: [.font: Self.font]), width: 300)
        let letter = Self.lines(Self.sentence("Mean ", "a", ""), width: 300)
        XCTAssertEqual(letter[0].height, plain[0].height, accuracy: 0.5)
    }

    /// The bottom row of the ink of "n" is the baseline of the image.
    func testTheInkOfALetterEndsAtTheBaseline() throws {
        let piece = try XCTUnwrap(NativeInlineMath.pieces("n", size: 40, color: CGColor(gray: 0, alpha: 1))?.first)
        let rows = try Self.inkRows(XCTUnwrap(piece.image()))
        let baseline = (piece.size.height - piece.descent) * NativeInlineMath.imageScale
        XCTAssertEqual(CGFloat(rows.upperBound + 1), baseline, accuracy: 3)
    }

    func testLinesAroundAFormulaDoNotOverlap() throws {
        let tex = #"\frac{\sum_{i=1}^{n} x_i}{\sqrt{n}}"#
        let text = NSMutableAttributedString(string: "One line of text above it all and ", attributes: [.font: Self.font])
        text.append(Self.attributed(tex))
        text.append(NSAttributedString(string: " then more words that fill the line under the formula", attributes: [.font: Self.font]))
        let lines = Self.lines(text, width: 180)
        XCTAssertGreaterThan(lines.count, 2)
        for (upper, lower) in zip(lines, lines.dropFirst()) { XCTAssertGreaterThanOrEqual(lower.minY, upper.maxY - 0.5) }
        let height = try XCTUnwrap(Self.attachments(text).first).bounds.height
        XCTAssertTrue(lines.contains { $0.height >= height }, "the line has room for the whole formula")
    }

    func testALongFormulaWrapsAndAWideOneShrinks() throws {
        let long = Self.attributed(#"y = a + b + c + d + e + f + g + h + i + j + k + l + m + n"#)
        XCTAssertGreaterThan(Self.attachments(long).count, 5)
        let lines = Self.lines(long, width: 120)
        XCTAssertGreaterThan(lines.count, 1)
        XCTAssertTrue(lines.allSatisfy { $0.maxX <= 121 }, "\(lines)")

        let wide = Self.attributed(#"\begin{matrix} aaaaaaa & bbbbbbb & ccccccc \end{matrix}"#)
        let attachment = try XCTUnwrap(Self.attachments(wide).first)
        XCTAssertGreaterThan(attachment.bounds.width, 120)
        let line = CGRect(x: 0, y: 0, width: 100, height: 20)
        let fitted = attachment.attachmentBounds(for: nil, proposedLineFragment: line, glyphPosition: .zero, characterIndex: 0)
        XCTAssertEqual(fitted.width, 100, accuracy: 0.01)
        XCTAssertEqual(fitted.height / attachment.bounds.height, 100 / attachment.bounds.width, accuracy: 0.01)
        XCTAssertEqual(fitted.minY / attachment.bounds.minY, 100 / attachment.bounds.width, accuracy: 0.01)
        // Its image is drawn at the size it is shown, and the attachment keeps none.
        XCTAssertNil(attachment.image)
        let drawn = try XCTUnwrap(attachment.image(forBounds: fitted, textContainer: nil, characterIndex: 0))
        XCTAssertEqual(drawn.size.width, 100, accuracy: 0.5)
        XCTAssertEqual(drawn.size.height, fitted.height, accuracy: 0.5)
    }

    /// Half a kilobyte of LaTeX once made an image of 76 MB, and a message can hold many.
    func testAHugeFormulaShowsItsSource() {
        let wide = #"\text{"# + String(repeating: "W", count: 90) + "}"
        let tall = #"\begin{matrix}"# + Array(repeating: "x", count: 12).joined(separator: #"\\"#) + #"\end{matrix}"#
        let huge = #"\begin{matrix}"# + ([wide] + Array(repeating: tall, count: 6)).joined(separator: #"\\"#) + #"\end{matrix}"#
        XCTAssertNotNil(NativeMathFormula.make(huge, size: 16), "a display formula scrolls")
        XCTAssertTrue(NativeInlineMath.boxes(huge, size: 16, unbrokenWidth: 160).isEmpty)
        XCTAssertFalse(NativeInlineMath.boxes(tall, size: 16, unbrokenWidth: 160).isEmpty)
    }

    /// A piece that cannot be cut shrinks to the line, but not until nobody can read it.
    func testAFormulaTooWideToReadShowsItsSource() {
        func bracketed(_ terms: Int) -> String { #"\left( "# + (1...terms).map { "a_{\($0)}" }.joined(separator: " + ") + #" \right)"# }
        XCTAssertFalse(NativeInlineMath.boxes(bracketed(15), size: 16, unbrokenWidth: 160).isEmpty)
        XCTAssertTrue(NativeInlineMath.boxes(bracketed(60), size: 16, unbrokenWidth: 160).isEmpty)
        XCTAssertTrue(NativeInlineMath.boxes(#"\text{"# + String(repeating: "long words ", count: 45) + "}", size: 16, unbrokenWidth: 160).isEmpty)
        // Without the brackets the same sum wraps.
        let open = (1...60).map { "a_{\($0)}" }.joined(separator: " + ")
        XCTAssertGreaterThan(NativeInlineMath.boxes(open, size: 16, unbrokenWidth: 160).count, 50)
    }

    /// The line fragment TextKit proposes includes the indents of a list or a quote.
    func testAWideFormulaStaysInsideAnIndentedLine() throws {
        let style = NSMutableParagraphStyle()
        style.firstLineHeadIndent = 10
        style.headIndent = 24
        style.tailIndent = -10
        let text = NSMutableAttributedString(attributedString: Self.attributed(#"\begin{matrix} aaaaaaa & bbbbbbb & ccccccc \end{matrix}"#))
        text.addAttribute(.paragraphStyle, value: style, range: NSRange(location: 0, length: text.length))
        #if canImport(UIKit)
        // TextKit 1. On macOS it sizes only attachments that hold an image.
        let storage = NSTextStorage(attributedString: text), manager = NSLayoutManager()
        let first = NSTextContainer(size: CGSize(width: 120, height: 10_000))
        first.lineFragmentPadding = 0
        manager.addTextContainer(first)
        storage.addLayoutManager(manager)
        manager.ensureLayout(for: first)
        XCTAssertGreaterThan(manager.attachmentSize(forGlyphAt: 0).width, 50)
        XCTAssertLessThanOrEqual(manager.location(forGlyphAt: 0).x + manager.attachmentSize(forGlyphAt: 0).width, 110.5)
        #endif

        // TextKit 2
        let content = NSTextContentStorage(), layout = NSTextLayoutManager()
        let second = NSTextContainer(size: CGSize(width: 120, height: 10_000))
        second.lineFragmentPadding = 0
        layout.textContainer = second
        content.addTextLayoutManager(layout)
        content.attributedString = text
        layout.ensureLayout(for: layout.documentRange)
        let fragment = try XCTUnwrap(layout.textLayoutFragment(for: layout.documentRange.location))
        let frame = fragment.frameForTextAttachment(at: layout.documentRange.location)
        XCTAssertGreaterThan(frame.width, 50)
        XCTAssertLessThanOrEqual(fragment.layoutFragmentFrame.minX + frame.maxX, 110.5)
    }

    func testSpaceAfterTheLastOperatorKeepsTheFormula() {
        for tail in [" = {}", #" = \quad"#] {
            let boxes = NativeInlineMath.boxes("y = a + b + c + d + e + f + g + h + i + j" + tail, size: 16, unbrokenWidth: 160)
            XCTAssertGreaterThan(boxes.count, 5, tail)
            XCTAssertTrue(boxes.allSatisfy { !$0.drawings.isEmpty }, tail)
        }
    }

    func testAFormulaFollowsTheTextSizeAndColor() throws {
        let small = try XCTUnwrap(Self.attachments(Self.attributed(#"\frac{a}{b}"#)).first).bounds
        let large = try XCTUnwrap(Self.attachments(Self.attributed(#"\frac{a}{b}"#, size: 32)).first).bounds
        XCTAssertEqual(large.height / small.height, 2, accuracy: 0.25)
        let white = try XCTUnwrap(NativeInlineMath.pieces("x", size: 16, color: CGColor(red: 1, green: 1, blue: 1, alpha: 1))?.first)
        let black = try XCTUnwrap(NativeInlineMath.pieces("x", size: 16, color: CGColor(red: 0, green: 0, blue: 0, alpha: 1))?.first)
        XCTAssertGreaterThan(try Self.brightest(XCTUnwrap(white.image())), 240)
        XCTAssertLessThan(try Self.brightest(XCTUnwrap(black.image())), 15)
    }

    /// The setting is read before the cache, so turning it back on sets the formula again.
    func testRenderMathOffAndUnsupportedLatexShowTheSource() {
        let model = SettingsAppearancePageModel(preferences: preferences)
        func isSource(_ tex: String) -> Bool { Self.attributed(tex).string == "\u{00A0}\(tex)\u{00A0}" }
        XCTAssertFalse(isSource("x^2"))
        model.setMathRenderingEnabled(false)
        XCTAssertTrue(isSource("x^2"))
        XCTAssertNil(NativeInlineMath.text("x^2", size: 16, color: .black))
        model.setMathRenderingEnabled(true)
        XCTAssertFalse(isSource("x^2"))
        XCTAssertTrue(isSource(#"\unknown{x}"#))
        let chip = Self.attributed(#"\unknown{x}"#).attributes(at: 0, effectiveRange: nil)
        XCTAssertNotNil(chip[.backgroundColor])
        XCTAssertNotNil(chip[.paragraphStyle])
        XCTAssertEqual(Self.attributed("\\unknown\n{x}").string, "\u{00A0}\\unknown {x}\u{00A0}", "the paragraph goes on")
    }

    func testCopyWritesEachFormulaOnce() throws {
        let long = #"y = a + b + c + d + e + f + g + h + i + j"#
        let text = NSMutableAttributedString(attributedString: Self.sentence("If ", long, " and "))
        text.append(Self.attributed("x"))
        text.append(Self.attributed("x"))
        XCTAssertGreaterThan(Self.attachments(text).count, 4)
        let all = NSRange(location: 0, length: text.length)
        XCTAssertEqual(NativeInlineMathAttachment.writingFormulas(in: text, range: all)?.string, "If $\(long)$ and $x$$x$")
        // A selection that starts inside a formula still has its source.
        let tail = NSRange(location: 5, length: text.length - 5)
        XCTAssertEqual(NativeInlineMathAttachment.writingFormulas(in: text, range: tail)?.string, "$\(long)$ and $x$$x$")
        XCTAssertNil(NativeInlineMathAttachment.writingFormulas(in: text, range: NSRange(location: 0, length: 3)))
        let one = Self.attributed("x"), two = Self.sentence("", "x", "")
        (two as? NSMutableAttributedString)?.append(one)
        XCTAssertEqual(Self.lines(two, width: 300)[0].width, Self.lines(one, width: 300)[0].width * 2, accuracy: 0.5, "both are drawn")
    }

    /// iOS reads nothing for an attachment, so the text views write the formulas out.
    func testAFormulaIsReadOnce() {
        let text = Self.sentence("If ", #"y = a + b + c + d + e + f + g + h + i + j"#, " holds")
        let read = NativeInlineMathAttachment.writingFormulas(in: text, range: NSRange(location: 0, length: text.length), as: NativeInlineMath.spoken)
        XCTAssertEqual(read?.string, "If \(NativeInlineMath.spoken("y = a + b + c + d + e + f + g + h + i + j")) holds")
        #if canImport(UIKit)
        for view in [GoatSelectableProseUITextView(), NativeInlineMathTextView()] {
            view.attributedText = text
            XCTAssertEqual(view.accessibilityValue, read?.string)
        }
        #endif
    }

    /// A text view compares strings before it sets one, and setting one drops the selection.
    func testTheSameTextBuiltTwiceIsEqual() {
        XCTAssertEqual(Self.attributed("a + b"), Self.attributed("a + b"))
        XCTAssertNotEqual(Self.attributed("a + b"), Self.attributed("a + c"))
        XCTAssertNotEqual(Self.attributed("a + b"), Self.attributed("a + b", size: 20))
    }

    #if canImport(UIKit)
    func testTheFeedTextViewLaysOutAndCopiesAFormula() throws {
        let view = GoatSelectableProseUITextView()
        view.isScrollEnabled = false
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        let plain = NSAttributedString(string: "Mean a here", attributes: [.font: Self.font])
        view.attributedText = plain
        let line = view.sizeThatFits(CGSize(width: 300, height: CGFloat.greatestFiniteMagnitude)).height
        view.attributedText = Self.sentence("Mean ", #"\frac{a}{b}"#, " here")
        XCTAssertGreaterThan(view.sizeThatFits(CGSize(width: 300, height: CGFloat.greatestFiniteMagnitude)).height, line + 3)
        XCTAssertNotNil(view.textLayoutManager, "still TextKit 2")
        view.attributedText = Self.attributed(#"y = a + b + c + d + e + f + g + h + i + j + k + l + m + n"#)
        XCTAssertGreaterThan(view.sizeThatFits(CGSize(width: 120, height: CGFloat.greatestFiniteMagnitude)).height, line * 1.8, "wraps")

        let text = Self.sentence("Mean ", #"\frac{a}{b}"#, " here")
        let item = try XCTUnwrap(NativeInlineMathAttachment.pasteboardItem(for: text, range: NSRange(location: 0, length: text.length)))
        XCTAssertEqual(item["public.utf8-plain-text"] as? String, #"Mean $\frac{a}{b}$ here"#)
        XCTAssertNotNil(item["public.rtf"])
        XCTAssertNil(NativeInlineMathAttachment.pasteboardItem(for: text, range: NSRange(location: 0, length: 4)))
        XCTAssertNil(NativeInlineMathAttachment.pasteboardItem(for: text, range: NSRange(location: 0, length: 400)))

        // Copy itself. Reading the text back would ask for permission; UIKit's own copy adds attachment types.
        for view in [view, NativeInlineMathTextView()] {
            view.attributedText = text
            view.selectedRange = NSRange(location: 0, length: text.length)
            let before = UIPasteboard.general.changeCount
            view.copy(nil)
            XCTAssertGreaterThan(UIPasteboard.general.changeCount, before)
            XCTAssertEqual(Set(UIPasteboard.general.types), ["public.utf8-plain-text", "public.rtf"])
        }
    }

    /// The live cell is as tall as its formula and no taller than SwiftUI text makes it; a wide formula stays in its column.
    func testALiveTableCellHasExactLines() throws {
        func height(_ source: String, live: Bool = true) -> CGFloat {
            let cell = NativeInlineMathCellText(source: source, spans: nil, fontSize: 14, width: 200, canOpenFeedFile: true)
                .environment(\.threadFeedStaticRendering, !live).frame(width: 200)
            return UIHostingController(rootView: cell).sizeThatFits(in: CGSize(width: 200, height: 2_000)).height
        }
        let formula = try XCTUnwrap(NativeInlineMath.pieces(#"\frac{a}{b}"#, size: 14, color: CGColor(gray: 0, alpha: 1))?.first).size.height
        XCTAssertGreaterThanOrEqual(height(#"$\frac{a}{b}$"#), formula)
        XCTAssertLessThanOrEqual(height(#"$\frac{a}{b}$"#), formula + 4)
        XCTAssertEqual(height("$x$"), height("x"), accuracy: 1.5, "a letter keeps the height of a line")

        let view = NativeInlineMathTextView()
        view.isScrollEnabled = false
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.attributedText = Self.attributed(#"\begin{matrix} aaaaaaa & bbbbbbb & ccccccc \end{matrix}"#)
        view.frame = CGRect(x: 0, y: 0, width: 100, height: 100)
        view.layoutIfNeeded()
        let layout = try XCTUnwrap(view.textLayoutManager)
        layout.ensureLayout(for: layout.documentRange)
        XCTAssertLessThanOrEqual(layout.usageBoundsForTextContainer.maxX, 100.5)
        XCTAssertGreaterThan(layout.usageBoundsForTextContainer.width, 50)
    }

    /// A paragraph with a link is drawn by its own text view.
    func testAParagraphWithALinkSetsItsFormula() {
        let spans: [MarkdownInlineSpan] = [.text("See "), .inlineMath("x^2"), .link(label: "docs", urlString: "https://goat.si")]
        let palette = GoatColorPalette.light
        let text = ThreadMarkdownInlineAttachments.buildSingleParagraphUIAttributedString(
            from: spans, font: ThreadSelectableFontSpec(size: 16, bold: false), menuLinks: [], palette: palette, baseColor: .black,
            inlineCodeBackground: .gray, chipBackground: .gray, lineSpacing: 2, canOpenFeedFile: true, canOpenFeedMedia: false
        )
        XCTAssertEqual(Self.attachments(text).map(\.latex), ["x^2"])
    }
    #endif

    // MARK: - SwiftUI text

    func testATableCellSetsItsFormula() throws {
        func cell(_ source: String, width: CGFloat = 200) throws -> Sheet {
            try Self.sheet(NativeInlineMathCellText(source: source, spans: nil, fontSize: 14, width: width, canOpenFeedFile: true), width: 220)
        }
        let line = try cell("Mean a").height
        XCTAssertGreaterThan(try cell(#"Mean $\frac{a}{b}$"#).height, line + 2)
        XCTAssertEqual(try cell(#"Mean $\unknown{x}$"#).height, line, accuracy: 3)
        let narrow = try XCTUnwrap(try cell(#"$\begin{matrix} aaaaaa & bbbbbb & cccccc \end{matrix}$"#, width: 80).inkColumns)
        XCTAssertLessThanOrEqual(narrow.count, 164, "shrunk to the column")
    }

    func testTheInkFollowsLightAndDark() throws {
        func darkest(_ palette: GoatColorPalette) throws -> UInt8 {
            let sheet = try Self.render(#"$\alpha\beta$"#, palette: palette)
            return try XCTUnwrap(stride(from: 0, to: sheet.pixels.count, by: 4).map { sheet.pixels[$0] }.min())
        }
        XCTAssertLessThan(try darkest(.light), 80)
        XCTAssertGreaterThan(try darkest(.dark), 180, "light ink on the white sheet")
    }

    func testTheSizeAndWeightOfASystemFontAreKnown() {
        func spec(_ font: Font) -> ThreadSelectableFontSpec { ThreadInlineMarkdownRenderer.systemFontSpec(of: font) }
        XCTAssertEqual(spec(.system(size: 21, weight: .bold)), ThreadSelectableFontSpec(size: 21, bold: true))
        XCTAssertEqual(spec(.system(size: 15, weight: .semibold)), ThreadSelectableFontSpec(size: 15, bold: false, isSemibold: true))
        XCTAssertEqual(spec(.system(size: 16.5)), ThreadSelectableFontSpec(size: 16.5, bold: false))
        XCTAssertEqual(spec(ThreadRNFeedStyle.bodyFont).size, ThreadRNFeedStyle.bodyFontSize)
        XCTAssertEqual(spec(.callout).size, ThreadRNFeedStyle.bodyFontSize)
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

    /// The letters Unicode already had are not in the mathematical alphabets.
    func testMathematicalAlphabets() throws {
        XCTAssertEqual(try Self.texts(#"\mathcal{LAx1}"#), ["\u{2112}", "\u{1D49C}", "\u{1D4CD}", "1"])
        XCTAssertEqual(try Self.texts(#"\mathscr{FZ}"#), ["\u{2131}", "\u{1D4B5}"])
        XCTAssertEqual(try Self.texts(#"\mathfrak{gHZ}"#), ["\u{1D524}", "\u{210C}", "\u{2128}"])
        XCTAssertEqual(try Self.texts(#"\mathcal L x"#), ["\u{2112}", "x"], "only its argument")
        for command in ["mathcal", "mathfrak"] {
            for letter in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz" {
                let text = try XCTUnwrap(try Self.texts("\\\(command){\(letter)}").first)
                let runs = CTLineGetGlyphRuns(NativeMathFont.line(text, size: 18, style: .upright)) as? [CTRun] ?? []
                for run in runs {
                    let attributes = CTRunGetAttributes(run) as NSDictionary
                    let font = attributes[kCTFontAttributeName as String] as! CTFont
                    XCTAssertFalse((CTFontCopyPostScriptName(font) as String).contains("LastResort"), "\(command) \(letter)")
                }
            }
        }
    }

    func testTheNewConstructsAreDrawn() throws {
        func rules(_ tex: String) throws -> Int {
            try Self.layout(tex).drawings.filter { if case .rule = $0 { true } else { false } }.count
        }
        let binomial = try Self.layout(#"\binom{n}{k}"#)
        XCTAssertEqual(try rules(#"\binom{n}{k}"#), 0, "no bar")
        XCTAssertLessThan(try Self.run("n", binomial).baseline, try Self.run("k", binomial).baseline)
        XCTAssertEqual(try Self.run("n", binomial).x, try Self.run("k", binomial).x, accuracy: 0.01)
        XCTAssertEqual(try rules(#"\boxed{x}"#), 4)

        let under = try Self.layout(#"\underbrace{a + b}_{n}"#), over = try Self.layout(#"\overbrace{a + b}^{n}"#)
        XCTAssertGreaterThan(try Self.run("n", under).baseline, 15)
        XCTAssertLessThan(try Self.run("n", over).baseline, -15)
        XCTAssertTrue(under.drawings.contains { if case .brace(let rect, false, _) = $0 { rect.minY > 0 } else { false } })
        XCTAssertTrue(over.drawings.contains { if case .brace(let rect, true, _) = $0 { rect.maxY < 0 } else { false } })

        XCTAssertEqual(try Self.texts(#"a \tag{1}"#), ["a", "(1)"])
        XCTAssertEqual(try Self.texts(#"a \tag*{A}"#), ["a", "A"])
        let gathered = try Self.layout(#"\begin{gathered} aaa \\ b \end{gathered}"#)
        XCTAssertEqual(try Self.run("b", gathered).x, 10, accuracy: 0.01, "centered under three letters")
        // A relation with a mark over it keeps its spaces.
        let marked = try Self.layout(#"a \overset{!}{=} b"#)
        XCTAssertGreaterThan(try Self.run("=", marked).x, 13)
    }

    func testWordsOfOtherScriptsStayTogether() throws {
        XCTAssertEqual(try Self.texts("평균  속도 = 거리"), ["평균 속도", "=", "거리"])
        XCTAssertEqual(try Self.texts(#"\alpha값"#), ["\u{03B1}", "값"], "a command name ends at the last ASCII letter")
        XCTAssertEqual(try Self.texts("점수2"), ["점수", "2"])
        XCTAssertEqual(try Self.texts("x한y"), ["x", "한", "y"])
        XCTAssertEqual(try Self.texts("αβ"), ["α", "β"], "two variables")
        let node = try NativeMathParser.parse("xαΩ한")
        XCTAssertEqual(node, .row([
            .run("x", .italic, .ordinary), .run("α", .italic, .ordinary), .run("Ω", .upright, .ordinary), .run("한", .upright, .ordinary),
        ]))
        XCTAssertEqual(try NativeMathParser.parse("x ≤ y"), try NativeMathParser.parse(#"x \le y"#))
        let sub = try Self.layout("v_{평균}")
        XCTAssertGreaterThan(try Self.run("평균", sub).baseline, 0)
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

    private static let font = ThreadMarkdownPlatformFont.systemFont(ofSize: 16)

    private static func attributed(_ tex: String, size: CGFloat = 16) -> NSAttributedString {
        NativeInlineMathAttachment.attributedString(
            for: tex, font: .systemFont(ofSize: size), color: .black, sourceFont: .monospacedSystemFont(ofSize: 14, weight: .regular),
            sourceColor: .black, sourceBackground: .gray, attributes: [.paragraphStyle: NSParagraphStyle.default]
        )
    }

    private static func sentence(_ before: String, _ tex: String, _ after: String) -> NSAttributedString {
        let text = NSMutableAttributedString(string: before, attributes: [.font: font])
        text.append(attributed(tex))
        text.append(NSAttributedString(string: after, attributes: [.font: font]))
        return text
    }

    private static func attachments(_ text: NSAttributedString) -> [NativeInlineMathAttachment] {
        var found: [NativeInlineMathAttachment] = []
        text.enumerateAttribute(.attachment, in: NSRange(location: 0, length: text.length)) { value, _, _ in
            if let math = value as? NativeInlineMathAttachment { found.append(math) }
        }
        return found
    }

    /// The rectangles of the lines of a text in a container, from TextKit 2 as in the feed's text views.
    private static func lines(_ text: NSAttributedString, width: CGFloat) -> [CGRect] {
        let content = NSTextContentStorage(), layout = NSTextLayoutManager()
        let container = NSTextContainer(size: CGSize(width: width, height: 10_000))
        container.lineFragmentPadding = 0
        layout.textContainer = container
        content.addTextLayoutManager(layout)
        content.attributedString = text
        var lines: [CGRect] = []
        layout.enumerateTextLayoutFragments(from: nil, options: [.ensuresLayout]) { fragment in
            let origin = fragment.layoutFragmentFrame.origin
            lines += fragment.textLineFragments.map { $0.typographicBounds.offsetBy(dx: origin.x, dy: origin.y) }
            return true
        }
        return lines
    }

    private static func bytes(_ image: CGImage) throws -> [UInt8] {
        var pixels = [UInt8](repeating: 0, count: image.width * image.height * 4)
        try pixels.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(CGContext(
                data: buffer.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8, bytesPerRow: image.width * 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ))
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        }
        return pixels
    }

    /// Rows with opaque ink, counted from the top.
    private static func inkRows(_ image: CGImage) throws -> ClosedRange<Int> {
        let pixels = try bytes(image)
        let rows = stride(from: 3, to: pixels.count, by: 4).filter { pixels[$0] > 128 }.map { $0 / 4 / image.width }
        return try XCTUnwrap(rows.min())...XCTUnwrap(rows.max())
    }

    /// The largest red value among opaque pixels.
    private static func brightest(_ image: CGImage) throws -> UInt8 {
        let pixels = try bytes(image)
        return try XCTUnwrap(stride(from: 0, to: pixels.count, by: 4).filter { pixels[$0 + 3] > 250 }.map { pixels[$0] }.max())
    }

    /// Every character is half its size wide and 0.7 of it tall.
    private static func measure(_ text: String, _ size: CGFloat, _ style: NativeMathTextStyle) -> NativeMathMetrics {
        NativeMathMetrics(width: CGFloat(text.count) * size / 2, ascent: size * 0.7, descent: 0)
    }

    private static func layout(_ tex: String, display: Bool = true) throws -> NativeMathBox {
        NativeMathLayout.layout(try NativeMathParser.parse(tex), size: 20, display: display, measure: measure)
    }

    private static func texts(_ box: NativeMathBox) -> [String] {
        box.drawings.compactMap { if case .text(let text, _, _, _, _) = $0 { text } else { nil } }
    }

    private static func texts(_ tex: String) throws -> [String] { texts(try layout(tex)) }

    private static func run(_ text: String, _ box: NativeMathBox) throws -> (size: CGFloat, x: CGFloat, baseline: CGFloat) {
        try XCTUnwrap(box.drawings.compactMap {
            if case .text(text, _, let size, let x, let baseline) = $0 { (size, x, baseline) } else { nil }
        }.first, text)
    }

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
        try sheet(ThreadMarkdownRendererView(markdown: markdown), width: width, palette: palette)
    }

    private static func sheet(_ view: some View, width: CGFloat, palette: GoatColorPalette = .light) throws -> Sheet {
        let renderer = ImageRenderer(content: view
            .environment(\.goatPalette, palette)
            .environment(\.threadFeedStaticRendering, true)
            .frame(width: width, alignment: .leading)
            .background(Color.white))
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage)
        return Sheet(height: CGFloat(image.height) / 2, width: image.width, rows: image.height, pixels: try bytes(image))
    }

    /// Width in points of the dark ink of a one-line paragraph.
    private static func inkWidth(_ markdown: String) throws -> CGFloat {
        let columns = try XCTUnwrap(try render(markdown).inkColumns)
        return CGFloat(columns.count) / 2
    }
}
