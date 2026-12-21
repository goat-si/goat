import SwiftUI

struct UsageFleetPane: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: UsageViewModel
    var onOpenConnections: () -> Void
    var onStartThread: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let machines = viewModel.snapshot.fleetMachines
        let running = machines.reduce(0) { $0 + $1.runningCount }
        let attention = machines.reduce(0) { $0 + $1.needsAttention }
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                UsageTabPicker(viewModel: viewModel)
                if !viewModel.snapshot.peers.isEmpty {
                    VStack(spacing: 0) {
                        ForEach(Array(viewModel.snapshot.peers.enumerated()), id: \.element.id) { index, peer in
                            if index > 0 {
                                Divider().overlay(palette.hairlineColor)
                            }
                            Button {
                                viewModel.selectFleetPeer(peer)
                            } label: {
                                HStack {
                                    Text(peer.name.isEmpty ? peer.id : peer.name)
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(palette.foreground.color)
                                    Spacer()
                                    Text(peer.online ? "Tokens & cost" : GoatL10n.string(.commonOffline, locale: effectiveLocale))
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                    Image(systemName: "chevron.right")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(palette.iconMuted.color)
                                }
                                .padding(.horizontal, 16)
                                .padding(.vertical, 12)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
                }
                if machines.isEmpty {
                    empty(
                        title: "No machine connected",
                        detail: "Fleet lists the threads running on the machines this phone is connected to. Check your network, or reconnect in Connections.",
                        action: "Open Connections",
                        onAction: onOpenConnections
                    )
                } else if running == 0 && attention == 0 {
                    empty(
                        title: "Nothing running",
                        detail: machines.count == 1
                            ? "No thread is running on your 1 machine."
                            : "No thread is running on your \(machines.count) machines.",
                        action: GoatL10n.string(.actionNewThread, locale: effectiveLocale),
                        onAction: onStartThread
                    )
                } else {
                    HStack {
                        stat(GoatL10n.string(.botsStatusRunning, locale: effectiveLocale), running)
                        stat(GoatL10n.string(.inboxNeedsYou, locale: effectiveLocale), attention)
                        stat(GoatL10n.string(.machinesTitle, locale: effectiveLocale), machines.count)
                    }
                    .padding(16)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel("\(running) \(GoatL10n.string(.botsStatusRunning, locale: effectiveLocale)), \(attention) \(GoatL10n.string(.inboxNeedsYou, locale: effectiveLocale)), \(machines.count) \(GoatL10n.string(.machinesTitle, locale: effectiveLocale))")

                    let runningLabel = GoatL10n.string(.botsStatusRunning, locale: effectiveLocale)
                    let idleLabel = GoatL10n.string(.botsStatusIdle, locale: effectiveLocale)
                    let needsYouLabel = GoatL10n.string(.inboxNeedsYou, locale: effectiveLocale)
                    let tokensLabel = GoatL10n.string(.usageTokens, locale: effectiveLocale)
                    LazyVStack(spacing: 12) {
                        ForEach(machines) { machine in
                            let ledgerTotals = machineLedgerTotals(for: machine.id)
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text(machine.name)
                                        .font(.headline)
                                        .foregroundStyle(palette.foreground.color)
                                    Spacer(minLength: 8)
                                    if machine.needsAttention > 0 {
                                        Text("\(machine.needsAttention) \(needsYouLabel)")
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.attention.color)
                                            .monospacedDigit()
                                    }
                                }
                                HStack(spacing: 8) {
                                    Text(machine.runningCount > 0 ? "\(machine.runningCount) \(runningLabel)" : idleLabel)
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .monospacedDigit()
                                    Text("·")
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                    Text(machine.statusLabel)
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                if let ledgerTotals, ledgerTotals.totalTokens > 0 || ledgerTotals.costUsd > 0 {
                                    Text("\(UsageFormatting.formatTokens(ledgerTotals.totalTokens)) \(tokensLabel) · \(UsageFormatting.formatUsd(ledgerTotals.costUsd))")
                                        .font(GoatTokens.Typography.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                        .monospacedDigit()
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(16)
                            .background(palette.card.color)
                            .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
                        }
                    }
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .padding(.bottom, 24)
        }
        .background(palette.screen.color)
        .refreshable { await viewModel.refresh() }
    }

    private func machineLedgerTotals(for machineID: String) -> UsageTotals? {
        if let env = viewModel.snapshot.environments.first(where: { $0.id == machineID }), env.hasSavedTotals {
            return env.totals
        }
        if let row = viewModel.snapshot.fleetLedgerMachines.first(where: { $0.id == machineID }),
           row.status == .reporting {
            return row.totals
        }
        if let peerLedger = viewModel.snapshot.peerLedgers[machineID], peerLedger.hasSavedTotals {
            return peerLedger.totals
        }
        return nil
    }

    private func stat(_ label: String, _ value: Int) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Text("\(value)")
                .font(.title3.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .monospacedDigit()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func empty(title: String, detail: String, action: String, onAction: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
            Button(action: onAction) {
                SettingsPrimaryPillLabel(title: action, compact: true)
            }
            .buttonStyle(.plain)
            .padding(.top, 4)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(20)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.pairingCard, style: .continuous))
    }
}
