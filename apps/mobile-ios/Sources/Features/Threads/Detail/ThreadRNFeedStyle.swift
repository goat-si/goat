import os
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN-Exact 1:1 Recessed Precision feed tokens, typography, and geometry (`RN-Parity-Spec-2` §1.2–§1.5),
/// matching `apps/mobile/src/lib/mobileThemePaletteColors.ts` and `GoatThreadFeedCore` (`FeedCells.swift`,
/// `FeedTheme.swift`, `FeedMarkdownView.swift`) without modifying `GoatTokens.swift`.
public enum ThreadRNFeedStyle {
    // MARK: - Geometry & Radii (1:1 RN FeedCells / FeedMarkdownView / PendingApprovalCard / PendingUserInputCard)

    public static let showsTopAuthorHeaderRow: Bool = false
    public static let userBubbleMaxWidthFraction: CGFloat = 0.82
    public static let userBubbleFallbackMaxWidth: CGFloat = 320
    public static let userBubbleCornerRadius: CGFloat = 18
    public static let userBubbleBorderWidth: CGFloat = 0
    public static let userBubbleHorizontalPadding: CGFloat = 14
    public static let userBubbleVerticalPadding: CGFloat = 10

    /// 30 pt at the default text size; larger timestamps keep the same 18 pt around them.
    public static var messageFooterHeight: CGFloat { messageFooterTimestampSize + 18 }
    public static let messageFooterIconSize: CGFloat = 13
    public static var messageFooterTimestampSize: CGFloat { scaled(12) }

    public static let codeBlockCornerRadius: CGFloat = 10
    public static let blockquoteCornerRadius: CGFloat = 8
    public static let blockquoteVerticalPadding: CGFloat = 8
    public static let blockquoteHorizontalPadding: CGFloat = 10
    public static let blockquoteBorderWidth: CGFloat = 1

    public static let decisionCardCornerRadius: CGFloat = 20
    public static let decisionControlCornerRadius: CGFloat = 16
    public static let toolCardCornerRadius: CGFloat = 12
    public static let diffCardCornerRadius: CGFloat = 12

    // MARK: - Typography (1:1 RN FeedTheme: body 16/23, headings [21, 19, 17, 15, 15, 15] bold, code 13/19)

    // These follow the system text size and Settings > Appearance > Text size, so they are read each time.

    /// Design sizes at the default text size.
    static let bodyDesignSize: CGFloat = 16
    static let codeDesignSize: CGFloat = 13
    static let headingDesignSizes: [CGFloat] = [21, 19, 17, 15, 15, 15]

    static func scaled(_ designSize: CGFloat) -> CGFloat {
        GoatReadingPreferences.shared.metrics.pointSize(designSize)
    }

    public static var bodyFontSize: CGFloat { scaled(bodyDesignSize) }
    public static var bodyLineHeight: CGFloat { bodyFontSize * 23 / bodyDesignSize }
    /// SF Pro 16pt natural line height is ~19pt; +4pt lineSpacing yields ~23pt optical line height.
    public static var bodyLineSpacing: CGFloat {
        GoatReadingPreferences.shared.metrics.lineSpacing(4, for: bodyDesignSize)
    }

    public static var codeFontSize: CGFloat { scaled(codeDesignSize) }
    public static var codeLineHeight: CGFloat { codeFontSize * 19 / codeDesignSize }
    /// SF Mono 13pt natural line height is ~15.5pt; +3.5pt lineSpacing yields ~19pt optical line height.
    public static var codeLineSpacing: CGFloat {
        GoatReadingPreferences.shared.metrics.lineSpacing(3.5, for: codeDesignSize)
    }

    public static var headingFontSizes: [CGFloat] { headingDesignSizes.map(scaled) }

    public static var bodyFont: Font { Font.system(size: bodyFontSize, weight: .regular, design: .default) }
    public static var codeFont: Font { Font.system(size: codeFontSize, weight: .regular, design: .monospaced) }
    static var inlineCodeFontSize: CGFloat { scaled(14.5) }
    public static var inlineCodeFont: Font { Font.system(size: inlineCodeFontSize, weight: .regular, design: .monospaced) }
    public static var footerTimestampFont: Font {
        Font.system(size: messageFooterTimestampSize, weight: .medium, design: .default)
    }
    public static var codeHeaderFont: Font { Font.system(size: scaled(12), weight: .medium, design: .default) }

    /// How often a setting that changes built text was changed.
    @MainActor private(set) static var textCacheClears = 0

    /// Held while a reply is parsed ahead of the screen. The parser reads Render math several times, so what it stores can be of the
    /// old choice. A change waits for that one reply (a millisecond or less for 8,000 letters) and drops that together with everything else.
    static let parsingAhead = OSAllocatedUnfairLock()

    /// Drops parsed and styled text, which keeps the text size and the Render math choice it was built with.
    static func trimTextCaches() {
        MainActor.assumeIsolated { textCacheClears += 1 }
        ThreadInlineMarkdownRenderer.trimMemory()
        MarkdownBlockParser.trimMemory()
        InlineMarkdownParser.trimMemory()
        parsingAhead.withLock { RustRichMarkdownBridge.trimMemory() }
        MainActor.assumeIsolated {
            ThreadMarkdownProseGroupBuilder.cache.trimMemory()
            SelectableMarkdownSizeCache.shared.trimMemory()
            SelectableMarkdownSizing.highlightedSizeCache.trimMemory()
        }
    }

    // MARK: - Appearance & RN Exact Colors

    public static func isDark(_ palette: GoatColorPalette) -> Bool {
        palette.screen.relativeLuminance < 0.18
    }

    /// `--color-thread-canvas` (= RN `--color-screen` canvas): `#FBFCFD` Light / `#16171A` Dark.
    /// RN draws the feed, user bubbles and composer on this canvas (apps/mobile/src/lib/mobileThemePaletteColors.ts:164-174,
    /// apps/mobile/src/lib/mobileTheme.ts:402,415). The `#F1F2F4` porcelain floor hides the `#EFF1F5` user bubble.
    public static func threadCanvas(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x16171A) : GoatHexColor(hex: 0xFBFCFD)
    }

    /// `--color-user-bubble`: `#EFF1F5` Light / `#24262C` Dark.
    public static func userBubble(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x24262C) : GoatHexColor(hex: 0xEFF1F5)
    }

    /// Subtle inline code tint inside user bubble (high contrast against `#EFF1F5` / `#24262C`).
    public static func userBubbleInlineCodeBg(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x31343C) : GoatHexColor(hex: 0xE1E4EB)
    }

    /// `--color-md-code-bg`: `#F5F6F8` Light / `#101114` Dark.
    public static func mdCodeBg(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x101114) : GoatHexColor(hex: 0xF5F6F8)
    }

    /// `--color-card-alt`: `#FDFDFE` Light / `#2B2E35` Dark (inline approval & ask cards).
    public static func cardAlt(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x2B2E35) : GoatHexColor(hex: 0xFDFDFE)
    }

    /// Borderless recessed input well inside `cardAlt` for custom answer `TextField`.
    public static func customAnswerInputBg(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x1D1F24) : GoatHexColor(hex: 0xEFF1F5)
    }

    /// Opaque tonal action surface inside `cardAlt` (`#F3F3F3` Light -> 5.9:1 disabled contrast;
    /// `#1D1F24` Dark -> 6.5:1 disabled contrast with crisp tonal separation from `#2B2E35` `cardAlt`).
    public static func cardTonalActionBg(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x1D1F24) : palette.groupedCard
    }

    /// `--color-md-blockquote-bg`: `#EFF1F5` Light / `#24262C` Dark.
    public static func blockquoteBg(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x24262C) : GoatHexColor(hex: 0xEFF1F5)
    }

    /// `--color-md-blockquote-border` / `--color-border`: `#DCDFE5` Light / `#2D3038` Dark.
    public static func subtleBorder(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x2D3038) : GoatHexColor(hex: 0xDCDFE5)
    }

    /// Quiet secondary ink for message footers (`>= 4.5:1` WCAG AA on both Light `#FFFFFF` and Dark `#181818`).
    public static func footerSecondaryInk(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x9BA3B3) : GoatHexColor(hex: 0x555E6B)
    }

    /// Quiet icon tint for message footer actions (`>= 4.5:1` WCAG AA on Light & Dark canvas).
    public static func footerIconSubtle(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? GoatHexColor(hex: 0x9BA3B3) : GoatHexColor(hex: 0x555E6B)
    }
}
