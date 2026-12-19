import SwiftUI

/// Interactive notification row supporting Mark Read/Unread, Mute/Unmute, and Deep-Link open.
public struct NotificationInboxCardView: View {
    @Environment(\.goatPalette) private var palette
    public let item: NotificationInboxItem
    public let isBusy: Bool
    public let onOpen: () -> Void
    public let onToggleRead: () -> Void
    public let onToggleMute: () -> Void

    public init(
        item: NotificationInboxItem,
        isBusy: Bool,
        onOpen: @escaping () -> Void,
        onToggleRead: @escaping () -> Void,
        onToggleMute: @escaping () -> Void
    ) {
        self.item = item
        self.isBusy = isBusy
        self.onOpen = onOpen
        self.onToggleRead = onToggleRead
        self.onToggleMute = onToggleMute
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: item.category.sfSymbol)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(categoryColor)
                    .frame(width: 30, height: 30)
                    .background(palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        if !item.isRead {
                            Circle()
                                .fill(palette.attention.color)
                                .frame(width: 7, height: 7)
                        }
                        Text(item.title)
                            .font(GoatTokens.Typography.rowTitle)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(2)
                    }
                    Text(item.body)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(3)
                }

                Spacer(minLength: 4)

                Text(item.ageLabel)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            HStack(spacing: 6) {
                Text("\(item.category.rawValue) · \(item.sourceLabel) · \(item.machineName)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                if item.requiresBiometricApproval {
                    Image(systemName: "faceid")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.focus.color)
                }
                Spacer()
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    GoatPrimaryButton("Open", systemImage: "arrow.up.right", isDisabled: isBusy, action: onOpen)
                    GoatSecondaryButton(
                        item.isRead ? "Mark Unread" : "Mark Read",
                        systemImage: item.isRead ? "envelope.badge" : "envelope.open",
                        isDisabled: isBusy,
                        action: onToggleRead
                    )
                    GoatSecondaryButton(
                        item.isMuted ? "Unmute" : "Mute",
                        systemImage: item.isMuted ? "bell" : "bell.slash",
                        isDisabled: isBusy,
                        action: onToggleMute
                    )
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private var categoryColor: Color {
        switch item.category {
        case .approval:
            return palette.attention.color
        case .mention:
            return palette.focus.color
        case .runAlert:
            return palette.warning.color
        case .system:
            return palette.iconMuted.color
        }
    }
}
