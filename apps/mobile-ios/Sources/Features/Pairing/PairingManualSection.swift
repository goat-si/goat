import SwiftUI

/// "Advanced": the Pen link field, collapsed by default. RN also has Address and Code there. They only fit a GOAT 1 hub.
struct PairingManualSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: PairingViewModel

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Button {
                viewModel.toggleAdvanced()
            } label: {
                HStack {
                    Text(localized("Advanced"))
                        .font(.callout)
                        .foregroundStyle(palette.foreground.color)
                    Spacer()
                    Image(systemName: viewModel.advancedExpanded ? "chevron.up" : "chevron.down")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.horizontal, 16)
                .frame(minHeight: 52)
                .background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
                .contentShape(RoundedRectangle(cornerRadius: 26, style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityValue(viewModel.advancedExpanded ? localized("Expanded") : localized("Collapsed"))

            if viewModel.advancedExpanded {
                expanded
            }
        }
    }

    private var expanded: some View {
        VStack(alignment: .leading, spacing: 12) {
            caption(GoatL10n.string(.pairingPasteLink, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), medium: true)
            fieldGroup {
                PairingInputRow(
                    label: localized("Pen link"),
                    placeholder: "goat2://pair?pen=…",
                    text: Binding(get: { viewModel.penLinkInput }, set: { viewModel.penLinkChanged($0) }),
                    isURL: true,
                    onSubmit: { Task { await viewModel.submitPenLink() } },
                    onTyping: { viewModel.setTyping($0, in: .link) }
                )
            }
            PairingPillButton(title: localized("Pair with link"), tone: .primary, isDisabled: viewModel.penLinkSubmitDisabled) {
                Task { await viewModel.submitPenLink() }
            }
            .padding(.horizontal, 4)
            caption(localized("Paste a goat2://pair?pen=… link from GOAT Desktop to verify a 6-digit code without using the camera."))
        }
    }

    private func caption(_ text: String, medium: Bool = false) -> some View {
        Text(text)
            .font(medium ? .subheadline.weight(.medium) : .subheadline)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 16)
    }

    private func fieldGroup<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        VStack(spacing: 0, content: content)
            .background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
    }
}

/// Says whether a field has the cursor.
struct PairingTypingField: ViewModifier {
    let onChange: (Bool) -> Void
    @FocusState private var isFocused: Bool

    func body(content: Content) -> some View {
        content
            .focused($isFocused)
            .onChange(of: isFocused) { _, focused in onChange(focused) }
            .onDisappear { onChange(false) }
    }
}

/// Label stacked above its field so long translations and large Dynamic Type never squeeze the input
/// (RN PairingInputRow, PairingManualSection.tsx:8-35).
struct PairingInputRow: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    let placeholder: String
    @Binding var text: String
    let isURL: Bool
    let onSubmit: (() -> Void)?
    var onTyping: (Bool) -> Void = { _ in }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)
            TextField(placeholder, text: $text)
                .modifier(PairingTypingField(onChange: onTyping))
                .font(.body)
                .foregroundStyle(palette.foreground.color)
                .autocorrectionDisabled()
                .truncationMode(.middle)
                #if os(iOS)
                .textInputAutocapitalization(.never)
                .keyboardType(isURL ? .URL : .default)
                #endif
                .submitLabel(onSubmit == nil ? .next : .go)
                .onSubmit { onSubmit?() }
                .frame(minHeight: 44)
                .accessibilityLabel(label)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
    }
}
