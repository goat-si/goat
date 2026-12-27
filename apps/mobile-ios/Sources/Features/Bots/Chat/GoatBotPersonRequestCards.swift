import SwiftUI

/// The secret, handoff and held-message cards of a bot chat. A secret is typed in the thread, the others are answered here.
struct GoatBotPersonRequestCardsStack: View {
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    let viewModel: GoatBotFullViewModel

    var body: some View {
        VStack(spacing: 12) {
            ForEach(viewModel.personRequests) { request in
                VStack(alignment: .leading, spacing: 8) {
                    card(request)
                    if let error = viewModel.requestState.errors[request.id] { GoatBotPersonRequestError(message: error) }
                }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
    }

    /// The bot's own thread opens this chat again everywhere else, and the value can only be typed on the thread's page.
    private func openThreadPage() {
        guard let chatID = viewModel.chatID else { return }
        guard let navigator, let machineID = viewModel.bot?.machineID else { return viewModel.navigation.openThread(chatID) }
        let raw = HostScopedThreadID.rawThreadID(from: chatID)
        navigator.openThreadPage(GoatThreadRef(
            environmentId: machineID, threadId: HostScopedThreadID.format(environmentID: machineID, threadID: raw)
        ))
    }

    @ViewBuilder
    private func card(_ request: GoatBotPersonRequest) -> some View {
        let isBusy = viewModel.requestState.inFlight.contains(request.id)
        switch request {
        case .secret(let card):
            GoatBotSecretRequestCard(
                card: card,
                isDisabled: isBusy || !card.canRespond,
                openThread: openThreadPage,
                onDecline: { Task { await viewModel.answer(request, with: .declineSecret(kind: card.requestKind)) } }
            )
        case .handoff(let card):
            ThreadHumanHandoffCardView(
                card: card,
                isResponding: isBusy,
                human: viewModel.requestState.humans[card.decisionID],
                isOffline: !viewModel.isBotOnline
            ) { action in
                let answer: GoatBotPersonAnswer = switch action {
                case .review: .takeOver(fallbackLocation: card.location ?? InboxHandoffHuman.defaultLocation)
                case .complete: .complete
                case .decline, .cancel: .cancel
                }
                Task { await viewModel.answer(request, with: answer) }
            }
        case .resend(let card):
            ThreadDetailResendCardView(
                card: card,
                isResponding: isBusy,
                onResend: { Task { await viewModel.answer(request, with: .resend) } },
                onDrop: { Task { await viewModel.answer(request, with: .drop) } }
            )
        case .unknown(_, let summary, let canRespond):
            GoatBotUnknownRequestCard(summary: summary, isDisabled: isBusy || !canRespond) {
                Task { await viewModel.answer(request, with: .cancel) }
            }
        }
    }
}

private struct GoatBotPersonRequestError: View {
    @Environment(\.goatPalette) private var palette
    let message: String

    var body: some View {
        Text(message)
            .font(.subheadline)
            .foregroundStyle(palette.danger.color)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityAddTraits(.updatesFrequently)
    }
}

/// Who asks for a secret and why. The value goes in from the thread, as with the same request in the Inbox.
private struct GoatBotSecretRequestCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let card: ThreadSecretRequestCard
    let isDisabled: Bool
    let openThread: () -> Void
    let onDecline: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(card.label)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityAddTraits(.isHeader)
                if !card.reason.isEmpty {
                    Text(card.reason)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            SecretInboxThreadNote(openThread: openThread)
            SecretPillButton(title: GoatL10n.sourceText("Decline", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), isDisabled: isDisabled, fillsWidth: true, action: onDecline)
        }
        .padding(GoatBotFullMetrics.approvalPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

/// A request this version of the app has no card for.
private struct GoatBotUnknownRequestCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let summary: String
    let isDisabled: Bool
    let onDismiss: () -> Void

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 12) {
            if !summary.isEmpty {
                Text(summary)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text(BotL10n.requestNotSupported(locale))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            GoatBotPillButton(label: BotL10n.dismiss(locale), isPrimary: false, isDisabled: isDisabled, action: onDismiss)
        }
        .padding(GoatBotFullMetrics.approvalPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatBotFullMetrics.approvalRadius, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

extension GoatBotFullViewModel {
    /// Asks before a key typed into the message box leaves.
    var composerKeyWarning: SecretTextWarning {
        SecretTextWarning(
            scope: secretScope, text: { self.composerText },
            onHide: { self.composerText = ComposerSecretScanner.replacingSecrets(in: self.composerText) { $0.suggestedName } },
            onSend: { self.sendAfterKeyWarning() }
        )
    }
}
