import SwiftUI

/// Classification and copy for `session_cleared:` timeline dividers matching RN
/// `apps/mobile/src/components/SessionClearedDividerRow.tsx:7-15`.
public enum SessionClearedDividerLogic {
    private static let prefix = "session_cleared:"
    private static let botResetPrefix = "session_cleared:bot_session_reset:"

    public static func isSessionClearedEntryID(_ id: String) -> Bool {
        id.hasPrefix(prefix)
    }

    public static func isBotSessionReset(_ id: String) -> Bool {
        id.hasPrefix(botResetPrefix)
    }

    public static func label(for entryID: String, locale: Locale = GoatL10n.activeLocale) -> String {
        let isKo = GoatSupportedLocale.resolve(from: locale) == .ko
        if isBotSessionReset(entryID) {
            return isKo ? "봇 세션 초기화됨" : "Bot session reset"
        }
        return isKo ? "컨텍스트 초기화됨" : "Context cleared"
    }
}

/// Horizontal hairline divider rendered in Normal Threads whenever the active session context was cleared
/// (`clear_session` / `session.cleared`, RN `SessionClearedDividerRow.tsx` + `thread-work-log.tsx:1238-1239`).
public struct SessionClearedDividerView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let entryID: String

    public init(entryID: String) {
        self.entryID = entryID
    }

    private var label: String {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return SessionClearedDividerLogic.label(for: entryID, locale: effectiveLocale)
    }

    public var body: some View {
        HStack(spacing: 12) {
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.borderWidth)
                .frame(maxWidth: .infinity)
            HStack(spacing: 6) {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(label)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.borderWidth)
                .frame(maxWidth: .infinity)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 10)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
    }
}
