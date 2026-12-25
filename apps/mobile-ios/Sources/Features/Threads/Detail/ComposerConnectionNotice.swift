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

    /// What the strip of a live thread says. `isAway`: the hub answered that the computer is not reachable, or it did not come back
    /// for a while. `isExplained`: a notice about another computer taking over is on screen already.
    static func status(
        link: ThreadLinkState, isPhoneOffline: Bool, isAway: Bool, isExplained: Bool = false, savedAt: Date?, now: Date, copy: ThreadOpenCopy
    ) -> MobileLinkStatus? {
        let age = savedAt.map { copy.saved(age: copy.age(from: $0, to: now)) }
        let kept = [copy.savedKept, age].compactMap { $0 }.joined(separator: "\n")
        let status: MobileLinkStatus? = switch link {
        case .quiet, .syncing: nil
        case .slow: .init(kind: .slow, title: copy.slow, detail: copy.showingSaved, action: copy.tryNow, actionLabel: copy.tryNowLabel)
        case .stale: .init(
            kind: .stale, title: copy.couldNotUpdate, detail: age ?? copy.showingSaved, action: copy.retry, actionLabel: copy.retryLabel
        )
        case .offline where isPhoneOffline: MobileLinkRules.phoneOffline(copy, detail: kept)
        case .offline: isAway ? MobileLinkRules.unreachable(copy, detail: kept) : MobileLinkRules.reconnecting(copy, detail: age, isAsked: false)
        case .reconnecting: MobileLinkRules.reconnecting(copy, isAsked: true)
        case .signInRequired: .init(kind: .signInRequired, title: copy.signInNeeded)
        }
        // It says nothing about a phone without a network, a sign-in, or the computer that answers now.
        if isExplained, [.reconnecting, .unreachable].contains(status?.kind) { return nil }
        return status
    }

    /// The row of a client that names its own connection, such as the demo.
    var status: MobileLinkStatus {
        MobileLinkStatus(
            kind: needsSignIn ? .signInRequired : showsSpinner ? .reconnecting : symbolName != nil ? .phoneOffline : .stale, title: rowText
        )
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
    @Environment(\.linkOutageExplained) private var isExplained
    @State private var isPhoneOffline = false
    @State private var isLongGone = false
    let connection: ComposerConnectionState
    let liveReconnectStartedAt: Date?

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        if let thread, thread.opening.client != nil {
            // The delays ran before the state changed, so the row follows it at once.
            VStack(spacing: 0) {
                if thread.openPresentation(locale: effectiveLocale).row != nil {
                    TimelineView(.everyMinute) { context in
                        if let status = status(of: thread, now: max(context.date, Date())) {
                            MobileLinkStatusStrip(status: status, onAction: retry(thread))
                        }
                    }
                    .transition(.opacity)
                }
            }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.15), value: thread.linkState)
            .task(id: thread.linkState == .offline) { await followOutage(thread) }
        } else if let start = liveReconnectStartedAt, Date().timeIntervalSince(start) < ComposerConnectionNotice.reconnectGraceSeconds {
            // Inside the grace, tick each second so the notice appears when the 5 s run out.
            TimelineView(.periodic(from: start, by: 1)) { row(now: $0.date) }
        } else {
            TimelineView(.everyMinute) { row(now: $0.date) }
        }
    }

    private func status(of thread: ThreadDetailViewModel, now: Date) -> MobileLinkStatus? {
        ComposerConnectionNotice.status(
            link: thread.linkState, isPhoneOffline: isPhoneOffline, isAway: isLongGone || thread.opening.failure?.kind == .unreachable,
            isExplained: isExplained, savedAt: thread.savedAt, now: now, copy: ThreadOpenCopy(machine: thread.openMachineName, locale: effectiveLocale)
        )
    }

    /// While the connection is lost: whether the phone itself has no network, and whether the computer stayed away.
    private func followOutage(_ thread: ThreadDetailViewModel) async {
        isLongGone = false
        guard thread.linkState == .offline else { return }
        var start = Date()
        while !Task.isCancelled {
            let isOffline = PairingNetworkMonitor.shared.isOffline()
            if isPhoneOffline != isOffline { isPhoneOffline = isOffline }
            // Without a network the phone cannot tell how long the computer is away.
            if isOffline {
                start = Date()
                if isLongGone { isLongGone = false }
            }
            if !isLongGone, Date().timeIntervalSince(start) >= MobileLinkRules.unreachableAfter { isLongGone = true }
            try? await Task.sleep(for: .seconds(1))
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
            MobileLinkStatusStrip(status: notice.status)
        }
    }
}
