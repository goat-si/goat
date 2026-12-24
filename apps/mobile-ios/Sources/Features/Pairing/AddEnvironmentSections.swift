import SwiftUI

/// "Paired machines" (RN PairedPenMachinesSection, PairingViewCard.tsx:622-706).
struct PairedMachinesSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PairingViewModel

    var body: some View {
        let machines = viewModel.listedPairedMachines
        if viewModel.pairedMachinesLoading || viewModel.pairedMachinesError != nil || !machines.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text(GoatL10n.sourceText("Paired machines"))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 16)
                if viewModel.pairedMachinesLoading && machines.isEmpty {
                    HStack(spacing: 12) {
                        ProgressView()
                        Text(GoatL10n.sourceText("Loading paired machines…")).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                    }
                    .modifier(PairingCardBackground(padding: 14))
                }
                if !machines.isEmpty {
                    VStack(spacing: 0) {
                        ForEach(Array(machines.enumerated()), id: \.element.id) { index, machine in
                            if index > 0 {
                                Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth).padding(.leading, 16)
                            }
                            row(machine)
                        }
                    }
                    .background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
                }
                if let error = viewModel.pairedMachinesError {
                    Text(error).font(.subheadline).foregroundStyle(palette.danger.color).padding(.horizontal, 16)
                }
            }
        }
    }

    private func row(_ machine: PenPairedMachine) -> some View {
        let needsRetry = !machine.refused && (machine.environmentId == nil || machine.label == nil)
        return HStack(spacing: 12) {
            Image(systemName: "desktopcomputer")
                .foregroundStyle(machine.refused ? palette.danger.color : palette.iconMuted.color)
            VStack(alignment: .leading, spacing: 2) {
                Text(machine.label ?? machine.nodeId)
                    .font(.callout)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Text(PairingCopy.pairedMachineSubtitle(machine))
                    .font(.subheadline)
                    .foregroundStyle(machine.refused ? palette.danger.color : palette.foregroundMuted.color)
            }
            Spacer(minLength: 8)
            if needsRetry {
                PairingPillButton(title: viewModel.retryingIdentity ? GoatL10n.sourceText("Retrying…") : GoatL10n.string(.actionRetry), isDisabled: viewModel.retryingIdentity) {
                    Task { await viewModel.retryIdentity() }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(minHeight: 56)
    }
}

/// Confirm before an OS-camera invite dials (RN IncomingPenLinkCard.tsx:33-54).
struct IncomingPenLinkCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: PairingViewModel

    var body: some View {
        if let state = viewModel.incomingLink {
            VStack(alignment: .leading, spacing: 12) {
                Text(state == .invalid
                    ? PairingCopy.incomingInvalid(viewModel.incomingLinkProblem, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                    : GoatL10n.sourceText("Pair with this machine?"))
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                if case .ready(let machine) = state {
                    Text(GoatL10n.sourceText("Unverified machine · \(machine)"))
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                    Text(GoatL10n.sourceText("Continue only if you expected this invitation. Confirm the code on that machine before you approve."))
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                HStack(spacing: 8) {
                    if case .ready = state {
                        PairingPillButton(title: GoatL10n.sourceText("Continue pairing"), tone: .primary, isDisabled: viewModel.actionsDisabled) {
                            viewModel.confirmIncomingLink()
                        }
                    }
                    Button {
                        viewModel.cancelIncomingLink()
                    } label: {
                        Text(GoatL10n.sourceText("Cancel"))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 16)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Capsule())
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .accessibilityLabel(GoatL10n.sourceText("Cancel"))
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
        }
    }
}
