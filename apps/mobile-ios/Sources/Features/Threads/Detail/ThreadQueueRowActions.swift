import SwiftUI

/// One control of a queued message, in the thread's queue strip or the bot's queued tray.
public enum ThreadQueueRowAction: Equatable, Sendable, Hashable {
    case steerNow, retry, edit, moveUp, moveDown, delete
}

/// Which controls of a queued message sit on its row and which wait in its More menu. Five 32 pt icons in a row were
/// easy to miss and put Delete next to Edit, so a row keeps one 44 pt action and the rest, Delete last and set apart,
/// go behind More.
public struct ThreadQueueRowActionLayout: Equatable, Sendable {
    public let inline: [ThreadQueueRowAction]
    public let menu: [ThreadQueueRowAction]

    /// `available` lists the row's actions other than Delete, most useful first. The first stays on the row.
    public static func split(_ available: [ThreadQueueRowAction]) -> ThreadQueueRowActionLayout {
        let rest = available.filter { $0 != .delete }
        return ThreadQueueRowActionLayout(inline: Array(rest.prefix(1)), menu: Array(rest.dropFirst()) + [.delete])
    }
}

/// The question before a queued message, and any files it carries, are deleted.
public struct ThreadQueueDeletePrompt: Identifiable, Equatable, Sendable {
    public enum Target: Equatable, Sendable, Hashable {
        /// A message the computer holds in the thread's queue.
        case hostQueued(String)
        /// A message still in this phone's outbox.
        case localOutbox(String)
        /// A message in the bot chat's queued tray.
        case botRow(String)
    }

    public let target: Target
    public let title: String
    public let message: String
    public let confirmTitle: String
    public let cancelTitle: String

    public var id: Target { target }

    public init(target: Target, attachmentCount: Int, locale: Locale) {
        self.target = target
        title = GoatL10n.sourceText("Delete queued message?", locale: locale)
        message = attachmentCount > 0
            ? GoatL10n.sourceText("It will not be sent, and the files attached to it are removed too.", locale: locale)
            : GoatL10n.sourceText("It will not be sent.", locale: locale)
        confirmTitle = GoatL10n.sourceText("Delete", locale: locale)
        cancelTitle = GoatL10n.sourceText("Keep", locale: locale)
    }
}

/// A queued row's More menu: 44 pt, its Delete below a divider in the destructive style.
struct ThreadQueueMoreMenu<Items: View>: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    let isDisabled: Bool
    @ViewBuilder let items: () -> Items

    var body: some View {
        Menu {
            items()
        } label: {
            Image(systemName: "ellipsis")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        .disabled(isDisabled)
        .opacity(isDisabled ? 0.35 : 1)
        .accessibilityLabel(label)
    }
}

enum ThreadQueueRowCopy {
    static func moreActions(_ locale: Locale) -> String { GoatL10n.sourceText("More actions", locale: locale) }
    static func delete(_ locale: Locale) -> String { GoatL10n.sourceText("Delete", locale: locale) }
}
