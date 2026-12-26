import SwiftUI

/// The queued message the composer is changing. It stays in the computer's queue, with its files, until Send.
struct GoatBotQueuedEdit: Equatable {
    let rowID: String
    let fileCount: Int
    /// The words the edit started from. Another device may change them meanwhile.
    let original: String
    /// Shown while the words change. The computer keeps it with the message.
    var quote: GoatQuotedMessage?
}

extension GoatBotFullViewModel {
    func beginQueuedEdit(_ row: GoatBotChatRow) {
        queuedEdit = GoatBotQueuedEdit(rowID: row.id, fileCount: row.attachments.count, original: row.text, quote: row.quotedText.quote)
        composerText = row.draftText(namingMachine: true)
        requestComposerFocusForCustomAnswer()
    }

    /// Leaves the message as it was.
    func cancelQueuedEdit() {
        guard queuedEdit != nil else { return }
        finishQueuedEdit()
    }

    func submitQueuedEdit() async {
        guard let edit = queuedEdit, let bot, let chatID else { return }
        let text = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        guard chatCanSend else {
            banner = BotL10n.computerOffline(bot.machineName, GoatL10n.activeLocale)
            return
        }
        guard let queued = rows.first(where: { $0.id == edit.rowID && $0.delivery == .queued }) else {
            // The bot took the message meanwhile. The words stay, as a message of their own.
            finishQueuedEdit(keeping: composerText)
            banner = BotL10n.queuedEditTooLate(GoatL10n.activeLocale)
            return
        }
        guard queued.text == edit.original else {
            // Said once. Sending again replaces the other device's words.
            queuedEdit = GoatBotQueuedEdit(rowID: edit.rowID, fileCount: queued.attachments.count, original: queued.text, quote: queued.quotedText.quote)
            banner = BotL10n.queuedEditConflict(GoatL10n.activeLocale)
            return
        }
        guard ComposerSecretState.shared.allowsText(text, in: secretScope),
              allowsAIData(resume: { model in Task { await model.submitQueuedEdit() } }) else { return }
        guard modelSwitchState.queuedActionsInFlight.insert(edit.rowID).inserted else { return }
        defer { modelSwitchState.queuedActionsInFlight.remove(edit.rowID) }
        // A quote written in the text by an earlier build stays above the changed words.
        let changedText = queued.quotedText.replacingBody(text)
        let captured = generation, typed = composerText
        do {
            try await service.editQueued(
                botID: canonicalServiceBotID(for: bot), chatID: chatID, inputID: edit.rowID, text: changedText
            )
            guard captured == generation else { return }
            replaceRows(rows.map { row in
                guard row.id == edit.rowID else { return row }
                var changed = row
                changed.text = changedText
                return changed
            })
            guard queuedEdit == edit else { return }
            // Words typed while the edit was on its way are the next message.
            finishQueuedEdit(keeping: composerText == typed ? "" : composerText)
        } catch {
            guard captured == generation, !(error is CancellationError) else { return }
            let message = Self.message(for: error)
            banner = message.lowercased().contains("queue revision mismatch") ? BotL10n.queuedEditConflict(GoatL10n.activeLocale) : message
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
