import SwiftUI

/// Copy matching RN `GoatBotUnreadMarker.tsx:26-209`.
public enum GoatBotUnreadCopy {
    public static var dividerLabel: String { BotL10n.chatUnreadDivider(GoatL10n.activeLocale) }
    public static var dividerAccessibilityLabel: String { BotL10n.chatUnreadDividerLabel(GoatL10n.activeLocale) }
    public static var hideNewMessagesLabel: String { BotL10n.chatUnreadHide(GoatL10n.activeLocale) }

    public static func newMessages(_ count: Int) -> String {
        BotL10n.chatUnreadCount(count, GoatL10n.activeLocale)
    }

    public static func unreadPillAccessibilityLabel(_ count: Int) -> String {
        BotL10n.chatUnreadJumpFirst(newMessages(count), GoatL10n.activeLocale)
    }

    public static func newBelowPillAccessibilityLabel(_ count: Int) -> String {
        BotL10n.chatUnreadJumpNewest(newMessages(count), GoatL10n.activeLocale)
    }
}

/// RN `GoatBotUnreadDividerRow` (`GoatBotUnreadMarker.tsx:120-149`):
/// centered `"New"` label flanked by hairline rules at the last-visited boundary.
struct GoatBotUnreadDividerView: View {
    @Environment(\.goatPalette) private var palette
    let count: Int

    var body: some View {
        HStack(spacing: 8) {
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)
            Text(GoatBotUnreadCopy.dividerLabel)
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: true, vertical: false)
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(GoatBotUnreadCopy.dividerAccessibilityLabel)
        .accessibilityValue(count > 0 ? GoatBotUnreadCopy.newMessages(count) : "")
    }
}

/// RN `GoatBotUnreadPill` (`GoatBotUnreadMarker.tsx:152-186`):
/// floats at the top of the conversation while unread bot replies sit above the viewport.
struct GoatBotUnreadPillView: View {
    @Environment(\.goatPalette) private var palette
    let count: Int
    let onJump: () -> Void
    let onDismiss: () -> Void

    var body: some View {
        HStack(spacing: 0) {
            Button(action: onJump) {
                HStack(spacing: 6) {
                    Image(systemName: "arrow.up")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                    Text(GoatBotUnreadCopy.newMessages(count))
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }
                .padding(.leading, 16)
                .padding(.trailing, 8)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatBotUnreadCopy.unreadPillAccessibilityLabel(count))

            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(GoatBotUnreadCopy.hideNewMessagesLabel)
        }
        .background(palette.screen.color, in: Capsule())
        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
        .shadow(color: Color.black.opacity(0.08), radius: 10, x: 0, y: 4)
        .padding(.top, 8)
    }
}

/// Stands where messages are missing, in the words of a thread (`ThreadHistoryGap`).
struct GoatBotHistoryGapView: View {
    @Environment(\.goatPalette) private var palette

    var body: some View {
        Text(verbatim: ThreadParsedPage.gapNotice)
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 10)
    }
}

/// RN `GoatBotNewBelowPill` (`GoatBotUnreadMarker.tsx:192-210`):
/// floats just above the composer while new bot replies wait below as the person reads further up.
struct GoatBotNewBelowPillView: View {
    @Environment(\.goatPalette) private var palette
    let count: Int
    let onPress: () -> Void

    var body: some View {
        Button(action: onPress) {
            HStack(spacing: 6) {
                Image(systemName: "arrow.down")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.icon.color)
                Text(GoatBotUnreadCopy.newMessages(count))
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
            }
            .padding(.horizontal, 16)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.screen.color, in: Capsule())
            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
            .shadow(color: Color.black.opacity(0.08), radius: 10, x: 0, y: 4)
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatBotUnreadCopy.newBelowPillAccessibilityLabel(count))
        .padding(.bottom, 8)
    }
}
