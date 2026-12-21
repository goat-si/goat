import SwiftUI

/// In-thread `SecretRequestCard` (RN `SecretRequestCard.tsx`): value / login / card secret entry
/// with privacy note, reveal toggle, double-submit guard, and Decline action.
struct ThreadSecretRequestCardView: View {
    @Environment(\.goatPalette) private var palette
    let card: ThreadSecretRequestCard
    let isSubmitting: Bool
    let onSubmit: (InboxSecretSubmission) -> Void
    let onDecline: () -> Void

    @State private var secretValue = ""
    @State private var showSecret = false
    @State private var username = ""
    @State private var setupKey = ""
    @State private var cardNumber = ""
    @State private var cardExpiryMonth = ""
    @State private var cardExpiryYear = ""
    @State private var cardCVC = ""
    @State private var cardName = ""

    private var canSubmit: Bool {
        guard card.canRespond && !isSubmitting else { return false }
        switch card.requestKind {
        case .value:
            return !secretValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        case .login:
            return !username.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && !secretValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        case .card:
            return !cardNumber.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && !cardExpiryMonth.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && !cardExpiryYear.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && !cardCVC.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 6) {
                Image(systemName: "lock")
                    .font(.system(size: 13, weight: .medium))
                Text("Secret requested")
                    .font(.system(size: 13, weight: .medium))
            }
            .foregroundStyle(palette.foregroundMuted.color)
            .accessibilityAddTraits(.isHeader)

            VStack(alignment: .leading, spacing: 4) {
                Text(card.label)
                    .font(.system(size: 17, weight: .bold))
                    .foregroundStyle(palette.foreground.color)
                if !card.reason.isEmpty {
                    Text(card.reason)
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .textSelection(.enabled)
                }
            }

            inputFields

            HStack(spacing: 6) {
                Image(systemName: "checkmark.shield")
                    .font(.system(size: 12, weight: .medium))
                Text("Stored encrypted on your host; never written to the thread transcript.")
                    .font(.caption)
            }
            .foregroundStyle(palette.foregroundMuted.color)

            ThreadWrappingButtons {
                actionButton("Save securely", primary: true, disabled: !canSubmit) {
                    let submission = makeSubmission()
                    clearInputs()
                    onSubmit(submission)
                }
                actionButton("Decline", primary: false, disabled: isSubmitting || !card.canRespond) {
                    clearInputs()
                    onDecline()
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }

    @ViewBuilder
    private var inputFields: some View {
        switch card.requestKind {
        case .value:
            secretField(placeholder: card.placeholder ?? "Enter secret", text: $secretValue, label: card.label)
        case .login:
            VStack(spacing: 8) {
                plainField(placeholder: "Username", text: $username, label: "Username")
                secretField(placeholder: "Password", text: $secretValue, label: "Password")
                secretField(placeholder: "Authenticator setup key (optional)", text: $setupKey, label: "Authenticator setup key")
            }
        case .card:
            VStack(spacing: 8) {
                plainField(placeholder: "Card number", text: $cardNumber, label: "Card number")
                HStack(spacing: 8) {
                    plainField(placeholder: "MM", text: $cardExpiryMonth, label: "Expiry month")
                    plainField(placeholder: "YYYY", text: $cardExpiryYear, label: "Expiry year")
                    secretField(placeholder: "CVC", text: $cardCVC, label: "CVC")
                }
                plainField(placeholder: "Name on card", text: $cardName, label: "Name on card")
            }
        }
    }

    private func plainField(placeholder: String, text: Binding<String>, label: String) -> some View {
        TextField(placeholder, text: text)
            .textFieldStyle(.plain)
            .font(.system(size: 15))
            .foregroundStyle(palette.foreground.color)
            .autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.screen.color))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            .accessibilityLabel(label)
            .disabled(isSubmitting || !card.canRespond)
    }

    private func secretField(placeholder: String, text: Binding<String>, label: String) -> some View {
        HStack(spacing: 8) {
            Group {
                if showSecret {
                    TextField(placeholder, text: text)
                } else {
                    SecureField(placeholder, text: text)
                }
            }
            .textFieldStyle(.plain)
            .font(.system(size: 15))
            .foregroundStyle(palette.foreground.color)
            .autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .accessibilityLabel(label)
            .disabled(isSubmitting || !card.canRespond)

            Button {
                showSecret.toggle()
            } label: {
                Image(systemName: showSecret ? "eye.slash" : "eye")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(minWidth: 32, minHeight: 32)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(showSecret ? "Hide secret" : "Show secret")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.screen.color))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
    }

    private func makeSubmission() -> InboxSecretSubmission {
        switch card.requestKind {
        case .value:
            return InboxSecretSubmission(value: secretValue)
        case .login:
            return InboxSecretSubmission(
                username: username,
                password: secretValue,
                authenticatorKey: setupKey.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : setupKey
            )
        case .card:
            return InboxSecretSubmission(card: [
                "number": cardNumber,
                "expiryMonth": cardExpiryMonth,
                "expiryYear": cardExpiryYear,
                "cvc": cardCVC,
                "name": cardName,
            ])
        }
    }

    private func clearInputs() {
        secretValue = ""
        username = ""
        setupKey = ""
        cardNumber = ""
        cardExpiryMonth = ""
        cardExpiryYear = ""
        cardCVC = ""
        cardName = ""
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

/// In-thread `HumanHandoffCard` (RN `HumanHandoffCard.tsx`): review/takeover, mark completed, decline, cancel.
struct ThreadHumanHandoffCardView: View {
    @Environment(\.goatPalette) private var palette
    let card: ThreadHumanHandoffCard
    let isResponding: Bool
    let onAction: (ThreadHumanHandoffAction) -> Void

    var body: some View {
        let disabled = isResponding || !card.canRespond
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 6) {
                Image(systemName: card.target == .browser ? "safari" : (card.target == .desktop ? "desktopcomputer" : "hand.raised"))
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
            }

            if card.state == .pending {
                ThreadWrappingButtons {
                    actionButton("Review request", primary: true, disabled: disabled) { onAction(.review) }
                    actionButton("Mark completed", primary: false, disabled: disabled) { onAction(.complete) }
                    actionButton("Decline", primary: false, disabled: disabled) { onAction(.decline) }
                    if card.canCancel {
                        actionButton("Cancel request", primary: false, disabled: disabled) { onAction(.cancel) }
                    }
                }
            } else if card.state == .opened {
                ThreadWrappingButtons {
                    actionButton("Mark completed", primary: true, disabled: disabled) { onAction(.complete) }
                    actionButton("Decline", primary: false, disabled: disabled) { onAction(.decline) }
                    if card.canCancel {
                        actionButton("Cancel request", primary: false, disabled: disabled) { onAction(.cancel) }
                    }
                }
            }

            if isResponding {
                Text("Waiting for thread update…")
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
                .frame(minHeight: 42)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
    }
}

/// In-thread `UsageLimitRecoveryCard` (RN `UsageLimitRecoveryCard.tsx`): retry, switch model/account, or dismiss.
struct ThreadUsageLimitRecoveryCardView: View {
    @Environment(\.goatPalette) private var palette
    let card: ThreadUsageLimitRecoveryCard
    let isBusy: Bool
    let onRetry: (() -> Void)?
    let onSwitchModel: () -> Void
    let onDismiss: () -> Void

    private var resetLabel: String {
        if card.resetUnknown || card.resetAt == nil {
            return "The provider did not say when this limit resets."
        }
        if let raw = card.resetAt, let parsed = ISO8601DateFormatter().date(from: raw) {
            let formatted = DateFormatter.localizedString(from: parsed, dateStyle: .short, timeStyle: .short)
            return "Usage limit resets \(formatted)."
        }
        return "Usage limit resets \(card.resetAt ?? "")."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 13, weight: .medium))
                Text("Usage limit reached")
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
                    actionButton("Retry now", primary: true, disabled: isBusy, action: onRetry)
                }
                actionButton("Switch model", primary: onRetry == nil, disabled: isBusy, action: onSwitchModel)
                actionButton("Not now", primary: false, disabled: isBusy, action: onDismiss)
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
