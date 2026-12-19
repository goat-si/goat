import SwiftUI

/// Banner wired to `LegacyExpoSecureStoreMigrator` + `ProtectedDataGate` surfacing
/// Keychain cutover status and explicit Retry when locked/postponed/failed.
public struct KeychainCutoverMigrationBanner: View {
    @Environment(\.goatPalette) private var palette
    public let state: KeychainCutoverMigrationState
    public let onRetry: () -> Void

    public init(state: KeychainCutoverMigrationState, onRetry: @escaping () -> Void) {
        self.state = state
        self.onRetry = onRetry
    }

    public var body: some View {
        switch state {
        case .idle:
            EmptyView()
        case .waitingForDeviceUnlock:
            bannerCard(
                symbol: "lock.fill",
                tint: palette.warning.color,
                title: "Keychain locked for cutover",
                detail: "Unlock your iPhone to finish migrating paired hosts from GOAT 2 React Native.",
                showRetry: true
            )
        case .migrating:
            HStack(spacing: 10) {
                ProgressView().tint(palette.primary.color)
                Text("Checking legacy Keychain items...")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(GoatTokens.Layout.cardPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette)
        case .completed(let report):
            if !report.migratedKeys.isEmpty {
                bannerCard(
                    symbol: "checkmark.shield",
                    tint: palette.icon.color,
                    title: "Keychain cutover complete",
                    detail: report.summaryText,
                    showRetry: false
                )
            }
        case .postponed(let report):
            bannerCard(
                symbol: "clock.badge.exclamationmark",
                tint: palette.warning.color,
                title: "Cutover migration postponed",
                detail: report.summaryText,
                showRetry: true
            )
        case .failed(let message):
            bannerCard(
                symbol: "exclamationmark.triangle",
                tint: palette.danger.color,
                title: "Keychain cutover needs retry",
                detail: message,
                showRetry: true
            )
        }
    }

    private func bannerCard(
        symbol: String,
        tint: Color,
        title: String,
        detail: String,
        showRetry: Bool
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: symbol)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(tint)
                VStack(alignment: .leading, spacing: 3) {
                    Text(title)
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text(detail)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer(minLength: 4)
            }
            if showRetry {
                GoatCardActionButton("Retry migration", systemImage: "arrow.clockwise", action: onRetry)
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }
}

/// Multi-machine host switcher sheet showing route badges (LAN/Tailscale/Pen Relay),
/// live status, reconnect recovery, removal, and Pair New Host CTA.
public struct MachineSwitcherSheetView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette

    public let machines: [MachineSummary]
    public let activeMachineID: String?
    public let onSelect: (MachineSummary) -> Void
    public let onReconnect: (MachineSummary) -> Void
    public let onRemove: (MachineSummary) -> Void
    public let onPairNew: () -> Void

    public init(
        machines: [MachineSummary],
        activeMachineID: String?,
        onSelect: @escaping (MachineSummary) -> Void,
        onReconnect: @escaping (MachineSummary) -> Void,
        onRemove: @escaping (MachineSummary) -> Void,
        onPairNew: @escaping () -> Void
    ) {
        self.machines = machines
        self.activeMachineID = activeMachineID
        self.onSelect = onSelect
        self.onReconnect = onReconnect
        self.onRemove = onRemove
        self.onPairNew = onPairNew
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    if machines.isEmpty {
                        GoatEmptyStateView(
                            symbolName: "desktopcomputer",
                            title: "No paired hosts",
                            subtitle: "Pair a Mac, Linux, or Windows GOAT 2 host over Direct LAN, Tailscale, or Pen Relay.",
                            actionTitle: "Pair a machine",
                            onAction: {
                                dismiss()
                                onPairNew()
                            }
                        )
                    } else {
                        ForEach(machines) { machine in
                            machineRow(machine)
                        }
                        GoatPrimaryButton("Pair new machine", systemImage: "plus", isFullWidth: true) {
                            dismiss()
                            onPairNew()
                        }
                        .padding(.top, 4)
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Hosts")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
            }
        }
    }

    private func machineRow(_ machine: MachineSummary) -> some View {
        let isSelected = machine.id == activeMachineID
        return VStack(alignment: .leading, spacing: 10) {
            Button {
                onSelect(machine)
                dismiss()
            } label: {
                HStack(alignment: .top, spacing: 10) {
                    Circle()
                        .fill(statusColor(machine.status))
                        .frame(width: 9, height: 9)
                        .padding(.top, 6)

                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 6) {
                            Text(machine.name)
                                .font(GoatTokens.Typography.rowTitle)
                                .foregroundStyle(palette.foreground.color)
                            if isSelected {
                                Text("Active")
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.primaryForeground.color)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 2)
                                    .background(palette.primary.color)
                                    .clipShape(Capsule())
                            }
                        }
                        if !machine.hostAddress.isEmpty {
                            Text(machine.hostAddress)
                                .font(GoatTokens.Typography.mono)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                        HStack(spacing: 8) {
                            GoatCardRouteBadge(routeKind: machine.routeKind, latencyMillis: machine.latencyMillis)
                            Text("\(machine.activeThreadCount) active")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .goatTabularDigits()
                        }
                    }
                    Spacer()
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(machineAccessibilityLabel(machine, isSelected: isSelected))
            .accessibilityAddTraits(isSelected ? .isSelected : [])
            .accessibilityAction(named: "Reconnect") {
                onReconnect(machine)
            }
            .accessibilityAction(named: "Remove host") {
                onRemove(machine)
            }

            if machine.status != .online {
                HStack(spacing: 8) {
                    Text(statusNotice(machine.status))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(statusColor(machine.status))
                    Spacer()
                    GoatCardActionButton(
                        machine.status == .authExpired ? "Re-pair" : "Reconnect",
                        systemImage: "arrow.clockwise"
                    ) {
                        if machine.status == .authExpired {
                            dismiss()
                            onPairNew()
                        } else {
                            onReconnect(machine)
                        }
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
        .contextMenu {
            Button("Reconnect", systemImage: "arrow.clockwise") {
                onReconnect(machine)
            }
            Button("Remove host", systemImage: "trash", role: .destructive) {
                onRemove(machine)
            }
        }
    }

    private func machineAccessibilityLabel(_ machine: MachineSummary, isSelected: Bool) -> String {
        var parts = [machine.name]
        if isSelected {
            parts.append("active host")
        }
        if machine.status != .online {
            parts.append(statusNotice(machine.status))
        }
        parts.append(machine.routeKind.rawValue)
        parts.append("\(machine.activeThreadCount) active")
        return parts.joined(separator: ", ")
    }

    private func statusColor(_ status: MachineConnectionStatus) -> Color {
        switch status {
        case .online:
            return palette.statusOnline.color
        case .connecting, .degraded:
            return palette.attention.color
        case .offline, .authExpired:
            return palette.danger.color
        }
    }

    private func statusNotice(_ status: MachineConnectionStatus) -> String {
        switch status {
        case .online:
            return "Connected"
        case .connecting:
            return "Reconnecting..."
        case .degraded:
            return "High latency on relay route"
        case .offline:
            return "Host unreachable"
        case .authExpired:
            return "Session expired"
        }
    }
}
