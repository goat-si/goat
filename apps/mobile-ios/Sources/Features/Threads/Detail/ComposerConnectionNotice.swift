import SwiftUI

/// The row above the composer that names a slow, lost or failed connection and how old the messages are.
public struct ComposerConnectionNotice: Sendable, Equatable {
    /// RN `threadDetailTiming.ts:2`: the row stays hidden this long after a live connection starts reconnecting.
    public static let reconnectGraceSeconds: TimeInterval = 5

    public let rowText: String
    public let showsSpinner: Bool
    public let symbolName: String?
    public let showsRetry: Bool
    public let needsSignIn: Bool

    /// Hidden while connected, when the connection was refused, without a snapshot, or inside the reconnect grace.
    public static func resolve(
        phase: ComposerConnectionPhase,
        machineLabel: String?,
        snapshotCapturedAt: Date?,
        now: Date,
        liveReconnectStartedAt: Date? = nil,
        locale: Locale = GoatL10n.activeLocale
    ) -> ComposerConnectionNotice? {
        guard phase != .connected, phase != .refused, let capturedAt = snapshotCapturedAt else { return nil }
        let isReconnecting = phase == .connecting || phase == .reconnecting
        if isReconnecting, let liveStart = liveReconnectStartedAt, now.timeIntervalSince(liveStart) < reconnectGraceSeconds { return nil }
        return ComposerConnectionNotice(ThreadOpenPresentation(
            content: .cached, link: isReconnecting ? .reconnecting : .offline, machine: machineLabel, savedAt: capturedAt, now: now, locale: locale
        ).row)
    }

    init?(_ row: ThreadOpenPresentation.Row?) {
        guard let row else { return nil }
        rowText = row.text
        showsSpinner = row.showsSpinner
        symbolName = row.symbolName
        showsRetry = row.showsRetry
        needsSignIn = row.needsSignIn
    }

    /// When a live connection starts reconnecting the row waits out the grace (RN ThreadDetailScreen.tsx:284-304):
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
}

/// One quiet row above the composer capsule. Its age is refreshed once a minute while it shows.
struct ComposerConnectionNoticeView: View {
    @Environment(\.locale) private var locale
    @Environment(\.threadOpenModel) private var thread
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let connection: ComposerConnectionState
    let liveReconnectStartedAt: Date?

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        if let thread, thread.opening.client != nil {
            // The delays ran before the state changed, so the row follows it at once.
            Group {
                if thread.openPresentation(locale: effectiveLocale).row != nil {
                    TimelineView(.everyMinute) { context in
                        if let notice = ComposerConnectionNotice(thread.openPresentation(locale: effectiveLocale, now: max(context.date, Date())).row) {
                            ComposerConnectionNoticeRow(notice: notice, retry: retry(thread))
                        }
                    }
                    .transition(.opacity)
                }
            }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.15), value: thread.linkState)
        } else if let start = liveReconnectStartedAt, Date().timeIntervalSince(start) < ComposerConnectionNotice.reconnectGraceSeconds {
            // Inside the grace, tick each second so the notice appears when the 5 s run out.
            TimelineView(.periodic(from: start, by: 1)) { row(now: $0.date) }
        } else {
            TimelineView(.everyMinute) { row(now: $0.date) }
        }
    }

    private func retry(_ thread: ThreadDetailViewModel) -> () -> Void {
        { Task { await thread.refreshFromPull() } }
    }

    @ViewBuilder
    private func row(now: Date) -> some View {
        if let notice = ComposerConnectionNotice.resolve(
            phase: connection.phase,
            machineLabel: connection.machineLabel,
            snapshotCapturedAt: connection.snapshotCapturedAt,
            now: now,
            liveReconnectStartedAt: liveReconnectStartedAt,
            locale: effectiveLocale
        ) {
            ComposerConnectionNoticeRow(notice: notice, retry: nil)
        }
    }
}

struct ComposerConnectionNoticeRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let notice: ComposerConnectionNotice
    let retry: (() -> Void)?

    var body: some View {
        // At accessibility sizes the words take the whole width and Retry gets its own line.
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 8))
        layout {
            HStack(spacing: 6) {
                if notice.showsSpinner {
                    ProgressView().controlSize(.mini)
                } else if let symbol = notice.symbolName {
                    Image(systemName: symbol).goatFont(.caption)
                }
                Text(notice.rowText)
                    .font(GoatTokens.Typography.caption)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .foregroundStyle(notice.needsSignIn ? palette.danger.color : palette.foregroundMuted.color)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(notice.rowText)
            if notice.showsRetry, let retry {
                let copy = ThreadOpenCopy(machine: nil, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                if !dynamicTypeSize.isAccessibilitySize { Spacer(minLength: 0) }
                Button(action: retry) {
                    Text(copy.retry)
                        .font(GoatTokens.Typography.caption.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(copy.retryLabel)
            }
        }
        .padding(.horizontal, 6)
    }
}
