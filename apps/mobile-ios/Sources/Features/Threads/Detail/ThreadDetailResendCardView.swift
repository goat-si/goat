import SwiftUI

/// Localized copy for the in-thread unconfirmed-message Resend/Drop card (Light/Dark Recessed Precision).
enum ThreadResendCardCopy {
    static func isKorean(_ locale: Locale) -> Bool {
        let effective = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return effective.language.languageCode?.identifier.lowercased() == "ko"
    }

    static func badge(locale: Locale) -> String {
        GoatL10n.sourceText("Unconfirmed message", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    static func fallbackSummary(locale: Locale) -> String {
        GoatL10n.sourceText("This message may not have reached the provider. Resend or drop it to continue.",
                            locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    static func resendLabel(locale: Locale) -> String {
        GoatL10n.sourceText("Resend", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    static func dropLabel(locale: Locale) -> String {
        GoatL10n.sourceText("Drop", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    static func waitingLabel(locale: Locale) -> String {
        GoatL10n.sourceText("Waiting for thread update…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    static func pagerLabel(locale: Locale) -> String {
        GoatL10n.sourceText("Unconfirmed messages", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    static func moreHeldLabel(count: Int, locale: Locale) -> String {
        let effective = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        return count == 1
            ? GoatL10n.sourceText("+\(count) more message", locale: effective)
            : GoatL10n.sourceText("+\(count) more messages", locale: effective)
    }
}

/// Container mounted directly above the composer in `ThreadDetailView` (`pending:`) whenever one or more
/// `RequestKind::Resend` / `heldInputs` holds exist on the thread, preventing provider-switch deadlock.
struct ThreadDetailResendCardsContainerView: View {
    @Bindable var viewModel: ThreadDetailViewModel
    @Environment(\.locale) private var locale
    @State private var currentIndex = 0

    var body: some View {
        let cards = viewModel.openResendRequests
        if !cards.isEmpty, let card = cards[safe: min(currentIndex, cards.count - 1)] {
            VStack(spacing: 8) {
                ThreadPendingPagerBar(
                    label: ThreadResendCardCopy.pagerLabel(locale: locale),
                    index: $currentIndex,
                    count: cards.count
                )
                ThreadDetailResendCardView(
                    card: card,
                    isResponding: viewModel.isDecisionBusy(card.requestID),
                    onResend: {
                        Task { _ = await viewModel.resolveResendRequest(requestID: card.requestID, outcome: .resend) }
                    },
                    onDrop: {
                        Task { _ = await viewModel.resolveResendRequest(requestID: card.requestID, outcome: .dropped) }
                    }
                )
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 8)
            .threadFeedTapExcluded()
            .transition(.move(edge: .bottom).combined(with: .opacity))
            .onChange(of: cards.count) { _, count in
                currentIndex = min(currentIndex, max(0, count - 1))
            }
        }
    }
}

/// Crisp Light/Dark inline Resend + Drop action card matching GOAT 2 Recessed Precision (`PHIL-01..05`).
public struct ThreadDetailResendCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.goatHaptics) private var haptics
    public let card: ThreadResendRequestCard
    public let isResponding: Bool
    public let onResend: () -> Void
    public let onDrop: () -> Void

    public init(
        card: ThreadResendRequestCard,
        isResponding: Bool = false,
        onResend: @escaping () -> Void,
        onDrop: @escaping () -> Void
    ) {
        self.card = card
        self.isResponding = isResponding
        self.onResend = onResend
        self.onDrop = onDrop
    }

    private var summaryText: String {
        let trimmed = card.summary.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? ThreadResendCardCopy.fallbackSummary(locale: locale) : trimmed
    }

    private var previewInputs: [ThreadQueuedInputSummary] {
        Array(card.heldInputs.filter { !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.prefix(2))
    }

    private var overflowCount: Int {
        let nonEmptyCount = card.heldInputs.filter { !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.count
        return max(0, nonEmptyCount - previewInputs.count)
    }

    public var body: some View {
        let disabled = isResponding || !card.canRespond
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 13, weight: .semibold))
                Text(ThreadResendCardCopy.badge(locale: locale))
                    .font(.system(size: 14, weight: .semibold))
            }
            .foregroundStyle(palette.warning.color)
            .accessibilityAddTraits(.isHeader)

            Text(summaryText)
                .font(.system(size: 14))
                .foregroundStyle(palette.foreground.color)
                .fixedSize(horizontal: false, vertical: true)

            if !previewInputs.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(previewInputs) { input in
                        Text(ThreadUserMessageText.plain(input.quotedText.body).trimmingCharacters(in: .whitespacesAndNewlines))
                            .font(.system(size: 13))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(2)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if overflowCount > 0 {
                        Text(ThreadResendCardCopy.moreHeldLabel(count: overflowCount, locale: locale))
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.screen.color))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
            }

            ThreadWrappingButtons {
                actionButton(ThreadResendCardCopy.resendLabel(locale: locale), primary: true, disabled: disabled) {
                    haptics?.selectionTick()
                    onResend()
                }
                actionButton(ThreadResendCardCopy.dropLabel(locale: locale), primary: false, disabled: disabled) {
                    haptics?.selectionTick()
                    onDrop()
                }
            }

            if isResponding {
                Text(ThreadResendCardCopy.waitingLabel(locale: locale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .fill(ThreadRNFeedStyle.cardAlt(for: palette).color)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(palette.warning.color.opacity(0.35), lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func actionButton(_ title: String, primary: Bool, disabled: Bool, action: @escaping () -> Void) -> some View {
        let colors = primary
            ? ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: disabled)
            : ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: disabled)
        return Button(action: action) {
            Text(title)
                .font(.system(size: 15, weight: primary ? .semibold : .medium))
                .foregroundStyle(colors.foreground.color)
                .lineLimit(1)
                .padding(.horizontal, 16)
                .frame(minHeight: 42)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityLabel(title)
    }
}
