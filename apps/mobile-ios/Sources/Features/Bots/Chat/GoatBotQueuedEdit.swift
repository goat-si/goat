import SwiftUI

/// The queued message the composer is changing. It stays in the computer's queue, with its files, until Send.
struct GoatBotQueuedEdit: Equatable {
    let rowID: String
    let fileCount: Int
}

extension GoatBotFullViewModel {
    func beginQueuedEdit(_ row: GoatBotChatRow) {
        queuedEdit = GoatBotQueuedEdit(rowID: row.id, fileCount: row.attachments.count)
        composerText = row.draftText
        requestComposerFocusForCustomAnswer()
    }

    /// Leaves the message as it was.
    func cancelQueuedEdit() {
        guard queuedEdit != nil else { return }
        queuedEdit = nil
        composerText = ""
    }

    func submitQueuedEdit() async {
        guard let edit = queuedEdit, let bot, let chatID, chatCanSend else { return }
        let text = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        guard rows.contains(where: { $0.id == edit.rowID && $0.delivery == .queued }) else {
            // The bot took the message meanwhile. The words stay, as a message of their own.
            queuedEdit = nil
            banner = BotL10n.queuedEditTooLate(GoatL10n.activeLocale)
            return
        }
        guard modelSwitchState.queuedActionsInFlight.insert(edit.rowID).inserted else { return }
        defer { modelSwitchState.queuedActionsInFlight.remove(edit.rowID) }
        let captured = generation, typed = composerText
        do {
            try await service.editQueued(
                botID: canonicalServiceBotID(for: bot), chatID: chatID, inputID: edit.rowID, text: text
            )
            guard captured == generation else { return }
            replaceRows(rows.map { row in
                guard row.id == edit.rowID else { return row }
                var changed = row
                changed.text = text
                return changed
            })
            guard queuedEdit == edit else { return }
            queuedEdit = nil
            // Words typed while the edit was on its way are the next message.
            if composerText == typed { composerText = "" }
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            banner = Self.message(for: error)
        }
    }
}

/// Above the message box while a queued message is being changed.
struct GoatBotQueuedEditStrip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel

    var body: some View {
        if let edit = viewModel.queuedEdit {
            let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            HStack(spacing: 8) {
                Image(systemName: "pencil")
                    .foregroundStyle(palette.icon.color)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(BotL10n.queuedEditTitle(locale))
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    if edit.fileCount > 0 {
                        Text(BotL10n.queuedEditKeepsFiles(edit.fileCount, locale))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                Button(BotL10n.chatApprovalCancel(locale)) { viewModel.cancelQueuedEdit() }
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .padding(.horizontal, GoatBotFullMetrics.feedGutter)
        }
    }
}
