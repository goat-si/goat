import SwiftUI

/// Pen pairing status card: progress, the 6-digit verification code, the outcome and its next action
/// (RN PairingViewCard.tsx:121-585).
struct PairingViewCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: PairingViewModel
    let onOpenSettings: () -> Void
    /// GOAT's face above the card already shows that the phone is connecting.
    var hasFace = false

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private func localized(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: effectiveLocale) }

    var body: some View {
        if let view = viewModel.displayedPenView {
            if view != .superseded {
                VStack(alignment: .leading, spacing: 12) {
                    content(view)
                    if let error = viewModel.penError {
                        Text(error).font(.subheadline).foregroundStyle(palette.danger.color)
                    }
                }
                .modifier(PairingCardBackground(padding: 16))
                .accessibilityElement(children: .contain)
            }
        } else if let error = viewModel.penError {
            VStack(alignment: .leading, spacing: 12) {
                statusRow(symbol: "exclamationmark.circle", tint: palette.danger.color, title: PairingCopy.failedTitle(locale: effectiveLocale), detail: error, detailColor: palette.danger.color)
                PairingPillButton(title: PairingCopy.scanAgain(locale: effectiveLocale)) { viewModel.penScanAgain() }
            }
            .modifier(PairingCardBackground(padding: 16))
        }
    }

    @ViewBuilder
    private func content(_ view: PenPairingView) -> some View {
        switch view {
        case .dialling(let replacing):
            progress(replacing ? localized("Replacing existing phone key…") : localized("Connecting to machine…"))
            notice
            PairingPillButton(title: GoatL10n.string(.actionCancel, locale: effectiveLocale)) { viewModel.penCancel() }
        case .requesting:
            progress(localized("Sending pairing request…"))
            notice
            PairingPillButton(title: GoatL10n.string(.actionCancel, locale: effectiveLocale)) { viewModel.penCancel() }
        case .code(let code):
            codeContent(code)
        case .checking:
            progress(GoatL10n.string(.pairingCheckingStatus, locale: effectiveLocale), emphasized: true)
            if let code = viewModel.lastPairingCode {
                codeBlock(code, font: .title2)
            }
            Text(viewModel.networkNotice ?? localized("Verifying approval from GOAT Desktop. Keep your machine online while confirmation completes."))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
            PairingFlowLayout(spacing: 8) {
                PairingPillButton(title: GoatL10n.string(.pairingCancel, locale: effectiveLocale)) { viewModel.penCancel() }
                PairingPillButton(title: PairingCopy.scanAgain(locale: effectiveLocale)) { viewModel.penScanAgain() }
            }
        case .paired:
            pairedContent
        case .refused(let reason):
            statusRow(symbol: "xmark.circle.fill", tint: palette.danger.color, title: PairingCopy.refusedTitle(locale: effectiveLocale), detail: PairingCopy.refusal(reason, locale: effectiveLocale))
            PairingPillButton(title: PairingCopy.scanAgain(locale: effectiveLocale)) { viewModel.penScanAgain() }
        case .notPaired(let reason):
            let formatted = PairingCopy.notPaired(reason: reason, isOffline: viewModel.isOffline, locale: effectiveLocale)
            statusRow(symbol: "exclamationmark.circle", tint: palette.danger.color, title: PairingCopy.notPairedTitle(locale: effectiveLocale), detail: formatted.message)
            PairingFlowLayout(spacing: 8) {
                if formatted.showLocalNetworkSettings {
                    PairingPillButton(
                        title: GoatL10n.string(.paletteOpenSettings, locale: effectiveLocale),
                        tone: .primary,
                        action: onOpenSettings
                    )
                }
                PairingPillButton(title: PairingCopy.scanAgain(locale: effectiveLocale)) { viewModel.penScanAgain() }
            }
        case .notConfirmed:
            statusRow(symbol: "clock", tint: palette.iconMuted.color, title: localized("Pairing not confirmed"), detail: localized("Pairing was not confirmed in time."))
            PairingPillButton(title: localized("Discard and scan again")) { viewModel.discardPendingAndScanAgain() }
        case .connectOnce:
            infoRow(localized("Open a connection to this machine once before pairing again."))
        case .pendingUnresolved:
            infoRow(localized("An earlier pairing attempt is still pending for this machine."))
            PairingFlowLayout(spacing: 8) {
                PairingPillButton(title: localized("Resume pairing"), tone: .primary) { viewModel.resumePending() }
                PairingPillButton(title: localized("Discard and scan again")) { viewModel.discardPendingAndScanAgain() }
            }
        case .replacementPending:
            infoRow(localized("Connect once with your new phone key before replacing it again."))
        case .discarded:
            infoRow(localized("Pairing attempt was cancelled."))
            PairingPillButton(title: PairingCopy.scanAgain(locale: effectiveLocale)) { viewModel.penScanAgain() }
        case .superseded:
            EmptyView()
        }
    }

    @ViewBuilder
    private var notice: some View {
        if let notice = viewModel.networkNotice {
            Text(notice).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
        }
    }

    @ViewBuilder
    private func codeContent(_ code: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            codeBlock(code, font: .largeTitle)
            Text(PairingCopy.codeConfirmHint(machine: viewModel.confirmedMachine))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        notice
        VStack(alignment: .leading, spacing: 8) {
            let inputFill = RNWorkspaceSurfaces.isDark(palette) ? palette.card.color : palette.groupedCard.color
            TextField(
                localized("Enter 6-digit code to verify"),
                text: Binding(get: { viewModel.codeVerificationInput }, set: { viewModel.setCodeVerification($0) })
            )
            .font(.body.monospacedDigit())
            .foregroundStyle(palette.foreground.color)
            #if os(iOS)
            .keyboardType(.numberPad)
            #endif
            .textContentType(.oneTimeCode)
            .modifier(PairingTypingField { viewModel.setTyping($0, in: .code) })
            .padding(.horizontal, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(inputFill))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .accessibilityLabel(localized("Enter 6-digit code to verify"))
            switch viewModel.codeCheck {
            case .match:
                checkRow(symbol: "checkmark.circle.fill", tint: palette.foreground.color, text: localized("Codes match. Approve on GOAT Desktop."))
            case .mismatch:
                checkRow(symbol: "xmark.circle.fill", tint: palette.danger.color, text: localized("Code does not match. Decline on GOAT Desktop."))
                PairingPillButton(title: GoatL10n.string(.pairingCancel, locale: effectiveLocale)) { viewModel.penCancel() }
            case .incomplete:
                EmptyView()
            }
        }
        if viewModel.codeCheck != .mismatch {
            PairingPillButton(title: GoatL10n.string(.actionCancel, locale: effectiveLocale)) { viewModel.penCancel() }
        }
    }

    private func codeBlock(_ code: String, font: Font) -> some View {
        let formatted = PairingCopy.formatCode(code)
        return VStack(alignment: .leading, spacing: 4) {
            Text(localized("Verification code"))
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
            Text(formatted)
                .font(font.weight(.semibold).monospacedDigit())
                .fontDesign(.monospaced)
                .tracking(4)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .accessibilityLabel(localized("Verification code \(formatted)"))
        }
    }

    @ViewBuilder
    private var pairedContent: some View {
        let status = PairingCopy.identityStatus(viewModel.identityState)
        statusRow(
            symbol: "checkmark.circle.fill",
            tint: palette.foreground.color,
            title: localized("Machine paired"),
            detail: status,
            detailColor: viewModel.identityState == .refused ? palette.danger.color : palette.foregroundMuted.color
        )
        PairingFlowLayout(spacing: 8) {
            if viewModel.showsDone {
                PairingPillButton(title: localized("Done"), tone: .primary) { viewModel.done() }
            }
            if viewModel.identityState == .refused {
                PairingPillButton(title: PairingCopy.scanAgain(locale: effectiveLocale)) { viewModel.penScanAgain() }
            }
        }
    }

    private func progress(_ text: String, emphasized: Bool = false) -> some View {
        HStack(spacing: 12) {
            if !hasFace { ProgressView() }
            Text(text)
                .font(emphasized ? .callout.weight(.medium) : .callout)
                .foregroundStyle(palette.foreground.color)
        }
    }

    private func statusRow(symbol: String, tint: Color, title: String, detail: String?, detailColor: Color? = nil) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: symbol).font(.title3).foregroundStyle(tint)
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.callout.weight(.medium)).foregroundStyle(palette.foreground.color)
                if let detail {
                    Text(detail)
                        .font(.subheadline)
                        .foregroundStyle(detailColor ?? palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func infoRow(_ text: String) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "info.circle").font(.title3).foregroundStyle(palette.iconMuted.color)
            Text(text).font(.subheadline).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func checkRow(symbol: String, tint: Color, text: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: symbol).foregroundStyle(tint)
            Text(text).font(.subheadline).foregroundStyle(tint)
        }
        .accessibilityElement(children: .combine)
    }
}
