import SwiftUI

/// Stop and Resume copy for this phone. The computer takes `stop_computer_use` from a phone but refuses
/// `resume_computer_use` (phone_policy.rs, ResumeComputerUse), so the copy names the place where Resume works.
enum RemoteBrowserPhoneCopy {
    static func stopDisclosure(machineName: String?, locale: Locale = GoatL10n.activeLocale) -> String {
        let name = machineName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let machine = name.isEmpty ? RemoteBrowserL10n.defaultMachineLabel(locale: locale) : name
        return GoatL10n.isKoreanLocale(locale)
            ? "\(machine)의 브라우저, 화면 및 기기에 대한 모든 에이전트 제어를 즉시 중지해요. 대화는 계속되며, 재개는 컴퓨터의 GOAT에서 할 수 있어요."
            : "Stop pauses all agent control of browsers, screens and devices on \(machine) right away. The conversation keeps going. You can resume from GOAT on your computer."
    }

    static func resumeOnComputer(surface: RemoteBrowserSurface, locale: Locale = GoatL10n.activeLocale) -> String {
        let korean = GoatL10n.isKoreanLocale(locale)
        switch surface {
        case .browser:
            return korean ? "브라우저 제어를 재개하려면 컴퓨터의 GOAT를 여세요." : "To resume browser control, open GOAT on your computer."
        case .desktop:
            return korean ? "컴퓨터 사용을 재개하려면 컴퓨터의 GOAT를 여세요." : "To resume computer use, open GOAT on your computer."
        }
    }
}

/// The RN control dock (`BrowserPreviewRouteScreen.tsx` `goat2-live-view-controls`): edge-to-edge bottom panel
/// with address field + Go pill, error/status/stop notices, bordered circular Back/Forward/Reload pills, solid
/// crimson Stop control pill, Take/Release control pill, and the text row while in control.
struct RemoteBrowserControlDock: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: RemoteBrowserViewModel
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    @State private var addressSelection: TextSelection?
    @State private var isEditingAddress = false
    @State private var isEditingText = false
    @FocusState private var addressFocused: Bool
    @FocusState private var textFocused: Bool

    /// RN `--color-composer-stop` crimson fill with white foreground (`BrowserPreviewRouteScreen.tsx:645-657`).
    private var stopButtonFill: Color {
        ThreadRNFeedStyle.isDark(palette) ? Color(red: 0.72, green: 0.11, blue: 0.18) : Color(red: 0.57, green: 0.09, blue: 0.16)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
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
                VStack(alignment: .leading, spacing: 8) {
                    if viewModel.surface == .browser { historyButtons }
                    HStack(spacing: 8) {
                        Spacer(minLength: 0)
                        controlButtons
                    }
                }
            }
            if viewModel.hasControlLease {
                RemoteBrowserKeyRow { viewModel.pressKey($0) }
                textRow
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color.ignoresSafeArea(edges: .bottom))
        .overlay(alignment: .top) {
            Rectangle()
                .fill(palette.border.color)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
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
        [
            viewModel.statusNotice,
            viewModel.showsStop ? RemoteBrowserPhoneCopy.stopDisclosure(machineName: viewModel.remoteMachineName) : nil,
            viewModel.displayBrowserStoppedNotice == nil ? nil : RemoteBrowserL10n.browserStoppedNotice(canResume: false),
            viewModel.showsDockResume ? RemoteBrowserPhoneCopy.resumeOnComputer(surface: viewModel.surface) : nil,
        ].compactMap { $0 }
    }

    private var historyButtons: some View {
        HStack(spacing: 6) {
            historyPill(symbol: "chevron.left", label: "Back", isEnabled: viewModel.hasControlLease) {
                viewModel.goBack()
            }
            historyPill(symbol: "chevron.right", label: "Forward", isEnabled: viewModel.hasControlLease) {
                viewModel.goForward()
            }
            historyPill(symbol: "arrow.clockwise", label: "Reload page", isEnabled: viewModel.hasControlLease) {
                viewModel.reload()
            }
        }
    }

    /// RN `ControlPill` circle (`ControlPill.tsx:55-68`): 44pt bordered circle on `bg-subtle`.
    private func historyPill(symbol: String, label: String, isEnabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color, in: Circle())
                .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                .contentShape(Circle())
                .opacity(isEnabled ? 1 : 0.45)
        }
        .buttonStyle(.plain)
        .disabled(!isEnabled)
        .accessibilityLabel(label)
    }

    private var controlButtons: some View {
        HStack(spacing: 8) {
            if viewModel.showsStop {
                Button {
                    Task { await viewModel.emergencyStop() }
                } label: {
                    HStack(spacing: 6) {
                        if viewModel.isStopping {
                            ProgressView()
                                .controlSize(.small)
                                .tint(.white)
                        } else {
                            Image(systemName: "stop.fill")
                                .font(.system(size: 11, weight: .semibold))
                        }
                        Text(viewModel.isStopping ? "Stopping..." : viewModel.surface.stopLabel)
                            .font(.system(size: 13, weight: .semibold))
                            .lineLimit(1)
                    }
                    .foregroundStyle(Color.white)
                    .padding(.horizontal, 16)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(stopButtonFill, in: Capsule())
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .disabled(viewModel.isStopping)
                .accessibilityLabel(viewModel.surface.stopLabel)
                .fixedSize()
            }
            if viewModel.isInControl {
                secondaryControlPill("Release control", isDisabled: viewModel.isControlBusy || viewModel.isStopping) {
                    Task { await viewModel.releaseControl() }
                }
            } else if viewModel.showsTakeControl {
                secondaryControlPill("Take control", isDisabled: !viewModel.canTakeControl) {
                    Task { await viewModel.takeControl() }
                }
            }
        }
    }

    private func secondaryControlPill(_ title: String, isDisabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .padding(.horizontal, 16)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color, in: Capsule())
                .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                .contentShape(Capsule())
                .opacity(isDisabled ? 0.45 : 1)
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .accessibilityLabel(title)
        .fixedSize()
    }

    // MARK: Address

    private var addressBar: some View {
        let enabled = viewModel.canEditAddress
        let placeholder = RemoteBrowserL10n.string(viewModel.opensNewTab ? .openPage : .enterURL, locale: language)
        let addressLabel = RemoteBrowserL10n.string(.address, locale: language)
        let canSubmit = enabled && !viewModel.addressDraft.trimmingCharacters(in: .whitespaces).isEmpty
        return VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                well(isEnabled: enabled) {
                    if isEditingAddress, enabled {
                        HStack {
                            TextField(placeholder, text: $viewModel.addressDraft, selection: $addressSelection)
                                .textFieldStyle(.plain)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                                .autocorrectionDisabled()
                                .focused($addressFocused)
                                .onSubmit { submitAddress() }
                                .remoteBrowserURLFieldTraits()
                                .accessibilityLabel(addressLabel)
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
                            placeholder: placeholder,
                            accessibilityLabel: addressLabel,
                            truncation: .middle
                        ) {
                            isEditingAddress = true
                            addressFocused = true
                        }
                        .disabled(!enabled)
                    }
                }
                if viewModel.newTabRequested, !viewModel.tabs.isEmpty {
                    RemoteBrowserIconButton(symbol: "xmark", label: GoatL10n.string(.actionCancel, locale: language)) {
                        addressFocused = false
                        viewModel.cancelNewTab()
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
        .onChange(of: viewModel.newTabRequested) { _, requested in
            guard requested else { return }
            isEditingAddress = true
            addressFocused = true
        }
        .onChange(of: viewModel.activeTabId) { _, _ in
            addressFocused = false
            isEditingAddress = false
        }
    }

    private func submitAddress() {
        Task {
            await viewModel.submitAddress()
            if viewModel.addressError == nil { addressFocused = false }
        }
    }

    // MARK: Text

    private var textRow: some View {
        HStack(spacing: 8) {
            well(isEnabled: true) {
                if isEditingText {
                    #if os(iOS)
                    RemoteBrowserTextField(
                        placeholder: viewModel.surface.textPlaceholder, text: $viewModel.textDraft, isEditing: $isEditingText,
                        onSubmit: { viewModel.submitText() }, onKey: { viewModel.pressKey($0) }
                    )
                    #else
                    TextField(viewModel.surface.textPlaceholder, text: $viewModel.textDraft)
                        .textFieldStyle(.plain)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .autocorrectionDisabled()
                        .remoteBrowserPlainTextFieldTraits()
                        .focused($textFocused)
                        .onSubmit { viewModel.submitText() }
                    #endif
                } else {
                    restingField(
                        text: viewModel.textDraft,
                        placeholder: viewModel.surface.textPlaceholder,
                        accessibilityLabel: viewModel.surface.textPlaceholder,
                        truncation: .tail
                    ) {
                        isEditingText = true
                        #if !os(iOS)
                        textFocused = true
                        #endif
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

    /// One bordered capsule input well matching RN `LiveViewAddressBar.tsx` (`border-input-border bg-input`).
    private func well<Content: View>(isEnabled: Bool, @ViewBuilder content: () -> Content) -> some View {
        content()
            .padding(.horizontal, 16)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .background(palette.recessedTray.color, in: Capsule())
            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
            .opacity(isEnabled ? 1 : 0.65)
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
