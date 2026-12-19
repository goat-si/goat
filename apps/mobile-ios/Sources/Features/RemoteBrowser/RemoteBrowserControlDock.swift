import SwiftUI

/// The RN control dock (BrowserPreviewRouteScreen.tsx goat2-live-view-controls) as one floating glass panel:
/// address field, error line, notices, Back / Forward / Reload with Stop browser control and Take or Release
/// control, then the text row while in control.
struct RemoteBrowserControlDock: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: RemoteBrowserViewModel

    @State private var addressSelection: TextSelection?
    @State private var isEditingAddress = false
    @State private var isEditingText = false
    @FocusState private var addressFocused: Bool
    @FocusState private var textFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if viewModel.showsAddressBar {
                addressBar
            }
            if let error = viewModel.errorMessage {
                Text(error)
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            ForEach(notices, id: \.self) { notice in
                Text(notice)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
            // RN flex-wrap row: history on the left, Stop and Take/Release on the right, wrapping to a second
            // line when the phone is too narrow for both groups.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    if viewModel.surface == .browser { historyButtons }
                    Spacer(minLength: 0)
                    controlButtons
                }
                VStack(alignment: .leading, spacing: 6) {
                    if viewModel.surface == .browser { historyButtons }
                    HStack(spacing: 8) {
                        Spacer(minLength: 0)
                        controlButtons
                    }
                }
            }
            if viewModel.hasControlLease {
                textRow
            }
        }
        .padding(12)
        .remoteBrowserFloatingChrome(RoundedRectangle(cornerRadius: GoatTokens.Radius.expandedCard, style: .continuous))
        .onChange(of: viewModel.hasControlLease) { _, inControl in
            if !inControl {
                addressFocused = false
                textFocused = false
                isEditingAddress = false
                isEditingText = false
            }
        }
    }

    private var notices: [String] {
        [viewModel.statusNotice, viewModel.stopDisclosure, viewModel.surface == .browser ? viewModel.browserStoppedNotice : nil].compactMap { $0 }
    }

    private var historyButtons: some View {
        HStack(spacing: 0) {
            RemoteBrowserIconButton(symbol: "chevron.left", label: "Back", isEnabled: viewModel.hasControlLease) {
                viewModel.goBack()
            }
            RemoteBrowserIconButton(symbol: "chevron.right", label: "Forward", isEnabled: viewModel.hasControlLease) {
                viewModel.goForward()
            }
            RemoteBrowserIconButton(symbol: "arrow.clockwise", label: "Reload page", isEnabled: viewModel.hasControlLease) {
                viewModel.reload()
            }
        }
    }

    private var controlButtons: some View {
        HStack(spacing: 8) {
            if viewModel.showsStop {
                GoatSecondaryButton(
                    viewModel.isStopping ? "Stopping..." : viewModel.surface.stopLabel,
                    systemImage: "stop.fill",
                    isDestructive: true,
                    isDisabled: viewModel.isStopping
                ) {
                    Task { await viewModel.emergencyStop() }
                }
                .fixedSize()
            }
            if viewModel.isInControl {
                GoatSecondaryButton("Release control", isDisabled: viewModel.isControlBusy || viewModel.isStopping) {
                    Task { await viewModel.releaseControl() }
                }
                .fixedSize()
            } else if viewModel.showsTakeControl {
                GoatSecondaryButton("Take control", isDisabled: !viewModel.canTakeControl) {
                    Task { await viewModel.takeControl() }
                }
                .fixedSize()
            }
        }
    }

    // MARK: Address

    private var addressBar: some View {
        let enabled = viewModel.hasControlLease && !viewModel.isNavigating
        let canSubmit = enabled && !viewModel.addressDraft.trimmingCharacters(in: .whitespaces).isEmpty
        return VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                well(isEnabled: enabled) {
                    if isEditingAddress, enabled {
                        HStack {
                            TextField("Enter a URL", text: $viewModel.addressDraft, selection: $addressSelection)
                                .textFieldStyle(.plain)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                                .autocorrectionDisabled()
                                .focused($addressFocused)
                                .onSubmit { submitAddress() }
                                .remoteBrowserURLFieldTraits()
                                .accessibilityLabel("Address")
                            if !viewModel.addressDraft.isEmpty {
                                Button {
                                    viewModel.addressDraft = ""
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel("Clear address")
                            }
                        }
                    } else {
                        restingField(
                            text: viewModel.addressDraft,
                            placeholder: "Enter a URL",
                            accessibilityLabel: "Address",
                            truncation: .middle
                        ) {
                            isEditingAddress = true
                            addressFocused = true
                        }
                        .disabled(!enabled)
                    }
                }
                GoatSecondaryButton("Go", isDisabled: !canSubmit) { submitAddress() }
                    .fixedSize()
            }
            if let addressError = viewModel.addressError {
                Text(addressError)
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 16)
            }
        }
        .onChange(of: addressFocused) { _, focused in
            if focused {
                // LiveViewAddressBar.tsx:70-71 selects the whole address on focus.
                addressSelection = TextSelection(range: viewModel.addressDraft.startIndex..<viewModel.addressDraft.endIndex)
            } else {
                isEditingAddress = false
            }
        }
        .onChange(of: viewModel.activeTabId) { _, _ in
            addressFocused = false
            isEditingAddress = false
        }
    }

    private func submitAddress() {
        Task {
            await viewModel.navigate()
            if viewModel.addressError == nil { addressFocused = false }
        }
    }

    // MARK: Text

    private var textRow: some View {
        HStack(spacing: 8) {
            well(isEnabled: true) {
                if isEditingText {
                    TextField(viewModel.surface.textPlaceholder, text: $viewModel.textDraft)
                        .textFieldStyle(.plain)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .autocorrectionDisabled()
                        .remoteBrowserPlainTextFieldTraits()
                        .focused($textFocused)
                        .onSubmit { viewModel.sendText() }
                } else {
                    restingField(
                        text: viewModel.textDraft,
                        placeholder: viewModel.surface.textPlaceholder,
                        accessibilityLabel: viewModel.surface.textPlaceholder,
                        truncation: .tail
                    ) {
                        isEditingText = true
                        textFocused = true
                    }
                }
            }
            GoatSecondaryButton("Send", isDisabled: viewModel.textDraft.isEmpty) { viewModel.sendText() }
                .fixedSize()
        }
        .onChange(of: textFocused) { _, focused in
            if !focused { isEditingText = false }
        }
    }

    // MARK: Pieces

    /// One recessed capsule well (no border) holding a field.
    private func well<Content: View>(isEnabled: Bool, @ViewBuilder content: () -> Content) -> some View {
        content()
            .padding(.horizontal, 16)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .background(palette.groupedCard.color, in: Capsule())
            .opacity(isEnabled ? 1 : 0.45)
    }

    /// The field at rest: its value or placeholder; tapping it turns it into the text field.
    private func restingField(
        text: String,
        placeholder: String,
        accessibilityLabel: String,
        truncation: Text.TruncationMode,
        onTap: @escaping () -> Void
    ) -> some View {
        Button(action: onTap) {
            Text(text.isEmpty ? placeholder : text)
                .font(.body)
                .foregroundStyle(text.isEmpty ? palette.foregroundMuted.color : palette.foreground.color)
                .lineLimit(1)
                .truncationMode(truncation)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityValue(text)
    }
}

private extension View {
    /// URL keyboard with no auto-capitalization and Go as the return key (LiveViewAddressBar.tsx).
    @ViewBuilder
    func remoteBrowserURLFieldTraits() -> some View {
        #if os(iOS)
        self
            .textInputAutocapitalization(.never)
            .keyboardType(.URL)
            .textContentType(.URL)
            .submitLabel(.go)
        #else
        self
        #endif
    }

    /// No auto-capitalization and Send as the return key.
    @ViewBuilder
    func remoteBrowserPlainTextFieldTraits() -> some View {
        #if os(iOS)
        self
            .textInputAutocapitalization(.never)
            .submitLabel(.send)
        #else
        self
        #endif
    }
}
