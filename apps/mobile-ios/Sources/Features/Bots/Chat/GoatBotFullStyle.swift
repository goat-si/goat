import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// GOAT Bot geometry, each value from the RN or native-feed source cited beside it.
enum GoatBotFullMetrics {
    /// FeedCells.swift:185-186 (native feed gutter and vertical inset).
    static let feedGutter: CGFloat = 16
    static let assistantVerticalInset: CGFloat = 6
    /// FeedCells.swift:248-273 (native user bubble).
    static let userBubbleRadius: CGFloat = 18
    static let userBubblePadding = EdgeInsets(top: 10, leading: 14, bottom: 10, trailing: 14)
    static let userBubbleMaxFraction: CGFloat = 0.82
    /// RN GoatBotCard (GoatBotMessageParts.tsx:96-125): 18pt radius, 6pt inner-left grouped corner, 88% prose max-width.
    static let botBubbleRadius: CGFloat = 18
    static let botGroupedInnerRadius: CGFloat = 6
    static let botBubblePadding = EdgeInsets(top: 10, leading: 14, bottom: 10, trailing: 14)
    static let botBubbleMaxFraction: CGFloat = 0.88
    /// Trailing feed items materialized eagerly inside `LazyVStack` so live thinking/streaming never blanks the bottom viewport.
    static let eagerTrailingItemCount: Int = 12
    static let pendingOpacity: Double = 0.6
    /// TurnArtifactChip.tsx:24 (min-h 44, rounded-xl, px-3 py-2).
    static let artifactRadius: CGFloat = 12
    /// PendingApprovalCard.tsx:297-299 (rounded-[20px] p-4 gap-3).
    static let approvalRadius: CGFloat = 20
    static let approvalPadding: CGFloat = 16
    /// ChildThreadApprovals.tsx:117 (approvals scroll cap above the composer).
    static let approvalsMaxHeight: CGFloat = 240
    /// MobileProactiveBriefingCard.tsx:258 (mx-3 my-2 rounded-[14px] p-3.5) and item rounded-xl p-3.
    static let briefingRadius: CGFloat = 14
    static let briefingPadding: CGFloat = 14
    static let briefingItemRadius: CGFloat = 12
    /// mobileBotHomeLayout.tsx (radius-16 hairline cards, px-4 py-3, 44pt section header).
    static let homeCardRadius: CGFloat = 16
    static let homeSectionHeaderHeight: CGFloat = 44
    /// MobileBotChatSwitcher.tsx:155 (minHeight 44, paddingHorizontal 14, maxWidth 200).
    static let chatChipMaxWidth: CGFloat = 200
    /// ComposerAttachmentStrip.tsx:404-450 (72pt tiles, radius 16, gap 10, 22pt remove).
    static let attachmentTile: CGFloat = 72
    static let attachmentRadius: CGFloat = 16
    static let attachmentRemove: CGFloat = 22
    /// MobileBotLiveStatusFooter.tsx (5pt dots).
    static let liveDot: CGFloat = 5
}

/// RN person-message colours (generated-uniwind-themes.css:19-20 light, :201-202 dark).
/// Uses `palette.isDark` so ALL 6 curated dark palettes (plus `.dark`) get the high-contrast
/// `#3B3C3F` / `#F1F2F5` bubble instead of falling back to `#15171B` on `#16171A` (`P0-02`).
struct GoatBotPersonMessageColors {
    let fillHex: GoatHexColor
    let inkHex: GoatHexColor
    var fill: Color { fillHex.color }
    var ink: Color { inkHex.color }

    init(palette: GoatColorPalette) {
        if palette.isDark {
            fillHex = GoatHexColor(hex: 0x3B3C3F)
            inkHex = GoatHexColor(hex: 0xF1F2F5)
        } else {
            fillHex = GoatHexColor(hex: 0x15171B)
            inkHex = GoatHexColor(hex: 0xFBFCFD)
        }
    }
}

/// RN bot-message surface (`GoatBotCard`, `GoatBotMessageParts.tsx:96-125`):
/// quiet tactile monochrome card surface with hairline rim so consecutive bot replies read as distinct bubbles.
struct GoatBotAssistantMessageColors {
    let fill: Color
    let border: Color

    init(palette: GoatColorPalette, isFailure: Bool = false) {
        if palette.isDark {
            fill = palette.card.color
            border = isFailure ? palette.danger.color.opacity(0.45) : palette.border.color
        } else {
            fill = GoatHexColor(hex: 0xF5F6F8).color
            border = isFailure ? palette.danger.color.opacity(0.40) : palette.border.color
        }
    }
}

extension GoatBotGroupPosition {
    /// RN `goatBotGroupedCornerStyle`: softens touching inner-left corners (6pt) for consecutive grouped bot bubbles.
    func assistantBubbleShape() -> UnevenRoundedRectangle {
        let outer = GoatBotFullMetrics.botBubbleRadius
        let inner = GoatBotFullMetrics.botGroupedInnerRadius
        switch self {
        case .single:
            return UnevenRoundedRectangle(
                topLeadingRadius: outer,
                bottomLeadingRadius: outer,
                bottomTrailingRadius: outer,
                topTrailingRadius: outer,
                style: .continuous
            )
        case .first:
            return UnevenRoundedRectangle(
                topLeadingRadius: outer,
                bottomLeadingRadius: inner,
                bottomTrailingRadius: outer,
                topTrailingRadius: outer,
                style: .continuous
            )
        case .middle:
            return UnevenRoundedRectangle(
                topLeadingRadius: inner,
                bottomLeadingRadius: inner,
                bottomTrailingRadius: outer,
                topTrailingRadius: outer,
                style: .continuous
            )
        case .last:
            return UnevenRoundedRectangle(
                topLeadingRadius: inner,
                bottomLeadingRadius: outer,
                bottomTrailingRadius: outer,
                topTrailingRadius: outer,
                style: .continuous
            )
        }
    }
}

private struct GoatBotHeadlessRenderKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// True for ImageRenderer proofs: floating chrome then uses the material fallback (charter §2).
    var goatBotHeadlessRender: Bool {
        get { self[GoatBotHeadlessRenderKey.self] }
        set { self[GoatBotHeadlessRenderKey.self] = newValue }
    }
}

/// Floating chrome: Liquid Glass on iOS 26 / macOS 26 when transparency is enabled,
/// else opaque card surface (`INV-06`) with a hairline rim and a soft shadow.
struct GoatBotFloatingChrome<S: InsettableShape>: ViewModifier {
    @Environment(\.goatBotHeadlessRender) private var headless
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.goatPalette) private var palette
    let shape: S

    func body(content: Content) -> some View {
        if !headless, !reduceTransparency, #available(iOS 26, macOS 26, *) {
            content.glassEffect(.regular, in: shape)
        } else {
            content
                .background(palette.card.color, in: shape)
                .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                .shadow(color: Color.black.opacity(0.10), radius: 16, x: 0, y: 8)
        }
    }
}

/// Groups neighbouring glass shapes so they blend (GlassEffectContainer) where Liquid Glass is available.
struct GoatBotGlassGroup<Content: View>: View {
    @Environment(\.goatBotHeadlessRender) private var headless
    let spacing: CGFloat
    @ViewBuilder let content: () -> Content

    var body: some View {
        if !headless, #available(iOS 26, macOS 26, *) {
            GlassEffectContainer(spacing: spacing) { content() }
        } else {
            content()
        }
    }
}

extension View {
    func goatBotFloatingChrome<S: InsettableShape>(_ shape: S) -> some View {
        modifier(GoatBotFloatingChrome(shape: shape))
    }

    /// Opaque grouped card of the bot sheet (hairline border, grouped fill).
    func goatBotHomeCard(_ palette: GoatColorPalette) -> some View {
        self
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.homeCardRadius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: GoatBotFullMetrics.homeCardRadius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
    }
}

@MainActor
enum GoatBotPasteboard {
    static func copy(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #endif
    }
}

/// RN primary / secondary Button (components/ui/Button.tsx): full pill, 48pt minimum, compact side padding.
struct GoatBotPillButton: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    let isPrimary: Bool
    let isDisabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(label)
                .font(.subheadline.weight(isPrimary ? .semibold : .medium))
                .foregroundStyle(foreground)
                .lineLimit(1)
                .padding(.horizontal, 16)
                .frame(minHeight: 48)
                .background(background, in: Capsule())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
    }

    private var foreground: Color {
        if isDisabled { return palette.foregroundMuted.color }
        return isPrimary ? palette.primaryForeground.color : palette.foreground.color
    }

    private var background: Color {
        if isDisabled { return palette.rowSelected.color }
        return isPrimary ? palette.primary.color : palette.groupedCard.color
    }
}

