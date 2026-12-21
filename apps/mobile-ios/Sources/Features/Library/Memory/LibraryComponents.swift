import SwiftUI

/// Connected machines management inset-grouped section (`cornerRadius: 24`, `groupedCard`, `1px` outer border).
public struct ConnectedMachinesSettingsCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let machines: [MachineSummary]
    public let activeMachineID: String?
    public let onManageHosts: () -> Void
    public let onPairNew: () -> Void

    public init(
        machines: [MachineSummary],
        activeMachineID: String?,
        onManageHosts: @escaping () -> Void,
        onPairNew: @escaping () -> Void
    ) {
        self.machines = machines
        self.activeMachineID = activeMachineID
        self.onManageHosts = onManageHosts
        self.onPairNew = onPairNew
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        RNInsetListSection(title: GoatL10n.string(.libraryConnectedMachines, locale: effectiveLocale)) {
            VStack(alignment: .leading, spacing: 0) {
                if machines.isEmpty {
                    Text(GoatL10n.string(.libraryNoPairedMachines, locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(16)
                } else {
                    ForEach(Array(machines.enumerated()), id: \.element.id) { index, machine in
                        HStack(spacing: 10) {
                            Circle()
                                .fill(statusColor(machine.status))
                                .frame(width: 8, height: 8)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(machine.name)
                                    .font(.system(size: 16, weight: .medium))
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                Text(machine.hostAddress.isEmpty ? machine.transportLabel : machine.hostAddress)
                                    .font(GoatTokens.Typography.mono)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 8)
                            GoatCardRouteBadge(routeKind: machine.routeKind, latencyMillis: machine.latencyMillis)
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 12)
                        .accessibilityElement(children: .combine)
                        .accessibilityLabel("\(machine.name), \(machine.status.rawValue), \(machine.routeKind.rawValue)")

                        if index < machines.count - 1 {
                            Rectangle()
                                .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                                .frame(height: 1)
                                .padding(.leading, 34)
                        }
                    }
                }

                Rectangle()
                    .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                    .frame(height: 1)

                HStack(spacing: 8) {
                    GoatPrimaryButton(GoatL10n.string(.actionPairMachine, locale: effectiveLocale), systemImage: "plus", action: onPairNew)
                    GoatCardActionButton(GoatL10n.string(.librarySwitchManage, locale: effectiveLocale), systemImage: "desktopcomputer", action: onManageHosts)
                    Spacer(minLength: 0)
                }
                .padding(14)
            }
        }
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
}

/// Notification privacy inset-grouped section enforcing `safe_generic` lock-screen default.
public struct NotificationPrivacySettingsCard: View {
    @Environment(\.goatPalette) private var palette
    public let selectedMode: NotificationPrivacyMode
    public let onSelectMode: (NotificationPrivacyMode) -> Void

    public init(
        selectedMode: NotificationPrivacyMode,
        onSelectMode: @escaping (NotificationPrivacyMode) -> Void
    ) {
        self.selectedMode = selectedMode
        self.onSelectMode = onSelectMode
    }

    public var body: some View {
        RNInsetListSection(title: "Lock-screen notification privacy") {
            ForEach(Array(NotificationPrivacyMode.allCases.enumerated()), id: \.element.id) { index, mode in
                GoatFlatChoiceRow(
                    title: mode.displayTitle,
                    subtitle: mode.explanation,
                    isSelected: selectedMode == mode
                ) {
                    onSelectMode(mode)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 6)

                if index < NotificationPrivacyMode.allCases.count - 1 {
                    Rectangle()
                        .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                        .frame(height: 1)
                        .padding(.leading, 16)
                }
            }
        }
    }
}

/// Appearance preference inset-grouped section (`System` / `Light` / `Dark`).
public struct AppearanceSettingsCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let selectedPreference: AppearancePreference
    public let onSelect: (AppearancePreference) -> Void

    public init(
        selectedPreference: AppearancePreference,
        onSelect: @escaping (AppearancePreference) -> Void
    ) {
        self.selectedPreference = selectedPreference
        self.onSelect = onSelect
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        RNInsetListSection(title: GoatL10n.string(.settingsAppearance, locale: effectiveLocale)) {
            ForEach(Array(AppearancePreference.allCases.enumerated()), id: \.element.id) { index, preference in
                let preferenceTitle: String = switch preference {
                case .system: GoatL10n.string(.settingsThemeSystem, locale: effectiveLocale)
                case .light: GoatL10n.string(.settingsThemeLight, locale: effectiveLocale)
                case .dark: GoatL10n.string(.settingsThemeDark, locale: effectiveLocale)
                }
                GoatFlatChoiceRow(
                    title: preferenceTitle,
                    isSelected: selectedPreference == preference
                ) {
                    onSelect(preference)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 4)

                if index < AppearancePreference.allCases.count - 1 {
                    Rectangle()
                        .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                        .frame(height: 1)
                        .padding(.leading, 16)
                }
            }
        }
    }
}

/// Storage inspection and volatile cache clearing inset-grouped section (preserves durable credentials & metadata).
public struct StorageAndCacheCard: View {
    @Environment(\.goatPalette) private var palette
    public let storage: StorageCacheBreakdown
    public let clearState: VolatileCacheClearState
    public let onClearVolatileCache: () -> Void

    public init(
        storage: StorageCacheBreakdown,
        clearState: VolatileCacheClearState,
        onClearVolatileCache: @escaping () -> Void
    ) {
        self.storage = storage
        self.clearState = clearState
        self.onClearVolatileCache = onClearVolatileCache
    }

    public var body: some View {
        RNInsetListSection(
            title: "Storage & volatile cache",
            footer: "Durable metadata preserved: \(storage.durableMetadataCount) records, \(storage.pairedMachineCredentialsCount) paired host credential(s)."
        ) {
            VStack(alignment: .leading, spacing: 0) {
                metricRow("Total volatile", storage.formattedTotalVolatile, boldValue: true)
                insetDivider
                metricRow("Render cache", StorageCacheBreakdown.formatBytes(storage.volatileRenderCacheBytes))
                insetDivider
                metricRow("Media thumbnails", StorageCacheBreakdown.formatBytes(storage.volatileMediaThumbnailBytes))
                insetDivider
                metricRow("Offline thread cache", StorageCacheBreakdown.formatBytes(storage.volatileOfflineThreadsBytes))
                insetDivider

                VStack(alignment: .leading, spacing: 10) {
                    if case .cleared(let preserved) = clearState {
                        Text("Volatile cache cleared. \(preserved) durable metadata record(s) stayed intact.")
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .goatTabularDigits()
                    } else if let lastCleared = storage.lastClearedLabel {
                        Text(lastCleared)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }

                    GoatCardActionButton(
                        clearState == .clearing ? "Clearing…" : "Clear volatile cache",
                        systemImage: "trash",
                        isDestructive: true,
                        isDisabled: clearState == .clearing || storage.totalVolatileBytes == 0,
                        action: onClearVolatileCache
                    )
                }
                .padding(16)
            }
        }
    }

    private var insetDivider: some View {
        Rectangle()
            .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
            .frame(height: 1)
            .padding(.leading, 16)
    }

    private func metricRow(_ label: String, _ value: String, boldValue: Bool = false) -> some View {
        HStack {
            Text(label)
                .font(.system(size: 15, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer()
            Text(value)
                .font(.system(size: 15, weight: boldValue ? .semibold : .regular))
                .foregroundStyle(palette.foreground.color)
                .goatTabularDigits()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }
}

/// Diagnostics & build info inset-grouped section showing version, flavor, Pen channel, route, and cutover state.
public struct DiagnosticsAndBuildCard: View {
    @Environment(\.goatPalette) private var palette
    public let diagnostics: DiagnosticsSnapshot
    public let cutoverState: KeychainCutoverMigrationState
    public let onRetryCutover: () -> Void

    public init(
        diagnostics: DiagnosticsSnapshot,
        cutoverState: KeychainCutoverMigrationState,
        onRetryCutover: @escaping () -> Void
    ) {
        self.diagnostics = diagnostics
        self.cutoverState = cutoverState
        self.onRetryCutover = onRetryCutover
    }

    public var body: some View {
        RNInsetListSection(title: "Diagnostics & build") {
            VStack(alignment: .leading, spacing: 0) {
                infoRow("Channel", diagnostics.penChannelLabel)
                insetDivider
                infoRow("Version", "\(diagnostics.appVersion) (\(diagnostics.buildNumber))")
                insetDivider
                infoRow("Flavor", diagnostics.flavorLabel)
                insetDivider
                infoRow("Bundle ID", diagnostics.bundleIdentifier, mono: true)
                insetDivider
                infoRow("Active route", diagnostics.activeRouteSummary)
                insetDivider
                infoRow("Keychain cutover", cutoverState.statusLabel)
                insetDivider
                infoRow("SQLite quiesce", diagnostics.sqliteSuspensionSummary)

                if cutoverState.needsAttentionBanner {
                    insetDivider
                    GoatCardActionButton("Retry Keychain cutover", systemImage: "arrow.clockwise", action: onRetryCutover)
                        .padding(16)
                }
            }
        }
    }

    private var insetDivider: some View {
        Rectangle()
            .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
            .frame(height: 1)
            .padding(.leading, 16)
    }

    private func infoRow(_ label: String, _ value: String, mono: Bool = false) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Text(label)
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer(minLength: 8)
            Text(value)
                .font(mono ? GoatTokens.Typography.mono : .system(size: 14, weight: .regular))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.trailing)
                .goatTabularDigits()
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
    }
}
