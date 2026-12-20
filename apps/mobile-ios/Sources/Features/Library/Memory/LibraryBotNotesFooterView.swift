import SwiftUI

/// RN `MobileBotMemory` footer inside Library > Memory (`MobileBotMemory.tsx:114-205`,
/// `MobileBotPanelEmpty.tsx:1-11`): explains how GOAT Bot uses notes and shows the left-aligned
/// empty state ("No notes yet" / "Ask GOAT Bot to remember a standing rule.") or offline notice.
public struct LibraryBotNotesFooterView: View {
    @Environment(\.goatPalette) private var palette
    public let connected: Bool
    public let botName: String
    public let notes: [String]

    public static let usageCopy =
        "GOAT Bot uses notes from its next conversation session. Notes are shared with Slack and iMessage."
    public static let emptyTitle = "No notes yet"

    public static func emptyDetail(botName: String = "GOAT Bot") -> String {
        "Ask \(botName) to remember a standing rule."
    }

    public static func offlineCopy(botName: String = "GOAT Bot") -> String {
        "Notes are unavailable while \(botName) is offline."
    }

    public init(
        connected: Bool,
        botName: String = "GOAT Bot",
        notes: [String] = []
    ) {
        self.connected = connected
        self.botName = botName
        self.notes = notes
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 8) {
                GoatBotChipGlyph(kind: .book, size: 16)
                    .foregroundStyle(palette.iconMuted.color)
                    .padding(.top, 2)
                    .accessibilityHidden(true)

                Text(Self.usageCopy)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }

            if !connected {
                Text(Self.offlineCopy(botName: botName))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            } else if notes.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text(Self.emptyTitle)
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(Self.emptyDetail(botName: botName))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.vertical, 6)
                .accessibilityIdentifier("library-bot-notes-empty")
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(notes.enumerated()), id: \.offset) { index, note in
                        if index > 0 {
                            Rectangle()
                                .fill(palette.hairlineColor)
                                .frame(height: GoatTokens.Layout.hairlineWidth)
                        }
                        Text(note)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.vertical, 10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
        .padding(.vertical, 8)
    }
}
