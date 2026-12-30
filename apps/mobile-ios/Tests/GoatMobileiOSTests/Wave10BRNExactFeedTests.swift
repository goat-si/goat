import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Wave10BRNExactFeedTests: XCTestCase {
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
}
