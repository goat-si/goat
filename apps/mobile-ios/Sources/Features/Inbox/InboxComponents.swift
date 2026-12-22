import SwiftUI

/// Grouped machine card. RN radius 20 (`InboxTabScreen.tsx:1237-1248`): raised white header (`bg-grouped-card`)
/// above soft surface waiting rows (`bg-card`).
struct InboxMachineCard<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    let count: Int
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(label)
                    .goatScaledFont(size: 14, weight: .medium)
                    .foregroundStyle(palette.foreground.color)
                    .goatSingleLineLabel()
                Spacer(minLength: 8)
                Text("\(count)")
                    .goatScaledFont(size: 14, weight: .medium)
                    .foregroundStyle(palette.attention.color)
                    .goatTabularDigits()
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 11)
            .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette))
            .overlay(alignment: .bottom) {
                Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.borderWidth)
            }
            content()
        }
        // RN group card is `bg-card` (`#EFF1F5` light / `#24262C` dark) with a border (InboxTabScreen.tsx:1237).
        .background(RNWorkspaceSurfaces.rnCard(for: palette))
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        }
    }
}

struct InboxUndoRow: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let undoLabel: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Text(title)
                    .goatScaledFont(size: 13, weight: .regular)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatSingleLineLabel()
                Spacer(minLength: 8)
                Text(undoLabel)
                    .goatScaledFont(size: 13, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
            }
            .padding(.horizontal, 16)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(RNWorkspaceSurfaces.rnGroupedCard(for: palette))
        .accessibilityLabel("Undo \(title)")
    }
}

struct InboxRowHeader: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let subtitle: String
    let accessibilityLabel: String
    let isExpanded: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Circle()
                    .fill(palette.attention.color)
                    .frame(width: 8, height: 8)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title)
                        .goatScaledFont(size: 15, weight: .semibold)
                        .foregroundStyle(palette.foreground.color)
                        .goatSingleLineLabel()
                    Text(subtitle)
                        .goatScaledFont(size: 13, weight: .regular)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatSingleLineLabel()
                }
                Spacer(minLength: 8)
                Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                    .goatScaledFont(size: 12, weight: .medium)
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 13)
            .frame(minHeight: 56)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityValue(isExpanded ? "Expanded" : "Collapsed")
    }
}

/// Custom answer field. RN `rounded-2xl` is 16pt (`PendingUserInputBody` via InboxTabScreen).
struct InboxCustomAnswerField: View {
    @Environment(\.goatPalette) private var palette
    let placeholder: String
    @Binding var text: String
    /// RN `editable={!disabled}` (InboxTabScreen.tsx:1168).
    var isDisabled = false

    var body: some View {
        TextField(placeholder, text: $text, axis: .vertical)
            .disabled(isDisabled)
            .textFieldStyle(.plain)
            .goatScaledFont(size: 14)
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(minHeight: 48)
            .background(palette.screen.color)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            }
    }
}

/// RN `SecretRequestCard` CARD_FIELDS, in order (`SecretRequestCard.tsx:33-39`).
enum InboxCardField: String, CaseIterable, Identifiable, Sendable {
    case number
    case expiryMonth
    case expiryYear
    case cvc
    case name

    var id: String { rawValue }

    var label: String {
        switch self {
        case .number: return "Card number"
        case .expiryMonth: return "Expiry month"
        case .expiryYear: return "Expiry year"
        case .cvc: return "CVC"
        case .name: return "Name on card"
        }
    }
}

/// Secret request input. Secret values use `SecureField` (RN `SecretTextInput` / `secureTextEntry`), with
/// autocorrection, capitalization and autofill off like RN (`SecretRequestCard.tsx:170-183`).
struct InboxSecretField: View {
    @Environment(\.goatPalette) private var palette
    let placeholder: String
    let isSecure: Bool
    @Binding var text: String

    var body: some View {
        Group {
            if isSecure {
                SecureField(placeholder, text: $text)
            } else {
                TextField(placeholder, text: $text)
            }
        }
        .textFieldStyle(.plain)
        .autocorrectionDisabled()
        #if os(iOS)
        .textInputAutocapitalization(.never)
        .textContentType(nil)
        #endif
        .goatScaledFont(size: 15)
        .foregroundStyle(palette.foreground.color)
        .padding(.horizontal, 14)
        .frame(minHeight: 48)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        }
        .accessibilityLabel(placeholder)
    }
}

/// Opaque disabled fill for submit pills. Approval option pills stay on the RN 50% treatment instead.
struct InboxSendPillStyle {
    let background: GoatHexColor
    let foreground: GoatHexColor

    static func colors(isEnabled: Bool, palette: GoatColorPalette) -> InboxSendPillStyle {
        isEnabled
            ? InboxSendPillStyle(background: palette.primary, foreground: palette.primaryForeground)
            : InboxSendPillStyle(background: palette.groupedCard, foreground: palette.foregroundMuted)
    }
}

struct InboxSubmitPill: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let isEnabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .goatScaledFont(size: 12, weight: .semibold)
                .foregroundStyle(InboxSendPillStyle.colors(isEnabled: isEnabled, palette: palette).foreground.color)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                .background(InboxSendPillStyle.colors(isEnabled: isEnabled, palette: palette).background.color)
                .clipShape(Capsule())
        }
        .buttonStyle(.plain)
        .disabled(!isEnabled)
    }
}

struct InboxEmptyState: View {
    @Environment(\.goatPalette) private var palette

    var body: some View {
        VStack(spacing: 6) {
            Image(systemName: "tray")
                .font(.system(size: 36, weight: .regular))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            Text(InboxEmptyCopy.title)
                .goatScaledFont(size: 17, weight: .semibold)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(InboxEmptyCopy.detail)
                .goatScaledFont(size: 14, weight: .regular)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .padding(.horizontal, 40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct InboxLoadingSkeleton: View {
    @Environment(\.goatPalette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Loading requests…")
                .goatScaledFont(size: 14)
                .foregroundStyle(palette.foregroundMuted.color)
            ForEach(0..<3, id: \.self) { _ in
                VStack(alignment: .leading, spacing: 12) {
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(palette.groupedCard.color)
                        .frame(width: 144, height: 12)
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .fill(palette.groupedCard.color)
                        .frame(width: 220, height: 16)
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .rnInboxCardStyle(palette, radius: 20)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Loading requests…")
    }
}
