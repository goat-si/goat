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

/// In-thread `SecretRequestCard` (RN `SecretRequestCard.tsx`): value / login / card secret entry
/// with canonical privacy note (P0-1), isolated TOTP reveal toggle, `InboxViewModel.cardIsValid` validation,
/// and clearing credentials ONLY after confirmed success (P1-1).
struct ThreadSecretRequestCardView: View {
    @Environment(\.goatPalette) private var palette
    let card: ThreadSecretRequestCard
    let isSubmitting: Bool
    let onSubmit: (InboxSecretSubmission) async -> Bool
    let onDecline: () async -> Bool

    @State private var secretValue = ""
    @State private var showSecret = false
    @State private var username = ""
    @State private var setupKey = ""
    @State private var showSetupKey = false
    @State private var cardNumber = ""
    @State private var cardExpiryMonth = ""
    @State private var cardExpiryYear = ""
    @State private var cardCVC = ""
    @State private var showCardCVC = false
    @State private var cardName = ""

    private var cardDictionary: [String: String] {
        [
            "number": cardNumber,
            "expiryMonth": cardExpiryMonth,
            "expiryYear": cardExpiryYear,
            "cvc": cardCVC,
            "name": cardName,
        ]
    }

    private var canSubmit: Bool {
        guard card.canRespond && !isSubmitting else { return false }
        switch card.requestKind {
        case .value:
            return !secretValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        case .login:
            return !username.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && !secretValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        case .card:
            return InboxViewModel.cardIsValid(cardDictionary)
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

            HStack(alignment: .top, spacing: 6) {
                Image(systemName: "checkmark.shield")
                    .font(.system(size: 12, weight: .medium))
                    .padding(.top, 1)
                Text(card.privacyNote)
                    .font(.caption)
            }
            .foregroundStyle(palette.foregroundMuted.color)

            ThreadWrappingButtons {
                actionButton("Save securely", primary: true, disabled: !canSubmit) {
                    let submission = makeSubmission()
                    Task {
                        let succeeded = await onSubmit(submission)
                        if succeeded { clearInputs() }
                    }
                }
                actionButton("Decline", primary: false, disabled: isSubmitting || !card.canRespond) {
                    Task {
                        let succeeded = await onDecline()
                        if succeeded { clearInputs() }
                    }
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
            secretField(
                placeholder: card.placeholder ?? "Paste the secret",
                text: $secretValue,
                isRevealed: $showSecret,
                label: card.label
            )
        case .login:
            VStack(spacing: 8) {
                plainField(placeholder: "Username", text: $username, label: "Username")
                secretField(placeholder: "Password", text: $secretValue, isRevealed: $showSecret, label: "Password")
                secretField(
                    placeholder: "Authenticator setup key (optional)",
                    text: $setupKey,
                    isRevealed: $showSetupKey,
                    label: "Authenticator setup key"
                )
            }
        case .card:
            VStack(spacing: 8) {
                plainField(placeholder: "Card number", text: $cardNumber, label: "Card number")
                HStack(spacing: 8) {
                    plainField(placeholder: "MM", text: $cardExpiryMonth, label: "Expiry month")
                    plainField(placeholder: "YYYY", text: $cardExpiryYear, label: "Expiry year")
                    secretField(placeholder: "CVC", text: $cardCVC, isRevealed: $showCardCVC, label: "CVC")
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

    private func secretField(
        placeholder: String,
        text: Binding<String>,
        isRevealed: Binding<Bool>,
        label: String
    ) -> some View {
        HStack(spacing: 8) {
            Group {
                if isRevealed.wrappedValue {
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
                isRevealed.wrappedValue.toggle()
            } label: {
                Image(systemName: isRevealed.wrappedValue ? "eye.slash" : "eye")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(minWidth: 32, minHeight: 32)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(isRevealed.wrappedValue ? "Hide \(label)" : "Show \(label)")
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
            return InboxSecretSubmission(card: cardDictionary)
        }
    }

    private func clearInputs() {
        secretValue = ""
        showSecret = false
        username = ""
        setupKey = ""
        showSetupKey = false
        cardNumber = ""
        cardExpiryMonth = ""
        cardExpiryYear = ""
        cardCVC = ""
        showCardCVC = false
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

/// In-thread `HumanHandoffCard` (RN `HumanHandoffCard.tsx`): displays location & expiry, supports
/// browser/desktop/phone targets, and gates "Mark completed" on `.opened` after review (P1-2).
struct ThreadHumanHandoffCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let card: ThreadHumanHandoffCard
    let isResponding: Bool
    /// The request comes from a saved page. Its buttons are off, but no answer is on its way.
    var isUnconfirmed = false
    var human: InboxHandoffHuman? = nil
    var isOffline: Bool = false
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
                    Text("Expires \(ThreadParityTimestampFormatter.displayString(for: expiresAt))")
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
                    actionButton("Review request", primary: true, disabled: disabled) { onAction(.review) }
                    actionButton("Decline", primary: false, disabled: disabled) { onAction(.decline) }
                    if card.canCancel {
                        actionButton("Cancel request", primary: false, disabled: disabled) { onAction(.cancel) }
                    }
                }
            } else if card.state == .opened {
                ThreadWrappingButtons {
                    // Taken over elsewhere or reopened here: ask the host for the link and code again.
                    if human == nil {
                        actionButton("Review request", primary: false, disabled: disabled) { onAction(.review) }
                    }
                    actionButton("Mark completed", primary: true, disabled: disabled) { onAction(.complete) }
                    actionButton("Decline", primary: false, disabled: disabled) { onAction(.decline) }
                    if card.canCancel {
                        actionButton("Cancel request", primary: false, disabled: disabled) { onAction(.cancel) }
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
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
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
        if card.resetUnknown {
            return "The provider did not say when this limit resets."
        }
        if let raw = card.resetAt, !raw.isEmpty {
            return "Usage limit resets \(ThreadParityTimestampFormatter.displayString(for: raw))."
        }
        return "The provider did not report a reset time. Retry manually when your limit is available."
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
