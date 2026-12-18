import SwiftUI

/// Runtime, connection, and cutover health overview card.
public struct DiagnosticsRuntimeCardView: View {
    @Environment(\.goatPalette) private var palette
    public let snapshot: DiagnosticsBundleSnapshot

    public init(snapshot: DiagnosticsBundleSnapshot) {
        self.snapshot = snapshot
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Runtime & Connection Health")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(snapshot.connectionHealth.rawValue)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(healthColor)
            }

            HStack {
                GoatRouteBadge(
                    routeKind: snapshot.activeRouteKind,
                    latencyMillis: snapshot.activeLatencyMillis
                )
                Spacer()
                Text("v\(snapshot.runtime.appVersion) (\(snapshot.runtime.buildNumber))")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            Divider().overlay(palette.border.color)

            detailRow("Channel", value: "\(snapshot.runtime.flavorLabel) · \(snapshot.runtime.penChannelLabel)")
            detailRow("Bundle ID", value: snapshot.runtime.bundleIdentifier)
            detailRow("Cutover Gate", value: snapshot.cutoverPhaseLabel)
            detailRow("SQLite Quiesce", value: snapshot.runtime.sqliteSuspensionSummary)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func detailRow(_ label: String, value: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer()
            Text(value)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.trailing)
        }
    }

    private var healthColor: Color {
        switch snapshot.connectionHealth {
        case .healthy:
            return palette.statusOnline.color
        case .degraded:
            return palette.warning.color
        case .critical:
            return palette.danger.color
        }
    }
}

/// Cache breakdown card showing volatile vs durable counts and confirmed clear action.
public struct DiagnosticsCacheHealthCardView: View {
    @Environment(\.goatPalette) private var palette
    public let storage: StorageCacheBreakdown
    public let isBusy: Bool
    public let onRequestClearCache: () -> Void

    public init(
        storage: StorageCacheBreakdown,
        isBusy: Bool,
        onRequestClearCache: @escaping () -> Void
    ) {
        self.storage = storage
        self.isBusy = isBusy
        self.onRequestClearCache = onRequestClearCache
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Volatile Cache & Storage")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(storage.formattedTotalVolatile)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                    .goatTabularDigits()
            }

            metricRow("Render cache", StorageCacheBreakdown.formatBytes(storage.volatileRenderCacheBytes))
            metricRow("Media thumbnails", StorageCacheBreakdown.formatBytes(storage.volatileMediaThumbnailBytes))
            metricRow("Offline threads", StorageCacheBreakdown.formatBytes(storage.volatileOfflineThreadsBytes))

            Divider().overlay(palette.border.color)

            metricRow("Preserved durable metadata", "\(storage.durableMetadataCount) records")
            metricRow("Preserved paired credentials", "\(storage.pairedMachineCredentialsCount) hosts")
            if let lastCleared = storage.lastClearedLabel {
                metricRow("Last cleared", lastCleared)
            }

            GoatSecondaryButton(
                "Clear Volatile Cache",
                systemImage: "trash",
                isDestructive: true,
                isFullWidth: true,
                isDisabled: isBusy || storage.totalVolatileBytes == 0,
                action: onRequestClearCache
            )
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func metricRow(_ title: String, _ value: String) -> some View {
        HStack {
            Text(title)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Spacer()
            Text(value)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .goatTabularDigits()
        }
    }
}

/// Redacted log preview + copy/export bundle actions (guarantees zero raw token leakage).
public struct DiagnosticsExportCardView: View {
    @Environment(\.goatPalette) private var palette
    public let logs: [DiagnosticsLogEntry]
    public let lastExport: RedactedDiagnosticsExport?
    public let isBusy: Bool
    public let onCopyBundle: () -> Void
    public let onExportBundle: () -> Void

    public init(
        logs: [DiagnosticsLogEntry],
        lastExport: RedactedDiagnosticsExport?,
        isBusy: Bool,
        onCopyBundle: @escaping () -> Void,
        onExportBundle: @escaping () -> Void
    ) {
        self.logs = logs
        self.lastExport = lastExport
        self.isBusy = isBusy
        self.onCopyBundle = onCopyBundle
        self.onExportBundle = onExportBundle
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Redacted Diagnostics Bundle")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Image(systemName: "lock.shield")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.statusOnline.color)
            }
            Text("All Bearer tokens, JWTs, cookies, API keys, and private keys are scrubbed before copy or export.")
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            VStack(alignment: .leading, spacing: 6) {
                if logs.isEmpty {
                    Text("No recent diagnostic log entries.")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                } else {
                    ForEach(logs) { entry in
                        Text("[\(entry.timestampLabel)] [\(entry.subsystem)] \(entry.message)")
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foreground.color)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            .padding(10)
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))

            if let lastExport {
                Text("Ready: \(lastExport.filename) (\(lastExport.lineCount) lines)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            HStack(spacing: 8) {
                GoatPrimaryButton(
                    "Copy Redacted",
                    systemImage: "doc.on.doc",
                    isFullWidth: true,
                    isDisabled: isBusy,
                    action: onCopyBundle
                )
                GoatSecondaryButton(
                    "Export Bundle",
                    systemImage: "square.and.arrow.up",
                    isFullWidth: true,
                    isDisabled: isBusy,
                    action: onExportBundle
                )
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }
}
