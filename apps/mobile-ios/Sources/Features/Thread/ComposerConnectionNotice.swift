import SwiftUI

/// Composer connection notice. RN `ComposerConnectionNotice.tsx:46-72`, `useOfflineSnapshotAge.ts:9-48`,
/// `ThreadDetailScreen.tsx:284-310,1910-1915` and `threadDetailTiming.ts:2` (65516bca12).
public struct ComposerConnectionNotice: Sendable, Equatable {
    /// RN `threadDetailTiming.ts:2`: the age stays hidden this long after a live connection starts reconnecting.
    public static let reconnectGraceSeconds: TimeInterval = 5

    public let title: String
    public let detail: String
    public let showsSpinner: Bool
    /// `wifi.slash` when offline, nil while the spinner shows.
    public let symbolName: String?

    public var rowText: String { "\(title) · \(detail)" }
    public var accessibilityLabel: String { "\(title). \(detail)" }

    /// Hidden while connected, when the connection was refused, without a snapshot, or inside the reconnect grace.
    public static func resolve(
        phase: ComposerConnectionPhase,
        machineLabel: String?,
        snapshotCapturedAt: Date?,
        now: Date,
        liveReconnectStartedAt: Date? = nil
    ) -> ComposerConnectionNotice? {
        guard phase != .connected, phase != .refused, let capturedAt = snapshotCapturedAt else { return nil }
        let isReconnecting = phase == .connecting || phase == .reconnecting
        if isReconnecting, let liveStart = liveReconnectStartedAt,
           now.timeIntervalSince(liveStart) < reconnectGraceSeconds {
            return nil
        }
        let machine = machineLabel?.isEmpty == false ? machineLabel! : "This machine"
        return ComposerConnectionNotice(
            title: isReconnecting ? "Reconnecting to \(machine)…" : "\(machine) is offline",
            detail: "Showing \(ageText(from: capturedAt, now: now))",
            showsSpinner: isReconnecting,
            symbolName: isReconnecting ? nil : "wifi.slash"
        )
    }

    /// When a live connection starts reconnecting the age waits out the grace (RN ThreadDetailScreen.tsx:284-304):
    /// the start is the moment the phase left connected, kept while it stays connecting or reconnecting.
    public static func liveReconnectStart(
        previous: ComposerConnectionPhase?,
        next: ComposerConnectionPhase,
        previousStart: Date?,
        now: Date
    ) -> Date? {
        let reconnecting = next == .connecting || next == .reconnecting
        guard reconnecting else { return nil }
        if previous == .connected { return now }
        return (previous == .connecting || previous == .reconnecting) ? previousStart : nil
    }

    /// RN `useOfflineSnapshotAge.ts:9-22`.
    static func ageText(from capturedAt: Date, now: Date) -> String {
        let minutes = Int(max(0, now.timeIntervalSince(capturedAt)) / 60)
        if minutes < 1 { return "last state just now" }
        if minutes < 60 { return "last state \(minutes) min ago" }
        let hours = minutes / 60
        if hours < 48 { return "last state \(hours) h ago" }
        return "last state \(hours / 24) d ago"
    }
}

/// One quiet row above the composer capsule, refreshed once a minute while visible.
struct ComposerConnectionNoticeView: View {
    @Environment(\.goatPalette) private var palette
    let connection: ComposerConnectionState
    let liveReconnectStartedAt: Date?

    var body: some View {
        if let start = liveReconnectStartedAt, Date().timeIntervalSince(start) < ComposerConnectionNotice.reconnectGraceSeconds {
            // Inside the grace, tick each second so the notice appears when the 5 s run out.
            TimelineView(.periodic(from: start, by: 1)) { context in
                row(now: context.date)
            }
        } else {
            TimelineView(.everyMinute) { context in
                row(now: context.date)
            }
        }
    }

    @ViewBuilder
    private func row(now: Date) -> some View {
        if let notice = ComposerConnectionNotice.resolve(
            phase: connection.phase,
            machineLabel: connection.machineLabel,
            snapshotCapturedAt: connection.snapshotCapturedAt,
            now: now,
            liveReconnectStartedAt: liveReconnectStartedAt
        ) {
            HStack(spacing: 6) {
                if notice.showsSpinner {
                    ProgressView().controlSize(.mini)
                } else if let symbol = notice.symbolName {
                    Image(systemName: symbol)
                        .font(.system(size: 12, weight: .semibold))
                }
                Text(notice.rowText)
                    .font(GoatTokens.Typography.caption)
                    .lineLimit(2)
            }
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(.horizontal, 6)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(notice.accessibilityLabel)
        }
    }
}
