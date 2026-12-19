import SwiftUI

/// Shared layout constants for `GoatChromeComponents`.
public enum GoatChromeMetrics: Sendable {
    /// Minimum readable font size across native iOS chrome (`DESIGN.md` typography floor).
    public static let minimumFontSize: CGFloat = 12
    /// Minimum interactive hit target (`44x44pt` per Apple HIG & WCAG).
    public static let minimumTouchTarget: CGFloat = GoatTokens.Layout.minTouchTarget
    /// Trailing fade mask width for `GoatHorizontalChipStrip` preventing hard right-edge letter clipping.
    public static let chipStripTrailingFadeWidth: CGFloat = 16
    /// Minimum scale factor for 13pt pill text keeping rendered glyphs strictly `>= 12pt` (`13 * 0.93 = 12.09pt`).
    public static let pillMinimumScaleFactor: CGFloat = 0.93
}

/// Plain, borderless button style that strips default SwiftUI chrome without applying `PlainButtonStyle`'s
/// automatic disabled opacity fade (which otherwise reduces WCAG-verified disabled inks below `3.0:1`).
public struct GoatPlainChromeButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .opacity(isEnabled && configuration.isPressed ? 0.86 : 1.0)
    }
}

/// Resolved flat opaque colors for a chrome control state, enabling exact WCAG 2.2 contrast verification.
public struct GoatChromeControlStyle: Sendable, Equatable {
    public let foreground: GoatHexColor
    public let background: GoatHexColor
    public let border: GoatHexColor?

    public init(foreground: GoatHexColor, background: GoatHexColor, border: GoatHexColor?) {
        self.foreground = foreground
        self.background = background
        self.border = border
    }
}

/// Resolved flat opaque colors for `GoatSearchField`, keeping typed text and placeholder WCAG AA compliant.
public struct GoatSearchFieldStyle: Sendable, Equatable {
    public let text: GoatHexColor
    public let placeholder: GoatHexColor
    public let icon: GoatHexColor
    public let background: GoatHexColor
    public let border: GoatHexColor

    public init(
        text: GoatHexColor,
        placeholder: GoatHexColor,
        icon: GoatHexColor,
        background: GoatHexColor,
        border: GoatHexColor
    ) {
        self.text = text
        self.placeholder = placeholder
        self.icon = icon
        self.background = background
        self.border = border
    }
}

/// Deterministic Recessed Precision color resolver for enabled and disabled chrome states across Light and Dark palettes.
public enum GoatChromeStyleResolver: Sendable {
    public static func primaryButton(
        palette: GoatColorPalette,
        isEnabled: Bool
    ) -> GoatChromeControlStyle {
        if isEnabled {
            return GoatChromeControlStyle(
                foreground: palette.primaryForeground,
                background: palette.primary,
                border: nil
            )
        }
        return GoatChromeControlStyle(
            foreground: palette.iconMuted,
            background: palette.rowSelected,
            border: palette.border
        )
    }

    public static func secondaryButton(
        palette: GoatColorPalette,
        isDestructive: Bool = false,
        isEnabled: Bool
    ) -> GoatChromeControlStyle {
        if isEnabled {
            return GoatChromeControlStyle(
                foreground: isDestructive ? palette.danger : palette.foreground,
                background: palette.groupedCard,
                border: palette.border
            )
        }
        return GoatChromeControlStyle(
            foreground: palette.iconMuted,
            background: palette.screen,
            border: palette.border
        )
    }

    public static func iconButton(
        palette: GoatColorPalette,
        isDestructive: Bool = false,
        isEnabled: Bool
    ) -> GoatChromeControlStyle {
        if isEnabled {
            return GoatChromeControlStyle(
                foreground: isDestructive ? palette.danger : palette.icon,
                background: palette.groupedCard,
                border: palette.border
            )
        }
        return GoatChromeControlStyle(
            foreground: palette.iconMuted,
            background: palette.screen,
            border: palette.border
        )
    }

    public static func searchField(
        palette: GoatColorPalette,
        isEnabled: Bool = true
    ) -> GoatSearchFieldStyle {
        if isEnabled {
            return GoatSearchFieldStyle(
                text: palette.foreground,
                placeholder: palette.iconMuted,
                icon: palette.iconMuted,
                background: palette.groupedCard,
                border: palette.border
            )
        }
        return GoatSearchFieldStyle(
            text: palette.iconMuted,
            placeholder: palette.iconMuted,
            icon: palette.iconMuted,
            background: palette.screen,
            border: palette.border
        )
    }

    public static func filterChip(
        palette: GoatColorPalette,
        isSelected: Bool,
        isEnabled: Bool = true
    ) -> GoatChromeControlStyle {
        if !isEnabled {
            return GoatChromeControlStyle(
                foreground: palette.iconMuted,
                background: palette.screen,
                border: palette.border
            )
        }
        if isSelected {
            return GoatChromeControlStyle(
                foreground: palette.primaryForeground,
                background: palette.primary,
                border: nil
            )
        }
        return GoatChromeControlStyle(
            foreground: palette.foreground,
            background: palette.groupedCard,
            border: palette.border
        )
    }
}

/// Neutral-ink primary capsule button (`#15171B` light / `#F1F2F5` dark) meeting the `44pt` touch floor
/// with accessible high-contrast disabled styling in both Light and Dark palettes.
public struct GoatPrimaryButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.isEnabled) private var environmentIsEnabled
    public let title: String
    public let systemImage: String?
    public let isFullWidth: Bool
    public let isDisabled: Bool
    public let action: () -> Void

    public init(
        _ title: String,
        systemImage: String? = nil,
        isFullWidth: Bool = false,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.systemImage = systemImage
        self.isFullWidth = isFullWidth
        self.isDisabled = isDisabled
        self.action = action
    }

    private var isControlEnabled: Bool {
        !isDisabled && environmentIsEnabled
    }

    public var body: some View {
        let style = GoatChromeStyleResolver.primaryButton(
            palette: palette,
            isEnabled: isControlEnabled
        )
        Button(action: action) {
            HStack(spacing: 6) {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 14, weight: .semibold))
                }
                Text(title)
                    .font(GoatTokens.Typography.pill)
                    .lineLimit(1)
                    .minimumScaleFactor(GoatChromeMetrics.pillMinimumScaleFactor)
                    .allowsTightening(true)
            }
            .foregroundStyle(style.foreground.color)
            .padding(.horizontal, 16)
            .frame(
                minWidth: GoatChromeMetrics.minimumTouchTarget,
                maxWidth: isFullWidth ? .infinity : nil,
                minHeight: GoatChromeMetrics.minimumTouchTarget
            )
            .background(
                Capsule(style: .continuous)
                    .fill(style.background.color)
            )
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(
                        style.border?.color ?? Color.clear,
                        lineWidth: style.border == nil ? 0 : GoatTokens.Layout.borderWidth
                    )
            )
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isDisabled)
    }
}

/// Neutral bordered secondary capsule button meeting the `44pt` touch floor with a single crisp capsule stroke.
public struct GoatSecondaryButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.isEnabled) private var environmentIsEnabled
    public let title: String
    public let systemImage: String?
    public let isDestructive: Bool
    public let isFullWidth: Bool
    public let isDisabled: Bool
    public let action: () -> Void

    public init(
        _ title: String,
        systemImage: String? = nil,
        isDestructive: Bool = false,
        isFullWidth: Bool = false,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.systemImage = systemImage
        self.isDestructive = isDestructive
        self.isFullWidth = isFullWidth
        self.isDisabled = isDisabled
        self.action = action
    }

    private var isControlEnabled: Bool {
        !isDisabled && environmentIsEnabled
    }

    public var body: some View {
        let style = GoatChromeStyleResolver.secondaryButton(
            palette: palette,
            isDestructive: isDestructive,
            isEnabled: isControlEnabled
        )
        Button(action: action) {
            HStack(spacing: 6) {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 14, weight: .medium))
                }
                Text(title)
                    .font(GoatTokens.Typography.pill)
                    .lineLimit(1)
                    .minimumScaleFactor(GoatChromeMetrics.pillMinimumScaleFactor)
                    .allowsTightening(true)
            }
            .foregroundStyle(style.foreground.color)
            .padding(.horizontal, 14)
            .frame(
                minWidth: GoatChromeMetrics.minimumTouchTarget,
                maxWidth: isFullWidth ? .infinity : nil,
                minHeight: GoatChromeMetrics.minimumTouchTarget
            )
            .background(
                Capsule(style: .continuous)
                    .fill(style.background.color)
            )
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(
                        (style.border ?? palette.border).color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isDisabled)
    }
}

/// Circular monochrome icon button meeting the `44x44pt` touch floor with accessible enabled and disabled contrast.
public struct GoatIconButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.isEnabled) private var environmentIsEnabled
    public let systemImage: String
    public let accessibilityLabel: String
    public let isDestructive: Bool
    public let isDisabled: Bool
    public let action: () -> Void

    public init(
        systemImage: String,
        accessibilityLabel: String,
        isDestructive: Bool = false,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) {
        self.systemImage = systemImage
        self.accessibilityLabel = accessibilityLabel
        self.isDestructive = isDestructive
        self.isDisabled = isDisabled
        self.action = action
    }

    private var isControlEnabled: Bool {
        !isDisabled && environmentIsEnabled
    }

    public var body: some View {
        let style = GoatChromeStyleResolver.iconButton(
            palette: palette,
            isDestructive: isDestructive,
            isEnabled: isControlEnabled
        )
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(style.foreground.color)
                .frame(
                    minWidth: GoatChromeMetrics.minimumTouchTarget,
                    minHeight: GoatChromeMetrics.minimumTouchTarget
                )
                .background(
                    Circle()
                        .fill(style.background.color)
                )
                .overlay(
                    Circle()
                        .strokeBorder(
                            (style.border ?? palette.border).color,
                            lineWidth: GoatTokens.Layout.borderWidth
                        )
                )
                .contentShape(Circle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isDisabled)
        .accessibilityLabel(accessibilityLabel)
    }
}

/// Neutral search field with plain inner input, WCAG AA placeholder contrast, full-area focus forwarding,
/// clear button, and `44pt` touch height.
public struct GoatSearchField: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.isEnabled) private var environmentIsEnabled
    @FocusState private var isFieldFocused: Bool
    public let placeholder: String
    @Binding public var text: String

    public init(_ placeholder: String, text: Binding<String>) {
        self.placeholder = placeholder
        self._text = text
    }

    public var body: some View {
        let style = GoatChromeStyleResolver.searchField(
            palette: palette,
            isEnabled: environmentIsEnabled
        )
        let showsClearButton = !text.isEmpty && environmentIsEnabled
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(style.icon.color)
            TextField(
                placeholder,
                text: $text,
                prompt: Text(placeholder)
                    .foregroundStyle(style.placeholder.color)
            )
            .font(GoatTokens.Typography.body)
            .foregroundStyle(style.text.color)
            .textFieldStyle(.plain)
            .background(Color.clear)
            .tint(palette.focus.color)
            .focused($isFieldFocused)
            .frame(maxWidth: .infinity, minHeight: GoatChromeMetrics.minimumTouchTarget, alignment: .leading)
            if showsClearButton {
                Button {
                    text = ""
                    isFieldFocused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(style.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, showsClearButton ? 2 : 12)
        .frame(minHeight: GoatChromeMetrics.minimumTouchTarget)
        .background(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(style.background.color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(style.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .onTapGesture {
            if environmentIsEnabled {
                isFieldFocused = true
            }
        }
    }
}

/// LTR- and RTL-aware trailing alpha fade mask keeping content fully opaque until the final `width` points.
/// Renders its internal gradient in fixed `.leftToRight` coordinates so SwiftUI never version-dependently
/// double-flips `LinearGradient` endpoints across iOS/macOS SDK releases.
public struct GoatTrailingFadeMask: View {
    @Environment(\.layoutDirection) private var layoutDirection
    public let width: CGFloat

    public init(width: CGFloat = GoatChromeMetrics.chipStripTrailingFadeWidth) {
        self.width = max(0, width)
    }

    public var body: some View {
        let isRTL = layoutDirection == .rightToLeft
        HStack(spacing: 0) {
            if isRTL {
                if width > 0 {
                    LinearGradient(
                        stops: [
                            .init(color: .clear, location: 0.0),
                            .init(color: .black, location: 1.0),
                        ],
                        startPoint: .leading,
                        endPoint: .trailing
                    )
                    .frame(width: width)
                }
                Rectangle()
                    .fill(Color.black)
            } else {
                Rectangle()
                    .fill(Color.black)
                if width > 0 {
                    LinearGradient(
                        stops: [
                            .init(color: .black, location: 0.0),
                            .init(color: .clear, location: 1.0),
                        ],
                        startPoint: .leading,
                        endPoint: .trailing
                    )
                    .frame(width: width)
                }
            }
        }
        .environment(\.layoutDirection, .leftToRight)
    }
}

/// Horizontally scrolling chip strip with a subtle 16pt trailing fade mask (LTR & RTL aware)
/// so edge chips never hard-clip text.
public struct GoatHorizontalChipStrip<Content: View>: View {
    public let spacing: CGFloat
    public let horizontalPadding: CGFloat
    public let trailingFadeWidth: CGFloat
    private let content: Content

    public init(
        spacing: CGFloat = 8,
        horizontalPadding: CGFloat = GoatTokens.Layout.screenHorizontalPadding,
        trailingFadeWidth: CGFloat = GoatChromeMetrics.chipStripTrailingFadeWidth,
        @ViewBuilder content: () -> Content
    ) {
        self.spacing = spacing
        self.horizontalPadding = horizontalPadding
        self.trailingFadeWidth = max(0, trailingFadeWidth)
        self.content = content()
    }

    public var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: spacing) {
                content
            }
            .padding(.leading, horizontalPadding)
            .padding(.trailing, max(horizontalPadding, trailingFadeWidth))
        }
        .mask {
            GoatTrailingFadeMask(width: trailingFadeWidth)
        }
    }
}

/// Neutral filter chip keeping selected state in theme-relative ink, single-line pill geometry, and `44pt` hit height.
public struct GoatFilterChip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.isEnabled) private var environmentIsEnabled
    public let title: String
    public let count: Int?
    public let isSelected: Bool
    public let action: () -> Void

    public init(
        _ title: String,
        count: Int? = nil,
        isSelected: Bool,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.count = count
        self.isSelected = isSelected
        self.action = action
    }

    public var body: some View {
        let style = GoatChromeStyleResolver.filterChip(
            palette: palette,
            isSelected: isSelected,
            isEnabled: environmentIsEnabled
        )
        Button(action: action) {
            HStack(spacing: 5) {
                Text(title)
                    .font(GoatTokens.Typography.pill)
                    .lineLimit(1)
                if let count {
                    Text("\(count)")
                        .font(GoatTokens.Typography.badge)
                        .goatTabularDigits()
                        .lineLimit(1)
                }
            }
            .fixedSize(horizontal: true, vertical: false)
            .foregroundStyle(style.foreground.color)
            .padding(.horizontal, 13)
            .padding(.vertical, 8)
            .background(
                Capsule(style: .continuous)
                    .fill(style.background.color)
            )
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(
                        style.border?.color ?? Color.clear,
                        lineWidth: style.border == nil ? 0 : GoatTokens.Layout.borderWidth
                    )
            )
            .frame(
                minWidth: GoatChromeMetrics.minimumTouchTarget,
                minHeight: GoatChromeMetrics.minimumTouchTarget
            )
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// Route badge displaying Direct LAN / Tailscale Direct / Pen Relay with optional RTT in tabular digits on one line.
public struct GoatRouteBadge: View {
    @Environment(\.goatPalette) private var palette
    public let routeKind: ConnectionRouteKind
    public let latencyMillis: Int?

    public init(routeKind: ConnectionRouteKind, latencyMillis: Int? = nil) {
        self.routeKind = routeKind
        self.latencyMillis = latencyMillis
    }

    public var body: some View {
        HStack(spacing: 5) {
            Image(systemName: routeKind.sfSymbol)
                .font(.system(size: GoatChromeMetrics.minimumFontSize, weight: .semibold))
                .foregroundStyle(routeColor)
            Text(routeKind.rawValue)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            if let latencyMillis {
                Text("\(latencyMillis)ms")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
            }
        }
        .fixedSize(horizontal: true, vertical: false)
        .padding(.horizontal, 9)
        .padding(.vertical, 4)
        .background(
            Capsule(style: .continuous)
                .fill(palette.groupedCard.color)
        )
        .overlay(
            Capsule(style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
        .layoutPriority(1)
    }

    private var routeColor: Color {
        switch routeKind {
        case .directLAN, .tailscaleDirect:
            return palette.statusOnline.color
        case .penRelay:
            return palette.focus.color
        }
    }
}

/// Structured neutral skeleton placeholder for loading lists (UX-STATE-01).
public struct GoatLoadingSkeletonView: View {
    @Environment(\.goatPalette) private var palette
    public let label: String
    public let rowCount: Int

    public init(label: String, rowCount: Int = 3) {
        self.label = label
        self.rowCount = rowCount
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                HStack(spacing: 8) {
                    ProgressView().tint(palette.primary.color)
                    Text(label)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.bottom, 4)

                ForEach(0..<rowCount, id: \.self) { _ in
                    VStack(alignment: .leading, spacing: 10) {
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .fill(palette.groupedCard.color)
                            .frame(width: 180, height: 14)
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .fill(palette.groupedCard.color)
                            .frame(maxWidth: .infinity)
                            .frame(height: 12)
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .fill(palette.groupedCard.color)
                            .frame(width: 110, height: 12)
                    }
                    .padding(GoatTokens.Layout.cardPadding)
                    .goatCardStyle(palette)
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(label)
    }
}

/// Recoverable error state with explicit Retry and optional secondary action.
public struct GoatErrorStateView: View {
    @Environment(\.goatPalette) private var palette
    public let symbolName: String
    public let title: String
    public let message: String
    public let retryTitle: String
    public let onRetry: () -> Void
    public let secondaryTitle: String?
    public let onSecondary: (() -> Void)?

    public init(
        symbolName: String = "exclamationmark.triangle",
        title: String,
        message: String,
        retryTitle: String = "Retry",
        onRetry: @escaping () -> Void,
        secondaryTitle: String? = nil,
        onSecondary: (() -> Void)? = nil
    ) {
        self.symbolName = symbolName
        self.title = title
        self.message = message
        self.retryTitle = retryTitle
        self.onRetry = onRetry
        self.secondaryTitle = secondaryTitle
        self.onSecondary = onSecondary
    }

    public var body: some View {
        VStack(spacing: 12) {
            Image(systemName: symbolName)
                .font(.system(size: 26, weight: .medium))
                .foregroundStyle(palette.warning.color)
            Text(title)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 310)
            HStack(spacing: 10) {
                GoatPrimaryButton(retryTitle, action: onRetry)
                if let secondaryTitle, let onSecondary {
                    GoatSecondaryButton(secondaryTitle, action: onSecondary)
                }
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// Empty state explaining why the surface is empty and offering the next concrete action.
public struct GoatEmptyStateView: View {
    @Environment(\.goatPalette) private var palette
    public let symbolName: String
    public let title: String
    public let subtitle: String
    public let actionTitle: String?
    public let onAction: (() -> Void)?

    public init(
        symbolName: String,
        title: String,
        subtitle: String,
        actionTitle: String? = nil,
        onAction: (() -> Void)? = nil
    ) {
        self.symbolName = symbolName
        self.title = title
        self.subtitle = subtitle
        self.actionTitle = actionTitle
        self.onAction = onAction
    }

    public var body: some View {
        VStack(spacing: 12) {
            Image(systemName: symbolName)
                .font(.system(size: 28, weight: .regular))
                .foregroundStyle(palette.iconMuted.color)
            Text(title)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
            Text(subtitle)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 290)
            if let actionTitle, let onAction {
                GoatPrimaryButton(actionTitle, action: onAction)
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
