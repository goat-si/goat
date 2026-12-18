import SwiftUI

/// Multi-host card displaying route status badge, latency/online indicators, and host actions.
public struct MachineHostCardView: View {
    @Environment(\.goatPalette) private var palette
    public let host: MachineHostItem
    public let isBusy: Bool
    public let onSelect: () -> Void
    public let onSetHome: () -> Void
    public let onReconnect: () -> Void
    public let onForget: () -> Void

    public init(
        host: MachineHostItem,
        isBusy: Bool,
        onSelect: @escaping () -> Void,
        onSetHome: @escaping () -> Void,
        onReconnect: @escaping () -> Void,
        onForget: @escaping () -> Void
    ) {
        self.host = host
        self.isBusy = isBusy
        self.onSelect = onSelect
        self.onSetHome = onSetHome
        self.onReconnect = onReconnect
        self.onForget = onForget
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Circle()
                    .fill(statusColor)
                    .frame(width: 9, height: 9)
                    .padding(.top, 6)

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(host.name)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                        if host.isHomeHost {
                            badgePill("Home", highlighted: true)
                        }
                        if host.isSelected {
                            badgePill("Active", highlighted: false)
                        }
                    }
                    Text("\(host.osLabel) · \(host.hostAddress)")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }

                Spacer(minLength: 6)

                Text(host.statusDisplayLabel)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(statusColor)
            }

            HStack(spacing: 8) {
                GoatRouteBadge(routeKind: host.routeKind, latencyMillis: host.latencyMillis)
                Spacer()
                Text("\(host.activeBotCount) bots · \(host.activeThreadCount) threads")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    if !host.isSelected {
                        GoatPrimaryButton("Select", isDisabled: isBusy, action: onSelect)
                    }
                    if !host.isHomeHost {
                        GoatSecondaryButton("Set Home", systemImage: "house", isDisabled: isBusy, action: onSetHome)
                    }
                    if host.status != .online {
                        GoatSecondaryButton(
                            "Reconnect",
                            systemImage: "arrow.triangle.2.circlepath",
                            isDisabled: isBusy,
                            action: onReconnect
                        )
                    }
                    GoatSecondaryButton(
                        "Forget",
                        systemImage: "trash",
                        isDestructive: true,
                        isDisabled: isBusy,
                        action: onForget
                    )
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func badgePill(_ label: String, highlighted: Bool) -> some View {
        Text(label)
            .font(GoatTokens.Typography.badge)
            .foregroundStyle(highlighted ? palette.primaryForeground.color : palette.foreground.color)
            .padding(.horizontal, 8)
            .padding(.vertical, 2)
            .background(highlighted ? palette.primary.color : palette.groupedCard.color)
            .clipShape(Capsule())
    }

    private var statusColor: Color {
        switch host.status {
        case .online:
            return palette.statusOnline.color
        case .connecting, .degraded:
            return palette.warning.color
        case .offline:
            return palette.iconMuted.color
        case .authExpired:
            return palette.danger.color
        }
    }
}

/// Reversible card listing forgotten machines that can be re-added with one tap.
public struct ForgottenMachineRowView: View {
    @Environment(\.goatPalette) private var palette
    public let host: MachineHostItem
    public let isBusy: Bool
    public let onReAdd: () -> Void

    public init(host: MachineHostItem, isBusy: Bool, onReAdd: @escaping () -> Void) {
        self.host = host
        self.isBusy = isBusy
        self.onReAdd = onReAdd
    }

    public var body: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(host.name)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                Text("\(host.routeKind.rawValue) · \(host.hostAddress)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 8)
            GoatSecondaryButton("Re-add", systemImage: "plus.circle", isDisabled: isBusy, action: onReAdd)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }
}
