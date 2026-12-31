import SwiftUI

/// Cached ISO-8601 date parsing for fractional and whole-second RFC 3339 timestamps (P2-1).
enum ThreadParityTimestampFormatter {
    nonisolated(unsafe) private static let fractional: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter
    }()

    nonisolated(unsafe) private static let wholeSeconds: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        return formatter
    }()

    static func parse(_ raw: String) -> Date? {
        fractional.date(from: raw) ?? wholeSeconds.date(from: raw)
    }

    static func displayString(for raw: String) -> String {
        guard let date = parse(raw) else { return raw }
        return DateFormatter.localizedString(from: date, dateStyle: .short, timeStyle: .short)
    }
}

/// In-thread `HumanHandoffCard` (RN `HumanHandoffCard.tsx`): displays location & expiry, supports
/// browser/desktop/phone targets, and gates "Mark completed" on `.opened` after review (P1-2).
struct ThreadHumanHandoffCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    let card: ThreadHumanHandoffCard
    let isResponding: Bool
    /// The request comes from a saved page. Its buttons are off, but no answer is on its way.
    var isUnconfirmed = false
    var human: InboxHandoffHuman? = nil
    var isOffline: Bool = false
    /// Opens the agent's browser tab for the step. Nil when it is not in a browser or no live view is registered.
    var onSolve: (() -> Void)?
    let onAction: (ThreadHumanHandoffAction) -> Void

    private var targetSymbol: String {
        switch card.target {
        case .browser: return "safari"
        case .desktop: return "desktopcomputer"
        case .phone: return "iphone"
        case .other: return "hand.raised"
        }
    }

    var body: some View {
        let disabled = isResponding || !card.canRespond
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 6) {
                Image(systemName: targetSymbol)
                    .font(.system(size: 13, weight: .medium))
                Text(card.targetMetaLabel)
                    .font(.system(size: 13, weight: .medium))
            }
            .foregroundStyle(palette.warning.color)
            .accessibilityAddTraits(.isHeader)

            VStack(alignment: .leading, spacing: 4) {
                Text(card.title)
                    .font(.system(size: 17, weight: .bold))
                    .foregroundStyle(palette.foreground.color)
                if !card.reason.isEmpty {
                    Text(card.reason)
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
                if let location = card.location, !location.isEmpty, location != card.reason {
                    Text(location)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                // A live computer use grant says when it ends below, so the request's expiry line is for open requests.
                if card.isPending, let expiresAt = card.expiresAt, !expiresAt.isEmpty {
                    Text(GoatL10n.sourceText("Expires \(ThreadParityTimestampFormatter.displayString(for: expiresAt))", locale: effectiveLocale))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }

            // RN shows what the host sent for the step, to this person only, while the handoff is open.
            if card.isPending, let human, human.addsDetail(to: card) {
                ThreadHandoffDetailsView(human: human)
                    .id(card.decisionID)
            }

            if card.state == .pending {
                ThreadWrappingButtons {
                    if let onSolve {
                        actionButton(RemoteBrowserL10n.string(.solve, locale: effectiveLocale), primary: true, disabled: disabled, action: onSolve)
                    } else {
                        actionButton(GoatL10n.sourceText("Review request", locale: effectiveLocale), primary: true, disabled: disabled) { onAction(.review) }
                    }
                    actionButton(GoatL10n.sourceText("Decline", locale: effectiveLocale), primary: false, disabled: disabled) { onAction(.decline) }
                    if card.canCancel {
                        actionButton(GoatL10n.sourceText("Cancel request", locale: effectiveLocale), primary: false, disabled: disabled) { onAction(.cancel) }
                    }
                }
            } else if card.state == .opened {
                ThreadWrappingButtons {
                    if let onSolve {
                        actionButton(RemoteBrowserL10n.string(.solve, locale: effectiveLocale), primary: false, disabled: disabled, action: onSolve)
                    }
                    // Taken over elsewhere or reopened here: ask the host for the link and code again.
                    if human == nil {
                        actionButton(GoatL10n.sourceText("Review request", locale: effectiveLocale), primary: false, disabled: disabled) { onAction(.review) }
                    }
                    actionButton(GoatL10n.sourceText("Mark completed", locale: effectiveLocale), primary: true, disabled: disabled) { onAction(.complete) }
                    actionButton(GoatL10n.sourceText("Decline", locale: effectiveLocale), primary: false, disabled: disabled) { onAction(.decline) }
                    if card.canCancel {
                        actionButton(GoatL10n.sourceText("Cancel request", locale: effectiveLocale), primary: false, disabled: disabled) { onAction(.cancel) }
                    }
                }
            } else if let until = card.computerUseGrantLiveUntil(now: Date()) {
                Text(ThreadHandoffCopy.allowedUntil(until, locale))
                    .font(.system(size: 14))
                    .foregroundStyle(palette.foregroundMuted.color)
                actionButton(ThreadHandoffCopy.endComputerUse(locale), primary: false, disabled: disabled || isOffline) {
                    onAction(.cancel)
                }
            }

            if isResponding, !isUnconfirmed {
                Text(GoatL10n.sourceText("Waiting for thread update…", locale: effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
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
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
    }
}

/// In-thread `UsageLimitRecoveryCard` (RN `UsageLimitRecoveryCard.tsx`): retry, switch model/account, or dismiss.
struct ThreadUsageLimitRecoveryCardView: View {
    @Environment(\.locale) private var locale
    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Environment(\.goatPalette) private var palette
    let card: ThreadUsageLimitRecoveryCard
    let isBusy: Bool
    let onRetry: (() -> Void)?
    let onSwitchModel: () -> Void
    let onDismiss: () -> Void

    private var resetLabel: String {
        if card.resetUnknown {
            return GoatL10n.sourceText("The provider did not say when this limit resets.", locale: effectiveLocale)
        }
        if let raw = card.resetAt, !raw.isEmpty {
            return GoatL10n.sourceText("Usage limit resets \(ThreadParityTimestampFormatter.displayString(for: raw)).", locale: effectiveLocale)
        }
        return GoatL10n.sourceText("The provider did not report a reset time. Retry manually when your limit is available.", locale: effectiveLocale)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 13, weight: .medium))
                Text(GoatL10n.sourceText("Usage limit reached", locale: effectiveLocale))
                    .font(.system(size: 14, weight: .semibold))
            }
            .foregroundStyle(palette.warning.color)
            .accessibilityAddTraits(.isHeader)

            Text(card.summary)
                .font(.system(size: 14))
                .foregroundStyle(palette.foregroundMuted.color)
                .textSelection(.enabled)

            Text(resetLabel)
                .font(.caption)
                .foregroundStyle(palette.warning.color)

            ThreadWrappingButtons {
                if let onRetry {
                    actionButton(GoatL10n.sourceText("Retry now", locale: effectiveLocale), primary: true, disabled: isBusy, action: onRetry)
                }
                actionButton(GoatL10n.sourceText("Switch model", locale: effectiveLocale), primary: onRetry == nil, disabled: isBusy, action: onSwitchModel)
                actionButton(GoatL10n.sourceText("Not now", locale: effectiveLocale), primary: false, disabled: isBusy, action: onDismiss)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(palette.screen.color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.warning.color.opacity(0.35), lineWidth: GoatTokens.Layout.borderWidth))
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
    }
}
