import SwiftUI

/// "Paired machines" (RN PairedPenMachinesSection, PairingViewCard.tsx:622-706).
struct PairedMachinesSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PairingViewModel

    var body: some View {
        let machines = viewModel.listedPairedMachines
        if viewModel.pairedMachinesLoading || viewModel.pairedMachinesError != nil || !machines.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Paired machines")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 16)
                if viewModel.pairedMachinesLoading && machines.isEmpty {
                    HStack(spacing: 12) {
                        ProgressView()
                        Text("Loading paired machines…").font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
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
                PairingPillButton(title: viewModel.retryingIdentity ? "Retrying…" : "Retry", isDisabled: viewModel.retryingIdentity) {
                    Task { await viewModel.retryIdentity() }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(minHeight: 56)
    }
}

/// The three checks a failed address pairing walks through (RN PairingDiagnostics.tsx).
struct PairingDiagnosticsView: View {
    @Environment(\.goatPalette) private var palette
    let diagnosis: PairingDiagnosis
    let errorMessage: String
    let onOpenSettings: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            ForEach(Array(diagnosis.steps.enumerated()), id: \.element.id) { index, step in
                if index > 0 {
                    Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth).padding(.leading, 16)
                }
                HStack(alignment: .top, spacing: 12) {
                    Image(systemName: step.state == .passed ? "checkmark.circle.fill" : step.state == .failed ? "xmark.circle.fill" : "circle")
                        .font(.title3)
                        .foregroundStyle(step.state == .failed ? palette.danger.color : palette.iconMuted.color)
                        .accessibilityLabel(step.state == .passed ? "Passed" : step.state == .failed ? "Failed" : "Not checked")
                    VStack(alignment: .leading, spacing: 6) {
                        Text(diagnosis.title(step.id)).font(.callout).foregroundStyle(palette.foreground.color)
                        if step.state == .failed {
                            Text(diagnosis.copy(errorMessage: errorMessage))
                                .font(.subheadline)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .fixedSize(horizontal: false, vertical: true)
                            if diagnosis.suggestsLocalNetworkSettings {
                                PairingPillButton(title: "Open Settings", action: onOpenSettings)
                            }
                        }
                    }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
        }
        .background(RoundedRectangle(cornerRadius: 26, style: .continuous).fill(palette.groupedCard.color))
    }
}

/// Confirm before an OS-camera invite dials (RN IncomingPenLinkCard.tsx:33-54).
struct IncomingPenLinkCard: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: PairingViewModel

    var body: some View {
        if let state = viewModel.incomingLink {
            VStack(alignment: .leading, spacing: 12) {
                Text(state == .invalid ? "Invalid pairing link. Scan the QR code again." : "Pair with this machine?")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(palette.foreground.color)
                    .accessibilityAddTraits(.isHeader)
                if case .ready(let machine) = state {
                    Text("Unverified machine · \(machine)")
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foreground.color)
                        .fixedSize(horizontal: false, vertical: true)
                    Text("Continue only if you expected this invitation. Confirm the code on that machine before you approve.")
                        .font(.system(size: 14))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
                HStack(spacing: 8) {
                    if case .ready = state {
                        PairingPillButton(title: "Continue pairing", tone: .primary, isDisabled: viewModel.actionsDisabled) {
                            viewModel.confirmIncomingLink()
                        }
                    }
                    Button {
                        viewModel.cancelIncomingLink()
                    } label: {
                        Text("Cancel")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 16)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Capsule())
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .accessibilityLabel("Cancel")
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
        }
    }
}
