import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Wave10BRNExactFeedTests: XCTestCase {
    // MARK: - §1.2 Author Headers Deleted & RN Geometry Constants

    func testAuthorHeadersRemovedAndExactRNGeometryConstantsMatchFeedCells() {
        XCTAssertFalse(
            ThreadRNFeedStyle.showsTopAuthorHeaderRow,
            "Author header rows ('You'/'Assistant'/'Claude') and top-right timestamps must be removed"
        )
        XCTAssertEqual(ThreadRNFeedStyle.userBubbleMaxWidthFraction, 0.82, accuracy: 0.0001)
        XCTAssertEqual(ThreadRNFeedStyle.userBubbleCornerRadius, 18)
        XCTAssertEqual(ThreadRNFeedStyle.userBubbleBorderWidth, 0, "User bubble must have zero border")
        XCTAssertEqual(ThreadRNFeedStyle.userBubbleHorizontalPadding, 14)
        XCTAssertEqual(ThreadRNFeedStyle.userBubbleVerticalPadding, 10)

        XCTAssertEqual(ThreadRNFeedStyle.messageFooterHeight, 30)
        XCTAssertEqual(ThreadRNFeedStyle.messageFooterIconSize, 13)
        XCTAssertEqual(ThreadRNFeedStyle.messageFooterTimestampSize, 12)

        XCTAssertEqual(ThreadRNFeedStyle.codeBlockCornerRadius, 10)
        XCTAssertEqual(ThreadRNFeedStyle.blockquoteCornerRadius, 8)
        XCTAssertEqual(ThreadRNFeedStyle.blockquoteVerticalPadding, 8)
        XCTAssertEqual(ThreadRNFeedStyle.blockquoteHorizontalPadding, 10)
        XCTAssertEqual(ThreadRNFeedStyle.blockquoteBorderWidth, 1)

        XCTAssertEqual(ThreadRNFeedStyle.decisionCardCornerRadius, 20)
        XCTAssertEqual(ThreadRNFeedStyle.decisionControlCornerRadius, 16)
        XCTAssertEqual(ThreadRNFeedStyle.toolCardCornerRadius, 12)
        XCTAssertEqual(ThreadRNFeedStyle.diffCardCornerRadius, 12)
    }

    // MARK: - §1.3 Exact RN Hex Palette & WCAG 2.2 AA Contrast

    func testExactRNPaletteHexTokensAndWCAG22AAContrastInLightAndDark() {
        XCTAssertEqual(ThreadRNFeedStyle.userBubble(for: .light).hexString, "#EFF1F5")
        XCTAssertEqual(ThreadRNFeedStyle.userBubble(for: .dark).hexString, "#24262C")
        XCTAssertEqual(ThreadRNFeedStyle.threadCanvas(for: .light).hexString, "#FBFCFD")
        XCTAssertEqual(ThreadRNFeedStyle.threadCanvas(for: .dark).hexString, "#16171A")

        XCTAssertEqual(ThreadRNFeedStyle.mdCodeBg(for: .light).hexString, "#F5F6F8")
        XCTAssertEqual(ThreadRNFeedStyle.mdCodeBg(for: .dark).hexString, "#101114")

        XCTAssertEqual(ThreadRNFeedStyle.cardAlt(for: .light).hexString, "#FDFDFE")
        XCTAssertEqual(ThreadRNFeedStyle.cardAlt(for: .dark).hexString, "#2B2E35")

        XCTAssertEqual(ThreadRNFeedStyle.blockquoteBg(for: .light).hexString, "#EFF1F5")
        XCTAssertEqual(ThreadRNFeedStyle.blockquoteBg(for: .dark).hexString, "#24262C")

        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            let userBubble = ThreadRNFeedStyle.userBubble(for: palette)
            let userInlineCodeBg = ThreadRNFeedStyle.userBubbleInlineCodeBg(for: palette)
            let codeBg = ThreadRNFeedStyle.mdCodeBg(for: palette)
            let cardAlt = ThreadRNFeedStyle.cardAlt(for: palette)
            let customInputBg = ThreadRNFeedStyle.customAnswerInputBg(for: palette)
            let blockquoteBg = ThreadRNFeedStyle.blockquoteBg(for: palette)
            let footerInk = ThreadRNFeedStyle.footerSecondaryInk(for: palette)
            let footerIcon = ThreadRNFeedStyle.footerIconSubtle(for: palette)

            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: userBubble), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: userInlineCodeBg), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: codeBg), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foregroundMuted.contrastRatio(against: codeBg), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: cardAlt), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foregroundMuted.contrastRatio(against: cardAlt), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: customInputBg), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foregroundMuted.contrastRatio(against: blockquoteBg), 4.5)
            XCTAssertGreaterThanOrEqual(footerInk.contrastRatio(against: palette.screen), 4.5)
            XCTAssertGreaterThanOrEqual(footerIcon.contrastRatio(against: palette.screen), 4.5)

            // The user bubble must stay visible on the feed canvas it is drawn on (RN 1.10:1 Light, 1.18:1 Dark).
            // On the #F1F2F4 porcelain floor the #EFF1F5 bubble measured 1.01:1, which is invisible.
            let threadCanvas = ThreadRNFeedStyle.threadCanvas(for: palette)
            XCTAssertGreaterThanOrEqual(userBubble.contrastRatio(against: threadCanvas), 1.08)
            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: threadCanvas), 4.5)
            XCTAssertGreaterThanOrEqual(footerInk.contrastRatio(against: threadCanvas), 4.5)
            XCTAssertGreaterThanOrEqual(footerIcon.contrastRatio(against: threadCanvas), 4.5)

            // Preserve Wave 7D opaque 5.9:1 / 5.4:1 disabled button contrast tokens
            let disabledPrimary = ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: true)
            let disabledSecondary = ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: true)
            let expectedDisabledFloor = ThreadRNFeedStyle.isDark(palette) ? 5.3 : 5.8
            XCTAssertGreaterThanOrEqual(
                disabledPrimary.foreground.contrastRatio(against: disabledPrimary.background),
                expectedDisabledFloor
            )
            XCTAssertGreaterThanOrEqual(
                disabledSecondary.foreground.contrastRatio(against: disabledSecondary.background),
                expectedDisabledFloor
            )
        }
    }

    // MARK: - §1.4 Exact RN Typography Scale

    func testExactRNBodyHeadingAndCodeTypographyScale() {
        XCTAssertEqual(ThreadRNFeedStyle.bodyFontSize, 16)
        XCTAssertEqual(ThreadRNFeedStyle.bodyLineHeight, 23)
        XCTAssertEqual(ThreadRNFeedStyle.codeFontSize, 13)
        XCTAssertEqual(ThreadRNFeedStyle.codeLineHeight, 19)
        XCTAssertEqual(ThreadRNFeedStyle.headingFontSizes, [21, 19, 17, 15, 15, 15])

        let expected: [(Int, CGFloat)] = [
            (0, 21),
            (1, 21),
            (2, 19),
            (3, 17),
            (4, 15),
            (5, 15),
            (6, 15),
            (9, 15),
        ]
        for (level, size) in expected {
            XCTAssertEqual(ThreadInlineMarkdownRenderer.headingFontSize(for: level), size)
            XCTAssertGreaterThanOrEqual(size, 12, "INV-07 hard typography floor >= 12pt")
        }
        XCTAssertGreaterThanOrEqual(ThreadRNFeedStyle.messageFooterTimestampSize, 12)
    }

    // MARK: - §1.5 Visual Layout & Shrink-Wrap / 82% Cap Proof via ImageRenderer

    @MainActor
    func testUserBubbleShrinkWrapsShortMessagesAndCapsLongMessagesAt82Percent() throws {
        let feedWidth: CGFloat = 358
        let shortMessage = ThreadMessageItem(
            id: "u-short",
            role: .user,
            authorLabel: "You",
            body: "Hi",
            timestampLabel: "09:41",
            isStreaming: false
        )
        let longMessage = ThreadMessageItem(
            id: "u-long",
            role: .user,
            authorLabel: "You",
            body: "Please inspect the thread feed layout, verify shrink-wrapping on short messages, and confirm long user prompts wrap cleanly at eighty-two percent of feed width.",
            timestampLabel: "09:42",
            isStreaming: false
        )

        let shortImage = try XCTUnwrap(
            renderMessageImage(shortMessage, palette: .light, width: feedWidth),
            "Short user message must render via ImageRenderer"
        )
        let longImage = try XCTUnwrap(
            renderMessageImage(longMessage, palette: .light, width: feedWidth),
            "Long user message must render via ImageRenderer"
        )

        // Scan the top bubble band (avoiding the footer) for bubble pixels (#EFF1F5 on the #FBFCFD thread canvas)
        let shortSpan = try XCTUnwrap(horizontalBubblePixelSpan(in: shortImage, rowY: 36))
        let longSpan = try XCTUnwrap(horizontalBubblePixelSpan(in: longImage, rowY: 36))

        let shortWidthFraction = CGFloat(shortSpan.width) / CGFloat(shortImage.width)
        let longWidthFraction = CGFloat(longSpan.width) / CGFloat(longImage.width)

        XCTAssertLessThan(
            shortWidthFraction,
            0.35,
            "Short 'Hi' user bubble must shrink-wrap narrowly instead of stretching across the feed (got \(shortWidthFraction))"
        )
        XCTAssertGreaterThan(
            CGFloat(shortSpan.minX) / CGFloat(shortImage.width),
            0.60,
            "Short user bubble must be trailing-aligned on the right edge"
        )
        XCTAssertGreaterThan(
            longWidthFraction,
            0.65,
            "Long user message must expand cleanly toward the 82% width cap (got \(longWidthFraction))"
        )
        XCTAssertLessThanOrEqual(
            longWidthFraction,
            0.84,
            "Long user bubble must stay capped at ~82% of feed width (got \(longWidthFraction))"
        )
    }

    @MainActor
    func testCompleteRNFeedRendersNonEmptyInLightAndDarkWithBackwardCompatibleInit() throws {
        let user = ThreadMessageItem(
            id: "m-user",
            role: .user,
            authorLabel: "You",
            body: "Refactor the feed to 1:1 RN parity with `FeedUserCell`.",
            timestampLabel: "09:41",
            isStreaming: false
        )
        let assistant = ThreadMessageItem(
            id: "m-assistant",
            role: .assistant,
            authorLabel: "Claude",
            body: """
            ## Feed Parity Summary

            Updated prose to **16pt / 23pt** on the open `L1-Flat` canvas.

            > Zero author headers above messages; quiet 30pt footers below.

            ```swift
            let maxBubbleWidth = floor(feedWidth * ThreadRNFeedStyle.userBubbleMaxWidthFraction) // very_long_non_wrapping_identifier_for_horizontal_scroll_check
            ```
            """,
            timestampLabel: "09:42",
            isStreaming: false,
            toolCalls: [
                ThreadToolCallCard(
                    id: "tc-1",
                    toolName: "swift_build",
                    status: .succeeded,
                    durationLabel: "2.4s",
                    argumentsPreview: "-Xswiftc -warnings-as-errors",
                    outputPreview: "Build complete! (0 warnings)"
                ),
            ],
            diffPreview: ThreadDiffPreview(
                id: "diff-1",
                filePath: "apps/mobile-ios/Sources/Features/Threads/Detail/ThreadMessageComponents.swift",
                additions: 42,
                deletions: 18,
                unifiedDiff: """
                --- a/ThreadMessageComponents.swift
                +++ b/ThreadMessageComponents.swift
                @@ -192,2 +192,2 @@
                -.clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                +.clipShape(RoundedRectangle(cornerRadius: 18, style: .continuous))
                """
            ),
            inlineApproval: ThreadInlineApprovalCard(
                decisionID: "dec-approve-1",
                title: "Run SwiftUI snapshot suite",
                summary: "Executes headless ImageRenderer checks for Light and Dark modes.",
                requiresBiometricApproval: true,
                resolutionLabel: nil
            ),
            askRequest: ThreadAskRequestCard(
                decisionID: "dec-ask-1",
                question: "Which feed density should be default?",
                options: ["RN Exact (16pt / 23pt)", "Compact (15pt)"],
                allowCustomAnswer: true,
                answeredText: nil
            )
        )

        for (palette, scheme) in [(GoatColorPalette.light, ColorScheme.light), (GoatColorPalette.dark, ColorScheme.dark)] {
            let feed = VStack(alignment: .leading, spacing: 12) {
                ThreadMessageCardView(
                    message: user,
                    streamingTail: nil,
                    askDraftText: .constant(""),
                    onResolveApproval: { _, _ in },
                    onAnswerAsk: { _, _ in }
                )
                ThreadMessageCardView(
                    message: assistant,
                    streamingTail: nil,
                    askDraftText: .constant(""),
                    onResolveApproval: { _, _ in },
                    onAnswerAsk: { _, _ in }
                )
            }
            .padding(16)
            .frame(width: 390, alignment: .leading)
            .background(palette.screen.color)
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)

            let renderer = ImageRenderer(content: feed)
            renderer.scale = 2.0
            let cgImage = try XCTUnwrap(renderer.cgImage, "Feed contact sheet must render for \(scheme)")
            XCTAssertEqual(cgImage.width, 780)
            XCTAssertGreaterThan(cgImage.height, 800)
        }
    }

    // MARK: - Helpers

    @MainActor
    private func renderMessageImage(
        _ message: ThreadMessageItem,
        palette: GoatColorPalette,
        width: CGFloat
    ) -> CGImage? {
        let view = ThreadMessageCardView(
            message: message,
            streamingTail: nil,
            askDraftText: .constant(""),
            onResolveApproval: { _, _ in },
            onAnswerAsk: { _, _ in }
        )
        .frame(width: width, alignment: .leading)
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, ThreadRNFeedStyle.isDark(palette) ? .dark : .light)

        let renderer = ImageRenderer(content: view)
        renderer.scale = 2.0
        return renderer.cgImage
    }

    private func horizontalBubblePixelSpan(
        in image: CGImage,
        rowY: Int
    ) -> (minX: Int, maxX: Int, width: Int)? {
        guard rowY >= 0, rowY < image.height,
              let data = image.dataProvider?.data,
              let bytes = CFDataGetBytePtr(data)
        else {
            return nil
        }
        let bpp = image.bitsPerPixel / 8
        guard bpp >= 3 else { return nil }
        let rowStart = rowY * image.bytesPerRow
        var minX: Int?
        var maxX: Int?
        for x in 0..<image.width {
            let offset = rowStart + x * bpp
            let r = Int(bytes[offset])
            let g = Int(bytes[offset + 1])
            let b = Int(bytes[offset + 2])
            // Any pixel noticeably darker than the #FBFCFD thread canvas belongs to the bubble
            if r < 248 || g < 248 || b < 248 {
                if minX == nil { minX = x }
                maxX = x
            }
        }
        guard let lo = minX, let hi = maxX, hi >= lo else { return nil }
        return (minX: lo, maxX: hi, width: hi - lo + 1)
    }
}
