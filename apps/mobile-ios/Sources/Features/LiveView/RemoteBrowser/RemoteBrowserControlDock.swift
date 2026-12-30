import SwiftUI

/// Stop and Resume copy for this phone. The computer takes `stop_computer_use` from a phone but refuses
/// `resume_computer_use` (phone_policy.rs, ResumeComputerUse), so the copy names the place where Resume works.
enum RemoteBrowserPhoneCopy {
    static func stopDisclosure(machineName: String?, locale: Locale = GoatL10n.activeLocale) -> String {
        let name = machineName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let machine = name.isEmpty ? RemoteBrowserL10n.defaultMachineLabel(locale: locale) : name
        return String(format: RemoteBrowserL10n.string(.stopDisclosure, locale: locale), machine)
    }

    static func resumeOnComputer(surface: RemoteBrowserSurface, locale: Locale = GoatL10n.activeLocale) -> String {
        RemoteBrowserL10n.string(surface == .browser ? .resumeBrowser : .resumeDesktop, locale: locale)
    }
}

/// Mode-split control dock for Remote Browser & Desktop Live View (`PHIL-01..07`, `INV-03`, `§2.3`):
/// - View Mode (`!hasControlLease && !opensNewTab`): delegates to `RemoteBrowserViewModeDock` (no empty disabled
///   URL input and no dimmed history circles).
/// - Direct Control / Open-Page Mode: expands inline active status bar (`제어 중 · 놓기`), `--radius-control` (`10pt`)
///   address bar, enabled Back/Forward/Reload controls, and TextEntry -> KeyRow (matching Android vertical order).
struct RemoteBrowserControlDock: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: RemoteBrowserViewModel
    var onOpenTabsSheet: () -> Void = {}
    var onRequestCloseTab: () -> Void = {}
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ key: RemoteBrowserL10n.Key) -> String { RemoteBrowserL10n.string(key, locale: language) }

    @State private var addressSelection: TextSelection?
    @State private var isEditingAddress = false
    @State private var isEditingText = false
    @FocusState private var addressFocused: Bool
    @FocusState private var textFocused: Bool

    private let controlRadius: CGFloat = 10

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if viewModel.hasControlLease {
                activeControlHeader
            }
            if viewModel.showsInteractiveAddressBar {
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
            if viewModel.showsDockControls {
                if viewModel.hasControlLease {
                    directControlActionRow
                } else if !viewModel.opensNewTab {
                    RemoteBrowserViewModeDock(
                        viewModel: viewModel,
                        onOpenTabsSheet: onOpenTabsSheet,
                        onRequestCloseTab: onRequestCloseTab,
                        onEmergencyStop: { Task { await viewModel.emergencyStop() } }
                    )
                }
            }
            if viewModel.hasControlLease {
                // Unified iOS + Android vertical order: TextEntry above quick KeyRow so keys sit beside the IME.
                textRow
                RemoteBrowserKeyRow { viewModel.pressKey($0) }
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
            viewModel.showsStop ? RemoteBrowserPhoneCopy.stopDisclosure(machineName: viewModel.remoteMachineName, locale: language) : nil,
            viewModel.displayBrowserStoppedNotice == nil ? nil : t(.browserStopped),
            viewModel.showsDockResume ? RemoteBrowserPhoneCopy.resumeOnComputer(surface: viewModel.surface, locale: language) : nil,
        ].compactMap { $0 }.uniqued()
    }

    private var activeControlHeader: some View {
        HStack(spacing: 8) {
            HStack(spacing: 6) {
                Circle()
                    .fill(palette.primary.color)
                    .frame(width: 7, height: 7)
                    .accessibilityHidden(true)
                Text(RemoteBrowserL10n.controllingActivePill(locale: language))
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            Button {
                Task { await viewModel.releaseControl() }
            } label: {
                Text(RemoteBrowserL10n.releaseShortLabel(locale: language))
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
                    .contentShape(RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
            }
            .buttonStyle(.plain)
            .disabled(viewModel.isControlBusy || viewModel.isStopping)
            .accessibilityLabel(t(.releaseControl))
            .accessibilityIdentifier("remote-browser-release-control")
        }
    }

    private var directControlActionRow: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) {
                if viewModel.surface == .browser { historyButtons }
                Spacer(minLength: 0)
                if viewModel.showsStop { stopButton }
            }
            VStack(alignment: .leading, spacing: 8) {
                if viewModel.surface == .browser { historyButtons }
                if viewModel.showsStop {
                    HStack { Spacer(minLength: 0); stopButton }
                }
            }
        }
    }

    private var historyButtons: some View {
        HStack(spacing: 6) {
            historyButton(symbol: "chevron.left", label: t(.back)) { viewModel.goBack() }
            historyButton(symbol: "chevron.right", label: t(.forward)) { viewModel.goForward() }
            historyButton(symbol: "arrow.clockwise", label: t(.reload)) { viewModel.reload() }
        }
    }

    private func historyButton(symbol: String, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
                .contentShape(RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    private var stopButton: some View {
        let stopTitle = viewModel.surface.stopLabel(locale: language)
        return Button {
            Task { await viewModel.emergencyStop() }
        } label: {
            HStack(spacing: 6) {
                if viewModel.isStopping {
                    ProgressView().controlSize(.small).tint(.white)
                } else {
                    Image(systemName: "stop.fill").font(.system(size: 11, weight: .semibold))
                }
                Text(viewModel.isStopping ? t(.stopping) : stopTitle)
                    .font(.system(size: 13, weight: .semibold))
                    .lineLimit(1)
            }
            .foregroundStyle(Color.white)
            .padding(.horizontal, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.stopActionFill.color, in: RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
            .contentShape(RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(viewModel.isStopping)
        .accessibilityLabel(stopTitle)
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
                inputWell(isEnabled: enabled) {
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
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                .buttonStyle(.plain)
                                .accessibilityLabel(t(.clearAddress))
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
                dockActionButton(t(.go), enabled: canSubmit) { submitAddress() }
            }
            if let addressError = viewModel.addressError {
                Text(addressError)
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .padding(.horizontal, 12)
            }
        }
        .onChange(of: addressFocused) { _, focused in
            if focused {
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
        let placeholder = viewModel.surface.textPlaceholder(locale: language)
        return HStack(spacing: 8) {
            inputWell(isEnabled: true) {
                if isEditingText {
                    #if os(iOS)
                    RemoteBrowserTextField(
                        placeholder: placeholder, text: $viewModel.textDraft, isEditing: $isEditingText,
                        onSubmit: { viewModel.submitText() }, onKey: { viewModel.pressKey($0) }
                    )
                    #else
                    TextField(placeholder, text: $viewModel.textDraft)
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
                        placeholder: placeholder,
                        accessibilityLabel: placeholder,
                        truncation: .tail
                    ) {
                        isEditingText = true
                        #if !os(iOS)
                        textFocused = true
                        #endif
                    }
                }
            }
            dockActionButton(t(.send), enabled: !viewModel.textDraft.isEmpty) { viewModel.sendText() }
        }
        .onChange(of: textFocused) { _, focused in
            if !focused { isEditingText = false }
        }
    }

    // MARK: Pieces

    private func dockActionButton(_ title: String, enabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(enabled ? palette.primaryForeground.color : palette.foregroundMuted.color)
                .padding(.horizontal, 14)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(
                    enabled ? palette.primary.color : palette.groupedCard.color,
                    in: RoundedRectangle(cornerRadius: controlRadius, style: .continuous)
                )
                .contentShape(RoundedRectangle(cornerRadius: controlRadius, style: .continuous))
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .fixedSize()
    }

    private func inputWell<Content: View>(isEnabled: Bool, @ViewBuilder content: () -> Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: controlRadius, style: .continuous)
        return content()
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .background(palette.recessedTray.color, in: shape)
            .overlay(shape.strokeBorder(palette.border.color, lineWidth: 0.5))
            .opacity(isEnabled ? 1 : 0.7)
    }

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
