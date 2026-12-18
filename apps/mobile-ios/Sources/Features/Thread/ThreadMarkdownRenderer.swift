import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

private struct GoatOpenThreadReferenceKey: EnvironmentKey {
    static let defaultValue: (@Sendable (String) -> Void)? = nil
}

public extension EnvironmentValues {
    /// Internal router hook for `goat-thread://` inline thread reference chips (`INLINE-THREAD-REF-01`).
    var goatOpenThreadReference: (@Sendable (String) -> Void)? {
        get { self[GoatOpenThreadReferenceKey.self] }
        set { self[GoatOpenThreadReferenceKey.self] = newValue }
    }
}

/// Deterministic link dispatch classification for markdown URLs (`goat-thread://` vs web vs unsafe).
public enum ThreadOpenURLResolution: Sendable, Equatable {
    case handledInternally(threadID: String)
    case fallbackToSystemURL(URL)
    case discarded
}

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

    public static let messageFooterHeight: CGFloat = 30
    public static let messageFooterIconSize: CGFloat = 13
    public static let messageFooterTimestampSize: CGFloat = 12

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

    public static let bodyFontSize: CGFloat = 16
    public static let bodyLineHeight: CGFloat = 23
    /// SF Pro 16pt natural line height is ~19pt; +4pt lineSpacing yields ~23pt optical line height.
    public static let bodyLineSpacing: CGFloat = 4

    public static let codeFontSize: CGFloat = 13
    public static let codeLineHeight: CGFloat = 19
    /// SF Mono 13pt natural line height is ~15.5pt; +3.5pt lineSpacing yields ~19pt optical line height.
    public static let codeLineSpacing: CGFloat = 3.5

    public static let headingFontSizes: [CGFloat] = [21, 19, 17, 15, 15, 15]

    public static let bodyFont = Font.system(size: bodyFontSize, weight: .regular, design: .default)
    public static let codeFont = Font.system(size: codeFontSize, weight: .regular, design: .monospaced)
    public static let inlineCodeFont = Font.system(size: 14.5, weight: .regular, design: .monospaced)
    public static let footerTimestampFont = Font.system(size: messageFooterTimestampSize, weight: .medium, design: .default)
    public static let codeHeaderFont = Font.system(size: 12, weight: .medium, design: .default)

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

/// Builds styled SwiftUI `AttributedString` values from deterministic `InlineMarkdownParser` spans
/// with clickable links, `singleTilde: false` strikethrough, inline code wells, and neutral
/// monochrome `goat-thread://` chips (`INLINE-THREAD-REF-01`, `DESIGN.md §9`).
public enum ThreadInlineMarkdownRenderer {
    /// Posted when a `goat-thread://` reference is tapped without an explicit SwiftUI closure,
    /// allowing host shells to observe internal navigation while also falling back to system URL handling.
    public static let didRequestOpenThreadReferenceNotification = Notification.Name(
        "GoatMobileiOS.didRequestOpenThreadReference"
    )

    public static func attributedString(
        for source: String,
        palette: GoatColorPalette,
        baseFont: Font = ThreadRNFeedStyle.bodyFont,
        baseColor: Color? = nil,
        inlineCodeBackground: Color? = nil
    ) -> AttributedString {
        let spans = InlineMarkdownParser.parseCached(source)
        return attributedString(
            from: spans,
            palette: palette,
            baseFont: baseFont,
            baseColor: baseColor,
            inlineCodeBackground: inlineCodeBackground
        )
    }

    /// Builds `AttributedString` directly from already-parsed spans so views never parse a block more than once.
    public static func attributedString(
        from spans: [MarkdownInlineSpan],
        palette: GoatColorPalette,
        baseFont: Font = ThreadRNFeedStyle.bodyFont,
        baseColor: Color? = nil,
        inlineCodeBackground: Color? = nil
    ) -> AttributedString {
        let resolvedBaseColor = baseColor ?? palette.foreground.color
        let resolvedCodeBg = inlineCodeBackground ?? ThreadRNFeedStyle.mdCodeBg(for: palette).color
        var result = AttributedString()

        for span in spans {
            switch span {
            case .text(let value):
                var part = AttributedString(value)
                part.font = baseFont
                part.foregroundColor = resolvedBaseColor
                result.append(part)

            case .bold(let value):
                var part = AttributedString(value)
                part.font = baseFont.weight(.semibold)
                part.foregroundColor = resolvedBaseColor
                result.append(part)

            case .italic(let value):
                var part = AttributedString(value)
                part.font = baseFont.italic()
                part.foregroundColor = resolvedBaseColor
                result.append(part)

            case .boldItalic(let value):
                var part = AttributedString(value)
                part.font = baseFont.weight(.semibold).italic()
                part.foregroundColor = resolvedBaseColor
                result.append(part)

            case .strikethrough(let value):
                var part = AttributedString(value)
                part.font = baseFont
                part.foregroundColor = palette.foregroundMuted.color
                part.strikethroughStyle = .single
                result.append(part)

            case .inlineCode(let value):
                var part = AttributedString(value)
                part.font = ThreadRNFeedStyle.inlineCodeFont
                part.foregroundColor = palette.foreground.color
                part.backgroundColor = resolvedCodeBg
                result.append(part)

            case .link(let label, let urlString):
                var part = AttributedString(label)
                part.font = baseFont
                part.foregroundColor = palette.focus.color
                part.underlineStyle = .single
                if let url = URL(string: urlString) {
                    part.link = url
                }
                result.append(part)

            case .threadReference(let label, let urlString):
                // INLINE-THREAD-REF-01: Neutral monochrome inline chip (never blue underlined link)
                var part = AttributedString("\u{00A0}\(label)\u{00A0}")
                part.font = GoatTokens.Typography.pill
                part.foregroundColor = palette.foreground.color
                part.backgroundColor = palette.groupedCard.color
                if let url = URL(string: urlString) {
                    part.link = url
                }
                result.append(part)
            }
        }

        return result
    }

    /// Extracts a target thread identifier from an internal `goat-thread://` URL
    /// (e.g. `goat-thread://v1/thr_abc` -> `"thr_abc"`, `goat-thread://thr_abc` -> `"thr_abc"`).
    public static func extractThreadID(from url: URL) -> String? {
        guard url.scheme?.lowercased() == "goat-thread" else { return nil }
        let components = url.pathComponents.filter { $0 != "/" && !$0.isEmpty }
        if let last = components.last {
            return last
        }
        if let host = url.host, !host.isEmpty, host != "v1" {
            return host
        }
        return nil
    }

    /// Resolves URL dispatch without silently swallowing taps when no internal handler is injected.
    public static func resolveOpenURL(
        _ url: URL,
        handler: ((String) -> Void)?
    ) -> ThreadOpenURLResolution {
        guard let scheme = url.scheme?.lowercased() else {
            return .discarded
        }
        if scheme == "goat-thread" {
            guard let threadID = extractThreadID(from: url) else {
                return .discarded
            }
            if let handler {
                handler(threadID)
                return .handledInternally(threadID: threadID)
            }
            NotificationCenter.default.post(
                name: didRequestOpenThreadReferenceNotification,
                object: nil,
                userInfo: ["threadID": threadID, "url": url]
            )
            return .fallbackToSystemURL(url)
        }
        if scheme == "http" || scheme == "https" || scheme == "mailto" {
            return .fallbackToSystemURL(url)
        }
        return .discarded
    }

    /// RN-exact heading font size scale `[21, 19, 17, 15, 15, 15]pt` (`FeedTheme.swift`, `RN-Parity-Spec-2` §1.4).
    public static func headingFontSize(for level: Int) -> CGFloat {
        let index = max(0, min(ThreadRNFeedStyle.headingFontSizes.count - 1, level - 1))
        return ThreadRNFeedStyle.headingFontSizes[index]
    }

    /// Stepped RN-exact heading font scale `[21, 19, 17, 15, 15, 15]pt` bold above `16pt` body prose (`>= 12pt` hard floor `INV-07`).
    public static func headingFont(for level: Int) -> Font {
        Font.system(size: headingFontSize(for: level), weight: .bold, design: .default)
    }
}

/// Neutral monochrome `6pt` rounded inline thread reference chip with `text.bubble` icon
/// (`DESIGN.md §9 INLINE-THREAD-REF-01`, `FE-COLOR-RESTRAINT-01`).
public struct ThreadReferenceChipView: View {
    @Environment(\.goatPalette) private var palette
    public let label: String
    public let threadID: String
    public let url: URL?
    public let insideBorderedSurface: Bool
    public let onTap: (String, URL?) -> Void

    public init(
        label: String,
        threadID: String,
        url: URL? = nil,
        insideBorderedSurface: Bool = false,
        onTap: @escaping (String, URL?) -> Void
    ) {
        self.label = label
        self.threadID = threadID
        self.url = url
        self.insideBorderedSurface = insideBorderedSurface
        self.onTap = onTap
    }

    public var body: some View {
        Button {
            onTap(threadID, url)
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "text.bubble")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                Text(label)
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(insideBorderedSurface ? palette.card.color : palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .strokeBorder(
                        insideBorderedSurface ? Color.clear : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Open referenced thread \(label)")
    }
}

/// Renders inline markdown prose parsing `source` ONCE per render (via `InlineMarkdownParser.parseCached`).
/// - Standalone thread references render once as rounded monochrome `ThreadReferenceChipView` pills.
/// - Mixed prose with inline thread references renders once inline with a monochrome `text.bubble` icon
///   and monochrome chip tint (zero duplicate chip strip below) while routing `goat-thread://` taps
///   through internal handler or notification + system URL fallback (never a silent no-op).
private struct ThreadInlineProseView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatOpenThreadReference) private var envOpenThreadReference
    @Environment(\.openURL) private var parentOpenURL
    let source: String
    let baseFont: Font
    let baseColor: Color
    let lineSpacing: CGFloat
    let insideBorderedSurface: Bool
    let onOpenThreadReference: ((String) -> Void)?

    private var resolvedInlineCodeBackground: Color {
        insideBorderedSurface
            ? ThreadRNFeedStyle.userBubbleInlineCodeBg(for: palette).color
            : ThreadRNFeedStyle.mdCodeBg(for: palette).color
    }

    var body: some View {
        let spans = InlineMarkdownParser.parseCached(source)
        let standaloneRefs = extractStandaloneThreadRefs(from: spans)

        if let standaloneRefs {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(Array(standaloneRefs.enumerated()), id: \.offset) { _, ref in
                        ThreadReferenceChipView(
                            label: ref.label,
                            threadID: ref.threadID,
                            url: ref.url,
                            insideBorderedSurface: insideBorderedSurface
                        ) { _, refURL in
                            guard let targetURL = refURL ?? URL(string: "goat-thread://v1/\(ref.threadID)") else { return }
                            let resolution = ThreadInlineMarkdownRenderer.resolveOpenURL(
                                targetURL,
                                handler: activeThreadHandler
                            )
                            if case .fallbackToSystemURL(let fallback) = resolution {
                                parentOpenURL(fallback)
                            }
                        }
                    }
                }
            }
        } else if spans.contains(where: { if case .threadReference = $0 { return true } else { return false } }) {
            // Mixed prose + inline thread ref: single inline flowing Text with monochrome text.bubble icon (zero duplication)
            buildInlineTextWithThreadIcons(from: spans)
                .lineSpacing(lineSpacing)
                .textSelection(.enabled)
                .environment(\.openURL, OpenURLAction { url in
                    handleOpenURL(url)
                })
        } else {
            Text(
                ThreadInlineMarkdownRenderer.attributedString(
                    from: spans,
                    palette: palette,
                    baseFont: baseFont,
                    baseColor: baseColor,
                    inlineCodeBackground: resolvedInlineCodeBackground
                )
            )
            .lineSpacing(lineSpacing)
            .textSelection(.enabled)
            .environment(\.openURL, OpenURLAction { url in
                handleOpenURL(url)
            })
        }
    }

    private var activeThreadHandler: ((String) -> Void)? {
        onOpenThreadReference ?? envOpenThreadReference
    }

    private func handleOpenURL(_ url: URL) -> OpenURLAction.Result {
        switch ThreadInlineMarkdownRenderer.resolveOpenURL(url, handler: activeThreadHandler) {
        case .handledInternally:
            return .handled
        case .fallbackToSystemURL:
            return .systemAction
        case .discarded:
            return .discarded
        }
    }

    private func extractStandaloneThreadRefs(
        from spans: [MarkdownInlineSpan]
    ) -> [(label: String, threadID: String, url: URL?)]? {
        guard !spans.isEmpty else { return nil }
        var refs: [(label: String, threadID: String, url: URL?)] = []
        for span in spans {
            switch span {
            case .threadReference(let label, let urlString):
                let url = URL(string: urlString)
                let tid = url.flatMap { ThreadInlineMarkdownRenderer.extractThreadID(from: $0) } ?? label
                refs.append((label, tid, url))
            case .text(let s) where s.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty:
                continue
            default:
                return nil
            }
        }
        return refs.isEmpty ? nil : refs
    }

    private func buildInlineTextWithThreadIcons(from spans: [MarkdownInlineSpan]) -> Text {
        var combined = Text("")
        var buffer: [MarkdownInlineSpan] = []

        func flushBuffer() {
            guard !buffer.isEmpty else { return }
            let attr = ThreadInlineMarkdownRenderer.attributedString(
                from: buffer,
                palette: palette,
                baseFont: baseFont,
                baseColor: baseColor,
                inlineCodeBackground: resolvedInlineCodeBackground
            )
            combined = combined + Text(attr)
            buffer.removeAll(keepingCapacity: true)
        }

        for span in spans {
            if case .threadReference(let label, let urlString) = span {
                flushBuffer()
                let iconText = Text(Image(systemName: "text.bubble"))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                var labelAttr = AttributedString("\u{00A0}\(label)\u{00A0}")
                labelAttr.font = GoatTokens.Typography.pill
                labelAttr.foregroundColor = palette.foreground.color
                labelAttr.backgroundColor = insideBorderedSurface ? palette.card.color : palette.groupedCard.color
                if let url = URL(string: urlString) {
                    labelAttr.link = url
                }
                combined = combined + iconText + Text(labelAttr)
            } else {
                buffer.append(span)
            }
        }
        flushBuffer()
        return combined
    }
}

/// Renders parsed markdown blocks (headings H1–H6, paragraphs, bullet/nested/ordered lists,
/// blockquotes, bounded pipe tables, horizontal rules, and fenced code blocks) on flat neutral surfaces.
public struct ThreadMarkdownRendererView: View {
    @Environment(\.goatPalette) private var palette
    public let markdown: String
    private let precomputedBlocks: [MarkdownBlock]?
    private let isMutedProse: Bool
    private let insideBorderedSurface: Bool
    private let onOpenThreadReference: ((String) -> Void)?

    public init(markdown: String) {
        self.markdown = markdown
        self.precomputedBlocks = nil
        self.isMutedProse = false
        self.insideBorderedSurface = false
        self.onOpenThreadReference = nil
    }

    public init(
        markdown: String,
        isMutedProse: Bool,
        insideBorderedSurface: Bool = false,
        onOpenThreadReference: ((String) -> Void)? = nil
    ) {
        self.markdown = markdown
        self.precomputedBlocks = nil
        self.isMutedProse = isMutedProse
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
    }

    /// Accepts pre-computed blocks (e.g. from incremental streaming tail) to avoid reparsing on `@MainActor`.
    public init(
        blocks: [MarkdownBlock],
        isMutedProse: Bool = false,
        insideBorderedSurface: Bool = false,
        onOpenThreadReference: ((String) -> Void)? = nil
    ) {
        self.markdown = ""
        self.precomputedBlocks = blocks
        self.isMutedProse = isMutedProse
        self.insideBorderedSurface = insideBorderedSurface
        self.onOpenThreadReference = onOpenThreadReference
    }

    public var body: some View {
        let blocks = precomputedBlocks ?? MarkdownBlockParser.parseCached(markdown)
        let proseColor = isMutedProse ? palette.foregroundMuted.color : palette.foreground.color

        VStack(alignment: .leading, spacing: 8) {
            ForEach(blocks) { block in
                switch block {
                case .heading(_, let level, let text):
                    let font = ThreadInlineMarkdownRenderer.headingFont(for: level)
                    ThreadInlineProseView(
                        source: text,
                        baseFont: font,
                        baseColor: proseColor,
                        lineSpacing: 3,
                        insideBorderedSurface: insideBorderedSurface,
                        onOpenThreadReference: onOpenThreadReference
                    )
                    .padding(.top, level <= 2 ? 4 : 2)
                    .accessibilityAddTraits(.isHeader)

                case .paragraph(_, let text):
                    ThreadInlineProseView(
                        source: text,
                        baseFont: ThreadRNFeedStyle.bodyFont,
                        baseColor: proseColor,
                        lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                        insideBorderedSurface: insideBorderedSurface,
                        onOpenThreadReference: onOpenThreadReference
                    )

                case .bulletList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("•")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                ThreadInlineProseView(
                                    source: item,
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                        }
                    }

                case .nestedBulletList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text(item.indentLevel % 2 == 0 ? "•" : "◦")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                ThreadInlineProseView(
                                    source: item.text,
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                            .padding(.leading, CGFloat(min(item.indentLevel, 4)) * 14)
                        }
                    }

                case .orderedList(_, let startIndex, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("\(startIndex + offset).")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                ThreadInlineProseView(
                                    source: item,
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                        }
                    }

                case .nestedOrderedList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .top, spacing: 6) {
                                Text("\(item.number).")
                                    .font(ThreadRNFeedStyle.bodyFont)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .goatTabularDigits()
                                ThreadInlineProseView(
                                    source: item.text,
                                    baseFont: ThreadRNFeedStyle.bodyFont,
                                    baseColor: proseColor,
                                    lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                                    insideBorderedSurface: insideBorderedSurface,
                                    onOpenThreadReference: onOpenThreadReference
                                )
                            }
                            .padding(.leading, CGFloat(min(item.indentLevel, 4)) * 14)
                        }
                    }

                case .blockquote(_, let text):
                    // 1:1 RN FeedTextView.setQuoteStyle: 8pt radius, subtle 1pt uniform border/fill, 8pt x 10pt inset (zero left bar)
                    ThreadInlineProseView(
                        source: text,
                        baseFont: ThreadRNFeedStyle.bodyFont,
                        baseColor: palette.foregroundMuted.color,
                        lineSpacing: ThreadRNFeedStyle.bodyLineSpacing,
                        insideBorderedSurface: true,
                        onOpenThreadReference: onOpenThreadReference
                    )
                    .padding(.vertical, ThreadRNFeedStyle.blockquoteVerticalPadding)
                    .padding(.horizontal, ThreadRNFeedStyle.blockquoteHorizontalPadding)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        insideBorderedSurface
                            ? palette.card.color
                            : ThreadRNFeedStyle.blockquoteBg(for: palette).color
                    )
                    .clipShape(RoundedRectangle(cornerRadius: ThreadRNFeedStyle.blockquoteCornerRadius, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: ThreadRNFeedStyle.blockquoteCornerRadius, style: .continuous)
                            .strokeBorder(
                                insideBorderedSurface ? Color.clear : ThreadRNFeedStyle.subtleBorder(for: palette).color,
                                lineWidth: ThreadRNFeedStyle.blockquoteBorderWidth
                            )
                    )

                case .codeBlock(_, let language, let code):
                    ThreadCodeBlockView(
                        language: language,
                        code: code,
                        insideBorderedSurface: insideBorderedSurface
                    )

                case .table(_, let headers, let rows):
                    ThreadMarkdownTableView(
                        headers: headers,
                        rows: rows,
                        insideBorderedSurface: insideBorderedSurface
                    )

                case .horizontalRule(_):
                    Divider()
                        .overlay(palette.border.color)
                        .padding(.vertical, 4)
                }
            }
        }
    }
}

/// Horizontally scrollable bounded GFM table (`DESIGN.md §9`, `>= 12pt` reading floor, sparse rows, `LazyVStack`).
private struct ThreadMarkdownTableView: View {
    @Environment(\.goatPalette) private var palette
    let headers: [String]
    let rows: [[String]]
    let insideBorderedSurface: Bool

    var body: some View {
        let totalCells = headers.count * (rows.count + 1)
        if headers.count > MarkdownBlockParser.maxTableColumns
            || rows.count > MarkdownBlockParser.maxTableRows
            || totalCells > MarkdownBlockParser.maxTableTotalCells
        {
            Text((["| " + headers.joined(separator: " | ") + " |"] + rows.map { "| " + $0.joined(separator: " | ") + " |" }).joined(separator: "\n"))
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
        } else {
            let cornerRadius: CGFloat = insideBorderedSurface ? 8 : 10
            ScrollView(.horizontal, showsIndicators: false) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    HStack(alignment: .top, spacing: 0) {
                        ForEach(Array(headers.enumerated()), id: \.offset) { _, header in
                            Text(
                                ThreadInlineMarkdownRenderer.attributedString(
                                    for: header,
                                    palette: palette,
                                    baseFont: Font.system(size: 13, weight: .semibold),
                                    baseColor: palette.foreground.color
                                )
                            )
                            .frame(minWidth: 96, maxWidth: 220, alignment: .leading)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 8)
                        }
                    }
                    .background(insideBorderedSurface ? palette.screen.color : palette.groupedCard.color)

                    ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                        Divider().overlay(palette.border.color)
                        HStack(alignment: .top, spacing: 0) {
                            ForEach(0..<headers.count, id: \.self) { colIndex in
                                let cell = colIndex < row.count ? row[colIndex] : ""
                                Text(
                                    ThreadInlineMarkdownRenderer.attributedString(
                                        for: cell,
                                        palette: palette,
                                        baseFont: GoatTokens.Typography.caption,
                                        baseColor: palette.foreground.color
                                    )
                                )
                                .frame(minWidth: 96, maxWidth: 220, alignment: .leading)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 7)
                                .textSelection(.enabled)
                            }
                        }
                    }
                }
            }
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .strokeBorder(
                        insideBorderedSurface ? Color.clear : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
        }
    }
}

public struct ThreadCodeBlockView: View {
    @Environment(\.goatPalette) private var palette
    public let language: String?
    public let code: String
    public let insideBorderedSurface: Bool
    @State private var didCopy: Bool = false

    public init(language: String?, code: String, insideBorderedSurface: Bool = false) {
        self.language = language
        self.code = code
        self.insideBorderedSurface = insideBorderedSurface
    }

    public var body: some View {
        let cornerRadius: CGFloat = insideBorderedSurface ? 8 : ThreadRNFeedStyle.codeBlockCornerRadius
        let surfaceColor = ThreadRNFeedStyle.mdCodeBg(for: palette).color
        let borderColor = insideBorderedSurface ? Color.clear : ThreadRNFeedStyle.subtleBorder(for: palette).color
        let quietInk = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color

        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Text(language?.isEmpty == false ? (language ?? "code") : "code")
                    .font(ThreadRNFeedStyle.codeHeaderFont)
                    .foregroundStyle(quietInk)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Button {
                    copyToClipboard(code)
                    didCopy = true
                } label: {
                    HStack(spacing: 4) {
                        Image(systemName: didCopy ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 12, weight: .regular))
                        Text(didCopy ? "Copied" : "Copy")
                            .font(ThreadRNFeedStyle.codeHeaderFont)
                    }
                    .foregroundStyle(quietInk)
                    .padding(.horizontal, 6)
                    .frame(height: 28)
                    .contentShape(Rectangle().inset(by: -8))
                }
                .buttonStyle(.plain)
                .accessibilityLabel(didCopy ? "Copied code block" : "Copy code block")
            }
            .padding(.top, 8)
            .padding(.leading, 12)
            .padding(.trailing, 8)

            ScrollView(.horizontal, showsIndicators: false) {
                Text(code.isEmpty ? " " : code)
                    .font(ThreadRNFeedStyle.codeFont)
                    .lineSpacing(ThreadRNFeedStyle.codeLineSpacing)
                    .foregroundStyle(palette.foreground.color)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: true, vertical: true)
                    .textSelection(.enabled)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 10)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(surfaceColor)
        .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                .strokeBorder(borderColor, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .task(id: didCopy) {
            guard didCopy else { return }
            try? await Task.sleep(for: .seconds(1.2))
            if !Task.isCancelled {
                didCopy = false
            }
        }
    }

    private func copyToClipboard(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}

/// Renders a single-layer unified diff card with WCAG 2.2 AA verified addition/deletion washes,
/// context-aware `+++`/`---` header classification, and tabular line stats (`DESIGN.md §9`, Audit-N2 P0-6).
public struct ThreadDiffPreviewCard: View {
    @Environment(\.goatPalette) private var palette
    public let diff: ThreadDiffPreview
    @State private var isExpanded: Bool = true

    public init(diff: ThreadDiffPreview) {
        self.diff = diff
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                isExpanded.toggle()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "doc.text.magnifyingglass")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                    Text(diff.filePath)
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    Text("+\(diff.additions)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.diffAddForeground.color)
                        .goatTabularDigits()
                    Text("-\(diff.deletions)")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.diffRemoveForeground.color)
                        .goatTabularDigits()
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(diff.filePath), \(diff.additions) additions, \(diff.deletions) deletions")
            .accessibilityValue(isExpanded ? "Expanded" : "Collapsed")

            if isExpanded {
                Divider().overlay(ThreadRNFeedStyle.subtleBorder(for: palette).color)
                ScrollView(.horizontal, showsIndicators: false) {
                    VStack(alignment: .leading, spacing: 0) {
                        let classified = ThreadDiffLineKind.classifyUnifiedDiff(diff.unifiedDiff)
                        ForEach(Array(classified.enumerated()), id: \.offset) { _, entry in
                            Text(entry.line.isEmpty ? " " : entry.line)
                                .font(ThreadRNFeedStyle.codeFont)
                                .lineSpacing(ThreadRNFeedStyle.codeLineSpacing)
                                .foregroundStyle(foregroundColor(for: entry.kind))
                                .padding(.horizontal, 12)
                                .padding(.vertical, 2)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(backgroundColor(for: entry.kind))
                                .textSelection(.enabled)
                        }
                    }
                    .fixedSize(horizontal: true, vertical: true)
                    .padding(.vertical, 6)
                }
                .background(ThreadRNFeedStyle.mdCodeBg(for: palette).color)
            }
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: ThreadRNFeedStyle.diffCardCornerRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: ThreadRNFeedStyle.diffCardCornerRadius, style: .continuous)
                .strokeBorder(ThreadRNFeedStyle.subtleBorder(for: palette).color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func foregroundColor(for kind: ThreadDiffLineKind) -> Color {
        switch kind {
        case .addition:
            return palette.diffAddForeground.color
        case .deletion:
            return palette.diffRemoveForeground.color
        case .hunkHeader:
            return palette.diffHunkForeground.color
        case .fileHeader:
            return palette.foregroundMuted.color
        case .context:
            return palette.foreground.color
        }
    }

    private func backgroundColor(for kind: ThreadDiffLineKind) -> Color {
        switch kind {
        case .addition:
            return palette.diffAddSurface.color
        case .deletion:
            return palette.diffRemoveSurface.color
        case .hunkHeader:
            return palette.diffHunkSurface.color
        case .fileHeader, .context:
            return Color.clear
        }
    }
}
