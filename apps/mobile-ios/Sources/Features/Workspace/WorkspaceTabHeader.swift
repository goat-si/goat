import SwiftUI

/// Shared `52pt` top header across Bots, Threads, Inbox, and Library tabs so tab switches never shift chrome.
/// Mirrors `apps/mobile/src/features/workspace/WorkspaceTabHeader.tsx:21-91`.
public struct WorkspaceTabHeader<CenterContent: View>: View {
    @Environment(\.goatPalette) private var palette

    public let accountInitials: String
    public let trailingSymbol: String
    public let trailingAccessibilityLabel: String
    public let onAccountTap: () -> Void
    public let onTrailingTap: () -> Void
    @ViewBuilder public let center: () -> CenterContent

    public init(
        accountInitials: String,
        trailingSymbol: String,
        trailingAccessibilityLabel: String,
        onAccountTap: @escaping () -> Void,
        onTrailingTap: @escaping () -> Void,
        @ViewBuilder center: @escaping () -> CenterContent
    ) {
        self.accountInitials = accountInitials
        self.trailingSymbol = trailingSymbol
        self.trailingAccessibilityLabel = trailingAccessibilityLabel
        self.onAccountTap = onAccountTap
        self.onTrailingTap = onTrailingTap
        self.center = center
    }

    public var body: some View {
        HStack(spacing: 8) {
            Button(action: onAccountTap) {
                Text(accountInitials)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.primaryForeground.color)
                    .frame(width: 32, height: 32)
                    .background(palette.primary.color)
                    .clipShape(Circle())
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Account and connections")

            Spacer(minLength: 4)

            center()
                .frame(maxWidth: .infinity)

            Spacer(minLength: 4)

            Button(action: onTrailingTap) {
                Image(systemName: trailingSymbol)
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(
                        width: GoatTokens.Layout.headerActionButtonSize,
                        height: GoatTokens.Layout.headerActionButtonSize
                    )
                    .background(palette.groupedCard.color)
                    .clipShape(Circle())
                    .overlay(
                        Circle()
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel(trailingAccessibilityLabel)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
        .background(palette.screen.color)
    }
}

/// Neutral chrome pill displaying the active machine, route badge icon, and semantic connectivity dot.
public struct WorkspaceMachinePill: View {
    @Environment(\.goatPalette) private var palette

    public let machine: MachineSummary?
    public let onTap: () -> Void

    public init(machine: MachineSummary?, onTap: @escaping () -> Void) {
        self.machine = machine
        self.onTap = onTap
    }

    public var body: some View {
        Button(action: onTap) {
            HStack(spacing: 6) {
                Circle()
                    .fill(statusColor)
                    .frame(width: 8, height: 8)
                Text(machine?.name ?? "Pair a machine")
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                if let routeKind = machine?.routeKind {
                    Image(systemName: routeKind.sfSymbol)
                        .font(.system(size: 10, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                }
                Image(systemName: "chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background(palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
        }
        .buttonStyle(.plain)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .accessibilityLabel(machine.map { "Active machine \($0.name), \($0.routeKind.rawValue)" } ?? "Pair a machine")
    }

    private var statusColor: Color {
        guard let machine else { return palette.iconMuted.color }
        switch machine.status {
        case .online:
            return palette.statusOnline.color
        case .connecting, .degraded:
            return palette.attention.color
        case .offline, .authExpired:
            return palette.danger.color
        }
    }
}
