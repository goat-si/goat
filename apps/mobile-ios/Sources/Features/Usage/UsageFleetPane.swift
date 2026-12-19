import SwiftUI

struct UsageFleetPane: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: UsageViewModel
    var onOpenConnections: () -> Void
    var onStartThread: () -> Void

    var body: some View {
        let machines = viewModel.snapshot.fleetMachines
        let running = machines.reduce(0) { $0 + $1.runningCount }
        let attention = machines.reduce(0) { $0 + $1.needsAttention }
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                UsageTabPicker(viewModel: viewModel)
                if !viewModel.snapshot.peers.isEmpty {
                    ForEach(viewModel.snapshot.peers) { peer in
                        Button {
                            viewModel.selectFleetPeer(peer)
                        } label: {
                            HStack {
                                Text(peer.name.isEmpty ? peer.id : peer.name)
                                    .foregroundStyle(palette.foreground.color)
                                Spacer()
                                Text(peer.online ? "Tokens & cost" : "Offline")
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .buttonStyle(.plain)
                    }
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
                        action: "New thread",
                        onAction: onStartThread
                    )
                } else {
                    HStack {
                        stat("Running", running)
                        stat("Need you", attention)
                        stat("Machines", machines.count)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel("\(running) threads running, \(attention) need you, on \(machines.count) machines")
                    ForEach(machines) { machine in
                        VStack(alignment: .leading, spacing: 4) {
                            Text(machine.name)
                                .foregroundStyle(palette.foreground.color)
                            Text(machine.runningCount > 0 ? "\(machine.runningCount) running" : "Idle")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                            Text(machine.statusLabel)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(GoatTokens.Layout.cardPadding)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                    }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.bottom, 24)
        }
        .refreshable { await viewModel.refresh() }
    }

    private func stat(_ label: String, _ value: Int) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Text("\(value)")
                .foregroundStyle(palette.foreground.color)
                .monospacedDigit()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func empty(title: String, detail: String, action: String, onAction: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
            Button(action, action: onAction)
                .foregroundStyle(palette.foreground.color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 24)
    }
}
