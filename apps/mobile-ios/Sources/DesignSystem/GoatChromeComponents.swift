import SwiftUI

/// Neutral-ink primary capsule button (`#0D0D0D` light / `#ECECEC` dark) meeting the `44pt` touch floor.
public struct GoatPrimaryButton: View {
    @Environment(\.goatPalette) private var palette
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

    public var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 14, weight: .semibold))
                }
                Text(title)
                    .font(GoatTokens.Typography.pill)
            }
            .foregroundStyle(palette.primaryForeground.color)
            .padding(.horizontal, 16)
            .frame(maxWidth: isFullWidth ? .infinity : nil)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.primary.color.opacity(isDisabled ? 0.45 : 1.0))
            .clipShape(Capsule())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
    }
}

/// Neutral bordered secondary capsule button meeting the `44pt` touch floor.
public struct GoatSecondaryButton: View {
    @Environment(\.goatPalette) private var palette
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

    public var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 14, weight: .medium))
                }
                Text(title)
                    .font(GoatTokens.Typography.pill)
            }
            .foregroundStyle(isDestructive ? palette.danger.color : palette.foreground.color)
            .padding(.horizontal, 14)
            .frame(maxWidth: isFullWidth ? .infinity : nil)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .opacity(isDisabled ? 0.45 : 1.0)
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
    }
}

/// Neutral search field with clear button and `44pt` touch height.
public struct GoatSearchField: View {
    @Environment(\.goatPalette) private var palette
    public let placeholder: String
    @Binding public var text: String

    public init(_ placeholder: String, text: Binding<String>) {
        self.placeholder = placeholder
        self._text = text
    }

    public var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
            TextField(placeholder, text: $text)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
            if !text.isEmpty {
                Button {
                    text = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 15))
                        .foregroundStyle(palette.iconMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, text.isEmpty ? 12 : 2)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

/// Neutral filter chip keeping selected state in theme-relative ink and enforcing `44pt` hit height.
public struct GoatFilterChip: View {
    @Environment(\.goatPalette) private var palette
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
        Button(action: action) {
            HStack(spacing: 5) {
                Text(title)
                    .font(GoatTokens.Typography.pill)
                if let count {
                    Text("\(count)")
                        .font(GoatTokens.Typography.badge)
                        .goatTabularDigits()
                }
            }
            .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
            .padding(.horizontal, 13)
            .padding(.vertical, 8)
            .background(isSelected ? palette.primary.color : palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(
                        isSelected ? Color.clear : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// Route badge displaying Direct LAN / Tailscale Direct / Pen Relay with optional RTT in tabular digits.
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
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(routeColor)
            Text(routeKind.rawValue)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foreground.color)
            if let latencyMillis {
                Text("\(latencyMillis)ms")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 4)
        .background(palette.groupedCard.color)
        .clipShape(Capsule())
        .overlay(
            Capsule()
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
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
                            .frame(width: 110, height: 11)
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
