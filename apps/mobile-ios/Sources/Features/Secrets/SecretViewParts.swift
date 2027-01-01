import SwiftUI

/// One line about the connection, with the action that fits its state.
struct SecretRouteRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var typeSize
    let state: SecretRouteState
    let machine: String
    var showsDetail = true
    var way: SecretPrivateWay?
    let onRetry: () -> Void
    let onTrustHub: () -> Void
    var onWay: (SecretPrivateWay) -> Void = { _ in }

    var body: some View {
        let copy = SecretVaultL10n.route(state, machine: machine)
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Image(systemName: state.locksInput ? "lock.slash" : "lock")
                    .font(.system(size: 12, weight: .medium))
                    .accessibilityHidden(true)
                Text(copy.badge)
                    .goatScaledFont(size: 13, weight: .medium)
                    // Large text needs more lines to say who can read the value.
                    .lineLimit(showsDetail || typeSize.isAccessibilitySize ? nil : 1)
                    .fixedSize(horizontal: false, vertical: showsDetail || typeSize.isAccessibilitySize)
            }
            .foregroundStyle(ink)
            if showsDetail, let detail = copy.detail {
                Text(detail)
                    .goatScaledFont(size: 12)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if showsDetail { action }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder private var action: some View {
        switch state {
        case .hubUnconfirmed(_, _, let trusted):
            if !trusted {
                if let way { wayButton(way) }
                SecretTextButton(title: SecretVaultL10n.trustHub(), action: onTrustHub)
            }
        case .offerRefused:
            if let way { wayButton(way) }
            SecretTextButton(title: SecretVaultL10n.pick("다시 확인", "Check again"), action: onRetry)
        case .failed, .reported:
            if state.tier == .directUnpinnedSas, let way { wayButton(way) }
            if state == .failed || state.tier == .unverified {
                SecretTextButton(title: SecretVaultL10n.pick("다시 확인", "Check again"), action: onRetry)
            }
        default:
            EmptyView()
        }
    }

    private func wayButton(_ way: SecretPrivateWay) -> some View {
        SecretTextButton(title: SecretVaultL10n.way(way)) { onWay(way) }
    }

    private var ink: Color {
        switch state {
        case .checking, .notReported, .sealed: palette.foregroundMuted.color
        case .hubUnconfirmed: palette.warning.color
        case .failed, .originMismatch, .offerRefused: palette.danger.color
        case .reported(let intake):
            switch intake.route.tier.tone {
            case .neutral: palette.foregroundMuted.color
            case .warning: palette.warning.color
            case .danger: palette.danger.color
            }
        }
    }
}

struct SecretTextButton: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .goatScaledFont(size: 13, weight: .semibold)
                .foregroundStyle(palette.foreground.color)
                .underline()
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

extension DynamicTypeSize {
    /// Text of this size is drawn in an accessibility size. Once the app has a text size of its own, its root hides the size of the
    /// system from the views, but `goatScaledFont` still follows the system.
    var drawsAccessibilityText: Bool {
        let reading = GoatReadingPreferences.shared
        return (reading.inAppBaseSize == nil ? self : reading.systemTextSize).isAccessibilitySize
    }
}

/// Brings a message at the end of a scrolling form into view and reads it out. The message carries `SecretFlowNotice.scrollID`.
struct ShowsSecretNotice: ViewModifier {
    let notice: SecretFlowNotice?

    func body(content: Content) -> some View {
        ScrollViewReader { proxy in
            content.task(id: notice) {
                guard let notice else { return }
                // A sheet that is still coming up takes neither a scroll position nor an announcement.
                try? await Task.sleep(for: .milliseconds(400))
                guard !Task.isCancelled else { return }
                proxy.scrollTo(SecretFlowNotice.scrollID, anchor: .top)
                AccessibilityNotification.Announcement(SecretVaultL10n.notice(notice)).post()
            }
        }
    }
}

extension SecretFlowNotice { static let scrollID = "secret-notice" }

/// Ink pill for the one main action, tonal pill for the rest.
struct SecretPillButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var typeSize
    let title: String
    var isPrimary = false
    var isDisabled = false
    var fillsWidth = false
    let action: () -> Void

    var body: some View {
        let colors = isPrimary
            ? ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: isDisabled)
            : ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: isDisabled)
        Button(action: action) {
            Text(title)
                .goatScaledFont(size: 15, weight: isPrimary ? .semibold : .medium)
                .foregroundStyle(colors.foreground.color)
                .lineLimit(typeSize.drawsAccessibilityText ? 2 : 1)
                .minimumScaleFactor(0.8)
                .padding(.horizontal, 16)
                .frame(maxWidth: fillsWidth ? .infinity : nil, minHeight: GoatTokens.Layout.minTouchTarget)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
    }
}

/// The input a field expects. Only sign-in fields name a content type. An empty type would reload the keyboard and close
/// the paste menu, so other fields leave it unset.
enum SecretInputKind {
    case username, password, oneTimeCode, number, plain

    /// Spaces can belong to a password or a key. Only the line break of a copied line goes, which a one-line field cannot show.
    func pasted(_ text: String) -> String {
        switch self {
        case .password, .plain: text.trimmingCharacters(in: .newlines)
        case .username, .oneTimeCode, .number: text.trimmingCharacters(in: .whitespacesAndNewlines)
        }
    }

    #if os(iOS)
    var contentType: UITextContentType? {
        switch self {
        case .username: .username
        case .password: .password
        case .oneTimeCode: .oneTimeCode
        case .number, .plain: nil
        }
    }

    var keyboard: UIKeyboardType {
        switch self {
        case .number: .numberPad
        case .username, .password, .oneTimeCode, .plain: .asciiCapable
        }
    }
    #endif
}

/// A recessed field with reveal and paste. Values stay out of accessibility while hidden.
struct SecretEntryField: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    @Binding var text: String
    var kind: SecretInputKind = .plain
    var isMasked = true
    var offersPaste = true
    @State private var isRevealed = false

    var body: some View {
        HStack(spacing: 4) {
            field
                .textFieldStyle(.plain)
                .goatScaledFont(size: 16, design: isMasked && !text.isEmpty ? .monospaced : .default)
                .monospacedDigit()
                .foregroundStyle(palette.foreground.color)
                .autocorrectionDisabled()
                .accessibilityLabel(label)
            if isMasked {
                Button { isRevealed.toggle() } label: {
                    Image(systemName: isRevealed ? "eye.slash" : "eye")
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isRevealed ? SecretVaultL10n.pick("\(label) 가리기", "Hide \(label)") : SecretVaultL10n.pick("\(label) 보기", "Show \(label)"))
            }
            if offersPaste {
                SecretPasteControlView { text = kind.pasted($0) }
                    .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, offersPaste ? 3 : 14)
        .frame(minHeight: 50)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(palette.card.color))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
        .privacySensitive()
        // Paste and reveal act on the field.
        .ownsKeyboard()
    }

    @ViewBuilder private var field: some View {
        let prompt = Text(label).foregroundStyle(palette.foregroundMuted.color)
        Group {
            if isMasked, !isRevealed { SecureField("", text: $text, prompt: prompt) } else { TextField("", text: $text, prompt: prompt) }
        }
        #if os(iOS)
        .textInputAutocapitalization(.never)
        .textContentType(kind.contentType)
        .keyboardType(kind.keyboard)
        #endif
    }
}
