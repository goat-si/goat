import SwiftUI

/// "Advanced": Pen link, then Address and Code, collapsed by default (RN PairingManualSection.tsx:77-182).
struct PairingManualSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: PairingViewModel

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Button {
                viewModel.toggleAdvanced()
            } label: {
                HStack {
                    Text("Advanced")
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
            .accessibilityValue(viewModel.advancedExpanded ? "Expanded" : "Collapsed")

            if viewModel.advancedExpanded {
                expanded
            }
        }
    }

    private var expanded: some View {
        VStack(alignment: .leading, spacing: 12) {
            caption("Or paste a Pen pairing link", medium: true)
            fieldGroup(hasError: false) {
                PairingInputRow(
                    label: "Pen link",
                    placeholder: "goat2://pair?pen=…",
                    text: Binding(get: { viewModel.penLinkInput }, set: { viewModel.penLinkChanged($0) }),
                    isURL: true,
                    onSubmit: { Task { await viewModel.submitPenLink() } }
                )
            }
            PairingPillButton(title: "Pair with link", tone: .primary, isDisabled: viewModel.penLinkSubmitDisabled) {
                Task { await viewModel.submitPenLink() }
            }
            .padding(.horizontal, 4)
            caption("Paste a goat2://pair?pen=… link from GOAT Desktop to verify a 6-digit code without using the camera.")

            caption("Enter address manually", medium: true)
                .padding(.top, 12)
            fieldGroup(hasError: viewModel.pairingConnectionError != nil) {
                PairingInputRow(
                    label: "Address",
                    placeholder: "192.168.1.100:3773",
                    text: Binding(get: { viewModel.hostInput }, set: { viewModel.hostChanged($0) }),
                    isURL: true,
                    onSubmit: nil
                )
                Rectangle()
                    .fill(palette.border.color)
                    .frame(height: GoatTokens.Layout.hairlineWidth)
                    .padding(.leading, 16)
                PairingInputRow(
                    label: "Code",
                    placeholder: GoatL10n.string(.pairingCodeLabel, locale: effectiveLocale),
                    text: Binding(get: { viewModel.codeInput }, set: { viewModel.codeChanged($0) }),
                    isURL: false,
                    onSubmit: {
                        guard !viewModel.hubSubmitDisabled else { return }
                        Task { await viewModel.submitHub() }
                    }
                )
            }
            PairingPillButton(
                title: viewModel.isSubmitting
                    ? GoatL10n.string(.machinesConnecting, locale: effectiveLocale)
                    : GoatL10n.string(.actionConnect, locale: effectiveLocale),
                tone: .primary,
                isDisabled: viewModel.hubSubmitDisabled
            ) {
                Task { await viewModel.submitHub() }
            }
            .padding(.horizontal, 4)
            caption("For machines on your local network or tailnet. The machine keeps its own provider credentials.")
            caption("Address and code pair a GOAT 1 hub. A GOAT 2 computer pairs with its QR code or pairing link.")
        }
    }

    private func caption(_ text: String, medium: Bool = false) -> some View {
        Text(text)
            .font(medium ? .subheadline.weight(.medium) : .subheadline)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 16)
    }

    private func fieldGroup<Content: View>(hasError: Bool, @ViewBuilder content: () -> Content) -> some View {
        VStack(spacing: 0, content: content)
            .background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
            .overlay(
                RoundedRectangle(cornerRadius: 26, style: .continuous)
                    .strokeBorder(hasError ? palette.danger.color : Color.clear, lineWidth: GoatTokens.Layout.borderWidth)
            )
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

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)
            TextField(placeholder, text: $text)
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
