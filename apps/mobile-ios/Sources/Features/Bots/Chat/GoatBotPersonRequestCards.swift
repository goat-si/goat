import SwiftUI

/// The secret, handoff and held-message cards of a bot chat. They are the cards a thread shows for the same requests.
struct GoatBotPersonRequestCardsStack: View {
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

    @ViewBuilder
    private func card(_ request: GoatBotPersonRequest) -> some View {
        let isBusy = viewModel.requestState.inFlight.contains(request.id)
        switch request {
        case .secret(let card):
            ThreadSecretRequestCardView(
                card: card,
                isSubmitting: isBusy,
                onSubmit: { await viewModel.answer(request, with: .secret($0, kind: card.requestKind)) },
                onDecline: {
                    await viewModel.answer(request, with: .secret(InboxSecretSubmission(declined: true), kind: card.requestKind))
                }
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
