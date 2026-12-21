import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

@MainActor
final class Build15SelectableMarkdownTests: XCTestCase {
    override func setUp() async throws {
        try await super.setUp()
        ThreadMarkdownProseGroupBuilder.resetCacheForTesting()
    }

    // MARK: - 1. Contiguous Prose Grouping

    func testConsecutiveProseBlocksCollapseIntoOneSegmentAndNonProseBlocksSplit() {
        let blocks: [MarkdownBlock] = [
            .heading(id: 0, level: 2, text: "Release Summary"),
            .paragraph(id: 1, text: "Opening paragraph with **bold** and `inline`."),
            .orderedList(id: 2, startIndex: 1, items: ["First ordered item", "Second ordered item"]),
            .nestedBulletList(id: 3, items: [
                MarkdownListItem(indentLevel: 0, text: "Top bullet"),
                MarkdownListItem(indentLevel: 1, text: "Nested bullet"),
            ]),
            .blockquote(id: 4, text: "Important caveat note"),
            .codeBlock(id: 5, language: "swift", code: "let x = 1"),
            .paragraph(id: 6, text: "After code paragraph"),
            .table(id: 7, headers: ["A", "B"], rows: [["1", "2"]]),
            .nestedOrderedList(id: 8, items: [
                MarkdownOrderedListItem(indentLevel: 0, number: 1, text: "Outer"),
                MarkdownOrderedListItem(indentLevel: 1, number: 0, text: "Inner bullet"),
            ]),
            .horizontalRule(id: 9),
            .paragraph(id: 10, text: "Closing line"),
        ]

        let segments = ThreadMarkdownProseGroupBuilder.group(blocks: blocks)
        XCTAssertEqual(segments.count, 7)

        guard case .proseGroup(_, let firstEntries) = segments[0] else {
            return XCTFail("Expected leading contiguous prose group")
        }
        XCTAssertEqual(firstEntries.count, 5, "heading + paragraph + orderedList + nestedBulletList + blockquote must collapse into 1 prose segment")

        guard case .block(.codeBlock(id: 5, _, _)) = segments[1] else {
            return XCTFail("Expected codeBlock to split prose")
        }
        guard case .proseGroup(_, let midEntries) = segments[2] else {
            return XCTFail("Expected paragraph after codeBlock to form its own prose segment")
        }
        XCTAssertEqual(midEntries.count, 1)

        guard case .block(.table(id: 7, _, _)) = segments[3] else {
            return XCTFail("Expected table to split prose")
        }
        guard case .proseGroup(_, let listEntries) = segments[4] else {
            return XCTFail("Expected nestedOrderedList between table and horizontalRule to form prose segment")
        }
        XCTAssertEqual(listEntries.count, 1)

        guard case .block(.horizontalRule(id: 9)) = segments[5] else {
            return XCTFail("Expected horizontalRule to split prose")
        }
        guard case .proseGroup(_, let tailEntries) = segments[6] else {
            return XCTFail("Expected trailing paragraph to form prose segment")
        }
        XCTAssertEqual(tailEntries.count, 1)
    }

    func testImageOnlyParagraphAndArtifactTemplateSplitProseGroupsCleanly() {
        let blocks: [MarkdownBlock] = [
            .paragraph(id: 0, text: "Intro prose"),
            .paragraph(id: 1, text: "![Screenshot](https://example.com/shot.png)"),
            .paragraph(
                id: 2,
                text: "Before template\n::artifact-template{artifact_kind=\"document\" display_name=\"Design Doc\" skill_directory=\"/skills/doc\" skill_name=\"artifact-template-doc\"}\nAfter template"
            ),
            .bulletList(id: 3, items: ["Follow-up bullet"]),
        ]

        let segments = ThreadMarkdownProseGroupBuilder.group(blocks: blocks)
        XCTAssertEqual(segments.count, 5)
        if case .proseGroup(_, let e0) = segments[0] {
            XCTAssertEqual(e0.count, 1)
        } else { XCTFail("Expected leading prose group") }
        if case .images(_, let imgs) = segments[1] {
            XCTAssertEqual(imgs.count, 1)
        } else { XCTFail("Expected image gallery segment") }
        if case .proseGroup(_, let e2) = segments[2] {
            XCTAssertEqual(e2.count, 1)
        } else { XCTFail("Expected pre-template markdown prose") }
        if case .artifactTemplate(_, let tpl) = segments[3] {
            XCTAssertEqual(tpl.displayName, "Design Doc")
        } else { XCTFail("Expected artifact template segment") }
        if case .proseGroup(_, let e4) = segments[4] {
            XCTAssertEqual(e4.count, 2, "Post-template prose + following bulletList must merge into one selectable prose segment")
        } else { XCTFail("Expected merged post-template prose group") }
    }

    // MARK: - 2. Continuous Selectable Attributed Text Across Ordered/Nested Lists, Links & Hanging Indents

    func testUnifiedAttributedOutputPreservesOrderHangingIndentsLinksAndBlockquoteStyle() throws {
        let blocks: [MarkdownBlock] = [
            .heading(id: 0, level: 2, text: "Build 15 Checklist"),
            .paragraph(id: 1, text: "See [release notes](https://goat.si/notes) and `ThreadMarkdownRenderer.swift`."),
            .nestedOrderedList(id: 2, items: [
                MarkdownOrderedListItem(indentLevel: 0, number: 1, text: "First step"),
                MarkdownOrderedListItem(indentLevel: 1, number: 0, text: "Nested detail with [thread](goat-thread://v1/thr_12345)"),
                MarkdownOrderedListItem(indentLevel: 0, number: 2, text: "Second step"),
            ]),
            .blockquote(id: 3, text: "Quoted verification note"),
        ]

        let segments = ThreadMarkdownProseGroupBuilder.group(blocks: blocks)
        XCTAssertEqual(segments.count, 1)
        guard case .proseGroup(_, let entries) = segments[0] else {
            return XCTFail("Expected single contiguous prose group")
        }

        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        let attr = built.attributedString
        let fullText = attr.string

        // Continuous text in exact document order across heading, paragraph, 1., nested bullet, 2., blockquote
        let headingRange = try XCTUnwrap(fullText.range(of: "Build 15 Checklist"))
        let paraRange = try XCTUnwrap(fullText.range(of: "release notes"))
        let item1Range = try XCTUnwrap(fullText.range(of: "1.\tFirst step"))
        let nestedRange = try XCTUnwrap(fullText.range(of: "◦\tNested detail"))
        let item2Range = try XCTUnwrap(fullText.range(of: "2.\tSecond step"))
        let quoteRange = try XCTUnwrap(fullText.range(of: "Quoted verification note"))

        XCTAssertLessThan(headingRange.lowerBound, paraRange.lowerBound)
        XCTAssertLessThan(paraRange.lowerBound, item1Range.lowerBound)
        XCTAssertLessThan(item1Range.lowerBound, nestedRange.lowerBound)
        XCTAssertLessThan(nestedRange.lowerBound, item2Range.lowerBound)
        XCTAssertLessThan(item2Range.lowerBound, quoteRange.lowerBound)

        // Verify web link URL attribute
        let webNSRange = NSRange(paraRange, in: fullText)
        let webLink = attr.attribute(.link, at: webNSRange.location, effectiveRange: nil) as? URL
        XCTAssertEqual(webLink?.absoluteString, "https://goat.si/notes")

        // Verify goat-thread:// link attribute & per-link menu registration
        let threadLabelRange = try XCTUnwrap(fullText.range(of: "thread"))
        let threadNSRange = NSRange(threadLabelRange, in: fullText)
        let threadLink = attr.attribute(.link, at: threadNSRange.location, effectiveRange: nil) as? URL
        XCTAssertEqual(threadLink?.absoluteString, "goat-thread://v1/thr_12345")
        XCTAssertNotNil(built.menusByKey["goat-thread://v1/thr_12345"])

        // Verify hanging indents & tabStops on ordered item 1., nested bullet, and item 2.
        let item1NSLoc = NSRange(item1Range, in: fullText).location
        let item1Style = try XCTUnwrap(attr.attribute(.paragraphStyle, at: item1NSLoc, effectiveRange: nil) as? NSParagraphStyle)
        XCTAssertEqual(item1Style.firstLineHeadIndent, 0, accuracy: 0.5)
        XCTAssertGreaterThan(item1Style.headIndent, 16)
        XCTAssertEqual(item1Style.tabStops.first?.location ?? 0, item1Style.headIndent, accuracy: 0.5)
        XCTAssertTrue(item1Style.lineBreakStrategy.contains(.hangulWordPriority))

        let nestedNSLoc = NSRange(nestedRange, in: fullText).location
        let nestedStyle = try XCTUnwrap(attr.attribute(.paragraphStyle, at: nestedNSLoc, effectiveRange: nil) as? NSParagraphStyle)
        XCTAssertGreaterThan(nestedStyle.firstLineHeadIndent, item1Style.firstLineHeadIndent)
        XCTAssertGreaterThan(nestedStyle.headIndent, nestedStyle.firstLineHeadIndent)
        XCTAssertEqual(nestedStyle.tabStops.first?.location ?? 0, nestedStyle.headIndent, accuracy: 0.5)

        // Verify blockquote left indent
        let quoteNSLoc = NSRange(quoteRange, in: fullText).location
        let quoteStyle = try XCTUnwrap(attr.attribute(.paragraphStyle, at: quoteNSLoc, effectiveRange: nil) as? NSParagraphStyle)
        XCTAssertGreaterThan(quoteStyle.firstLineHeadIndent, 0)
        XCTAssertEqual(quoteStyle.headIndent, quoteStyle.firstLineHeadIndent, accuracy: 0.5)
    }

    // MARK: - 3. Live iPhone Bug #2: Bullet With `goat-thread://` Chip Stays Full-Width (Zero 50% Crushing!)

    func testBulletWithGoatThreadChipStaysInUnifiedFullWidthProseSegmentWithoutHalfWidthTruncation() throws {
        let markdown = """
        - Plain bullet item without any thread link that wraps across the full viewport width cleanly.
        - Android Beta .13 (lidge [thr_5fa3b248](goat-thread://v1/thr_5fa3b248)): built release APK and uploaded to Beta track with full diagnostics.
        - iOS Wave B5 ([thr_c224602f](goat-thread://v1/thr_c224602f)): verified composer outbox history rust FFI and native markdown rendering.
        """
        let blocks = MarkdownBlockParser.parse(markdown)
        let segments = ThreadMarkdownProseGroupBuilder.group(blocks: blocks)

        // All 3 bullets (plain + two with goat-thread:// chips) MUST stay in ONE unified prose segment.
        XCTAssertEqual(segments.count, 1)
        guard case .proseGroup(_, let entries) = segments[0] else {
            return XCTFail("Expected single unified prose group for bullets with goat-thread:// chips")
        }

        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .dark,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        let attr = built.attributedString
        let fullText = attr.string

        XCTAssertTrue(fullText.contains("Plain bullet item"))
        XCTAssertTrue(fullText.contains("Android Beta .13"))
        XCTAssertTrue(fullText.contains("thr_5fa3b248"))
        XCTAssertTrue(fullText.contains("iOS Wave B5"))
        XCTAssertTrue(fullText.contains("thr_c224602f"))

        // Verify both goat-thread:// URLs are live clickable link attributes inside the unified NSAttributedString
        let ref1Range = try XCTUnwrap(fullText.range(of: "thr_5fa3b248"))
        let ref1URL = attr.attribute(.link, at: NSRange(ref1Range, in: fullText).location, effectiveRange: nil) as? URL
        XCTAssertEqual(ref1URL?.absoluteString, "goat-thread://v1/thr_5fa3b248")

        let ref2Range = try XCTUnwrap(fullText.range(of: "thr_c224602f"))
        let ref2URL = attr.attribute(.link, at: NSRange(ref2Range, in: fullText).location, effectiveRange: nil) as? URL
        XCTAssertEqual(ref2URL?.absoluteString, "goat-thread://v1/thr_c224602f")

        // Verify width sizing NEVER crushes to 50% under SwiftUI HStack/VStack proposals!
        let viewportWidth: CGFloat = 361
        let measureText: (CGFloat) -> CGSize = { width in
            let rect = attr.boundingRect(
                with: CGSize(width: width, height: .greatestFiniteMagnitude),
                options: [.usesLineFragmentOrigin, .usesFontLeading],
                context: nil
            )
            return CGSize(width: ceil(rect.width), height: ceil(rect.height))
        }

        // 1) Flexibility probe: minWidth (proposal 0) must be strictly smaller than maxWidth (proposal .infinity)
        let minProbe = SelectableMarkdownSizing.resolveSize(
            proposal: ProposedViewSize(width: 0, height: nil),
            shrinkWrapsWidth: false,
            measure: measureText
        )
        let maxProbe = SelectableMarkdownSizing.resolveSize(
            proposal: ProposedViewSize(width: .infinity, height: nil),
            shrinkWrapsWidth: false,
            measure: measureText
        )
        XCTAssertLessThan(minProbe.width, maxProbe.width, "Positive flexibility prevents SwiftUI HStack 50% width crushing")
        XCTAssertLessThanOrEqual(minProbe.width, 4)

        // 2) Full viewport proposal: assistant prose fills 100% of proposed width (never half-width ~180pt)
        let fullViewportSize = SelectableMarkdownSizing.resolveSize(
            proposal: ProposedViewSize(width: viewportWidth, height: nil),
            shrinkWrapsWidth: false,
            measure: measureText
        )
        XCTAssertEqual(fullViewportSize.width, viewportWidth, accuracy: 0.5)
        XCTAssertGreaterThan(fullViewportSize.height, 40)

        // 3) User bubble shrink-wrap: short text still hugs tightly when shrinkWrapsWidth == true
        let shortAttr = NSAttributedString(string: "Hi")
        let shortBubbleSize = SelectableMarkdownSizing.resolveSize(
            proposal: ProposedViewSize(width: 300, height: nil),
            shrinkWrapsWidth: true,
            measure: { w in
                let r = shortAttr.boundingRect(
                    with: CGSize(width: w, height: .greatestFiniteMagnitude),
                    options: [.usesLineFragmentOrigin, .usesFontLeading],
                    context: nil
                )
                return CGSize(width: ceil(r.width), height: ceil(r.height))
            }
        )
        XCTAssertLessThan(shortBubbleSize.width, 60, "Short user bubble must keep shrink-wrapping")
    }

    // MARK: - 4. Cache Hit Behavior

    func testUnifiedProseBuilderCachesBySegmentPaletteFontSizeAndMaxWidth() {
        let entries: [ThreadMarkdownProseEntry] = [
            .block(.paragraph(id: 0, text: "Cached prose line with **emphasis**")),
            .block(.bulletList(id: 1, items: ["Item A", "Item B"])),
        ]

        let first = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false,
            fontSize: 16,
            maxWidth: 361
        )
        let second = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false,
            fontSize: 16,
            maxWidth: 361
        )
        XCTAssertTrue(first.attributedString === second.attributedString, "Cache hit must return identical NSAttributedString instance so UITextView selection is never reset")
        XCTAssertEqual(ThreadMarkdownProseGroupBuilder.cacheStats().hits, 1)
        XCTAssertEqual(ThreadMarkdownProseGroupBuilder.cacheStats().misses, 1)

        // Changing palette, fontSize, or maxWidth must produce a distinct cache entry (miss)
        _ = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .dark,
            isMutedProse: false,
            insideBorderedSurface: false,
            fontSize: 16,
            maxWidth: 361
        )
        _ = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false,
            fontSize: 18,
            maxWidth: 361
        )
        _ = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false,
            fontSize: 16,
            maxWidth: 420
        )
        XCTAssertEqual(ThreadMarkdownProseGroupBuilder.cacheStats().misses, 4)
    }

    // MARK: - 5. Multi-Line List Continuation & Newline Attribute Parity

    func testMultiLineListItemKeepsContinuationIndentAndAttributedNewlines() throws {
        let entries: [ThreadMarkdownProseEntry] = [
            .block(.heading(id: 0, level: 1, text: "Main Title")),
            .block(.bulletList(id: 1, items: ["First line\nSecond wrapped line", "Next bullet"])),
        ]
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        let attr = built.attributedString
        let fullText = attr.string

        // Every character (including all newline separators) must carry explicit font and paragraphStyle
        for idx in 0..<attr.length {
            XCTAssertNotNil(attr.attribute(.font, at: idx, effectiveRange: nil), "Missing .font at UTF-16 index \(idx)")
            XCTAssertNotNil(attr.attribute(.paragraphStyle, at: idx, effectiveRange: nil), "Missing .paragraphStyle at UTF-16 index \(idx)")
        }

        // Continuation line inside the first bullet must keep firstLineHeadIndent == headIndent
        // and zero inter-paragraph gap on internal soft breaks.
        let contRange = try XCTUnwrap(fullText.range(of: "Second wrapped line"))
        let contStyle = try XCTUnwrap(attr.attribute(.paragraphStyle, at: NSRange(contRange, in: fullText).location, effectiveRange: nil) as? NSParagraphStyle)
        XCTAssertEqual(contStyle.firstLineHeadIndent, contStyle.headIndent, accuracy: 0.5)
        XCTAssertEqual(contStyle.paragraphSpacing, 0, accuracy: 0.1)
        XCTAssertEqual(contStyle.paragraphSpacingBefore, 0, accuracy: 0.1)
        XCTAssertGreaterThan(contStyle.headIndent, 16)
    }

    // MARK: - 6. C-Gate Regression Guards (Streaming IDs, Soft Breaks, Menu-Only Links, Alerts, Heading Bold, Sizing)

    func testStreamingProseSegmentIDRemainsStableAsBlocksAppend() {
        let step1 = ThreadMarkdownProseGroupBuilder.group(blocks: [
            .heading(id: 0, level: 2, text: "Status"),
        ])
        let step2 = ThreadMarkdownProseGroupBuilder.group(blocks: [
            .heading(id: 0, level: 2, text: "Status"),
            .paragraph(id: 1, text: "Streaming first paragraph"),
            .bulletList(id: 2, items: ["Bullet one", "Bullet two"]),
        ])
        XCTAssertEqual(step1.count, 1)
        XCTAssertEqual(step2.count, 1)
        XCTAssertEqual(step1[0].id, step2[0].id, "Streaming prose appends must preserve segment identity so UITextView and media previews are not torn down")
        XCTAssertEqual(step1[0].id, "prose-b-0")
    }

    func testInternalSoftBreaksInParagraphAndBlockquoteDoNotAddExtraParagraphSpacing() throws {
        let blocks: [MarkdownBlock] = [
            .paragraph(id: 0, text: "Line one\nLine two"),
            .blockquote(id: 1, text: "Quote line A\nQuote line B"),
            .paragraph(id: 2, text: "Following paragraph"),
        ]
        let entries = blocks.map { ThreadMarkdownProseEntry.block($0) }
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: nil,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false
        )
        let attr = built.attributedString
        let text = attr.string

        let line1Loc = NSRange(try XCTUnwrap(text.range(of: "Line one")), in: text).location
        let line2Loc = NSRange(try XCTUnwrap(text.range(of: "Line two")), in: text).location
        let quoteALoc = NSRange(try XCTUnwrap(text.range(of: "Quote line A")), in: text).location
        let quoteBLoc = NSRange(try XCTUnwrap(text.range(of: "Quote line B")), in: text).location

        let line1Style = try XCTUnwrap(attr.attribute(.paragraphStyle, at: line1Loc, effectiveRange: nil) as? NSParagraphStyle)
        let line2Style = try XCTUnwrap(attr.attribute(.paragraphStyle, at: line2Loc, effectiveRange: nil) as? NSParagraphStyle)
        let quoteAStyle = try XCTUnwrap(attr.attribute(.paragraphStyle, at: quoteALoc, effectiveRange: nil) as? NSParagraphStyle)
        let quoteBStyle = try XCTUnwrap(attr.attribute(.paragraphStyle, at: quoteBLoc, effectiveRange: nil) as? NSParagraphStyle)

        XCTAssertEqual(line1Style.paragraphSpacing, 0, accuracy: 0.1)
        XCTAssertEqual(line2Style.paragraphSpacingBefore, 0, accuracy: 0.1)
        XCTAssertEqual(line2Style.paragraphSpacing, 0, accuracy: 0.1)
        XCTAssertGreaterThan(quoteAStyle.paragraphSpacingBefore, 0)
        XCTAssertEqual(quoteBStyle.paragraphSpacingBefore, 0, accuracy: 0.1)
        XCTAssertEqual(quoteBStyle.paragraphSpacing, 0, accuracy: 0.1)

        // Blockquote characters carry `.goatBlockquoteSurface` and do NOT force Hangul-skewing obliqueness
        XCTAssertEqual(attr.attribute(.goatBlockquoteSurface, at: quoteALoc, effectiveRange: nil) as? Bool, true)
        XCTAssertNil(attr.attribute(.obliqueness, at: quoteALoc, effectiveRange: nil))
    }

    func testMenuOnlyLinksHeadingBoldWeightAndAlertBlockquoteAndRustDocCacheKey() throws {
        let blocks: [MarkdownBlock] = [
            .heading(id: 0, level: 1, text: "Bold Title"),
            .paragraph(id: 1, text: "Inspect [report.pdf](docs/report.pdf)"),
            .blockquote(id: 2, text: ""),
        ]
        let docWithAlert = RustRichMarkdownParsedDocument(
            blocks: blocks,
            tableAlignmentsByBlockID: [:],
            inlineSpansByBlockID: [
                0: [.text("Bold Title")],
                1: [.text("Inspect "), .link(label: "report.pdf", urlString: "docs/report.pdf")],
                2: [],
            ],
            listItemSpansByBlockID: [:],
            listItemMarkersByBlockID: [:],
            tableCellSpansByBlockID: [:],
            detailsChildBlocksByBlockID: [:],
            blockquoteAlertByBlockID: [2: .note],
            trailingFenceOpen: false
        )
        let entries = blocks.map { ThreadMarkdownProseEntry.block($0) }
        let built = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: docWithAlert,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false,
            workspaceRoot: "/repo",
            canOpenFeedFile: true,
            canOpenFeedMedia: false
        )
        let attr = built.attributedString
        let text = attr.string

        // Heading keeps `.bold` weight matching RN FeedTheme
        let titleLoc = NSRange(try XCTUnwrap(text.range(of: "Bold Title")), in: text).location
        let titleFont = try XCTUnwrap(attr.attribute(.font, at: titleLoc, effectiveRange: nil) as? ThreadMarkdownPlatformFont)
        #if canImport(UIKit)
        XCTAssertTrue(titleFont.fontDescriptor.symbolicTraits.contains(.traitBold))
        #else
        XCTAssertTrue(titleFont.fontDescriptor.symbolicTraits.contains(.bold))
        #endif

        // Workspace PDF without media loader is `.menuOnly`: no underline, has `.link`, registered in menuOnlyLinks & menusByKey
        let pdfLoc = NSRange(try XCTUnwrap(text.range(of: "report.pdf")), in: text).location
        XCTAssertEqual((attr.attribute(.link, at: pdfLoc, effectiveRange: nil) as? URL)?.absoluteString, "docs/report.pdf")
        XCTAssertNil(attr.attribute(.underlineStyle, at: pdfLoc, effectiveRange: nil))
        XCTAssertTrue(built.menuOnlyLinks.contains("docs/report.pdf"))
        XCTAssertNotNil(built.menusByKey["docs/report.pdf"])

        // Alert-only blockquote at end emits label with NO trailing blank line
        XCTAssertTrue(text.hasSuffix(RustGithubAlertKind.note.label))

        // Different rustDoc alert produces a distinct cache key & output
        let docWarning = RustRichMarkdownParsedDocument(
            blocks: blocks,
            tableAlignmentsByBlockID: [:],
            inlineSpansByBlockID: docWithAlert.inlineSpansByBlockID,
            listItemSpansByBlockID: [:],
            listItemMarkersByBlockID: [:],
            tableCellSpansByBlockID: [:],
            detailsChildBlocksByBlockID: [:],
            blockquoteAlertByBlockID: [2: .warning],
            trailingFenceOpen: false
        )
        let builtWarning = ThreadMarkdownProseGroupBuilder.buildProseResult(
            entries: entries,
            rustDoc: docWarning,
            palette: .light,
            isMutedProse: false,
            insideBorderedSurface: false,
            workspaceRoot: "/repo",
            canOpenFeedFile: true,
            canOpenFeedMedia: false
        )
        XCTAssertNotEqual(built.cacheKey, builtWarning.cacheKey)
        XCTAssertTrue(builtWarning.attributedString.string.hasSuffix(RustGithubAlertKind.warning.label))
    }

    func testSizingEdgeCasesAndShrinkWrapHeightRemeasurement() {
        // nil and NaN proposals resolve cleanly against fallbackWidth
        let nilSize = SelectableMarkdownSizing.resolveSize(
            proposal: ProposedViewSize(width: nil, height: nil),
            fallbackWidth: 390,
            shrinkWrapsWidth: false,
            measure: { w in CGSize(width: min(w, 220), height: 44) }
        )
        XCTAssertEqual(nilSize, CGSize(width: 220, height: 44))

        let nanSize = SelectableMarkdownSizing.resolveSize(
            proposal: ProposedViewSize(width: .nan, height: nil),
            fallbackWidth: 390,
            shrinkWrapsWidth: false,
            measure: { _ in CGSize(width: 180, height: 23) }
        )
        XCTAssertEqual(nanSize, CGSize(width: 180, height: 23))

        let negSize = SelectableMarkdownSizing.resolveSize(
            proposal: ProposedViewSize(width: -10, height: nil),
            fallbackWidth: 390,
            shrinkWrapsWidth: false,
            measure: { _ in CGSize(width: 200, height: 46) }
        )
        XCTAssertEqual(negSize.width, 1)
        XCTAssertEqual(negSize.height, 46)

        // When shrink-wrapping narrows width and causes an extra line wrap, height is re-measured so bottom lines never clip
        var measuredWidths: [CGFloat] = []
        let wrapped = SelectableMarkdownSizing.resolveSize(
            proposal: ProposedViewSize(width: 320, height: nil),
            shrinkWrapsWidth: true,
            measure: { w in
                measuredWidths.append(w)
                return w >= 300 ? CGSize(width: 140, height: 23) : CGSize(width: w, height: 46)
            }
        )
        XCTAssertEqual(wrapped.width, 141)
        XCTAssertEqual(wrapped.height, 46, "Shrink-wrap must adopt re-measured wrapped height")
        XCTAssertEqual(measuredWidths, [320, 141])
    }
}
