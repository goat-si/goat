import SwiftUI

/// What one computer's `inbox` list leaves out (`InboxUnreadable`, `crates/goat2-contracts/src/subscribe.rs`), plus its
/// open requests that this phone does not list.
public struct InboxFeedGaps: Sendable, Equatable {
    public var environmentID: String
    /// Up to 64 thread ids the host names; `unreadableTotal` counts all of them.
    public var unreadableThreadIDs: [String]
    public var unreadableTotal: Int
    public var unlistedRequests: Int

    public init(environmentID: String, unreadableThreadIDs: [String] = [], unreadableTotal: Int = 0, unlistedRequests: Int = 0) {
        self.environmentID = environmentID
        self.unreadableThreadIDs = unreadableThreadIDs
        self.unreadableTotal = max(unreadableTotal, unreadableThreadIDs.count)
        self.unlistedRequests = unlistedRequests
    }

    public var isEmpty: Bool { unreadableTotal == 0 && unlistedRequests == 0 }
}

/// The last complete `inbox` list of one connection.
struct LiveInboxFeedRecord: Sendable, Equatable {
    var unreadableThreadIDs: [String] = []
    var unreadableTotal = 0
    /// Requests this phone lists for the computer's own threads. The host's `openAsks` leaves out resend and usage limit.
    var listedAsksByThread: [String: Int] = [:]

    init(unreadable: [String: Any]?, metas: [InboxResolutionMeta]) {
        unreadableThreadIDs = (unreadable?["threadIds"] as? [String] ?? []).filter { !$0.isEmpty }
        unreadableTotal = max(unreadable?["total"] as? Int ?? 0, unreadableThreadIDs.count)
        for meta in metas where meta.remoteMachineNodeID == nil && !["resend", "usage_limit"].contains(meta.requestKind) {
            listedAsksByThread[meta.threadID, default: 0] += 1
        }
    }
}

extension LiveGoatCoreClientFrames {
    /// Empty until this connection's first complete list, so cards that arrive earlier never count as unlisted.
    func inboxFeedGaps(environmentID: String) -> InboxFeedGaps {
        guard let feed = threadList.inboxFeed(for: environmentID) else { return InboxFeedGaps(environmentID: environmentID) }
        let unreadable = Set(feed.unreadableThreadIDs)
        let records = lock.withLock { (lifecyclesByTransportAndScoped[environmentID] ?? [:]).values.filter(\.isDirect).map(\.record) }
        let unlisted = records.reduce(0) { sum, card in
            unreadable.contains(card.rawThreadID) ? sum : sum + max(card.openAsks - (feed.listedAsksByThread[card.rawThreadID] ?? 0), 0)
        }
        return InboxFeedGaps(
            environmentID: environmentID, unreadableThreadIDs: feed.unreadableThreadIDs,
            unreadableTotal: feed.unreadableTotal, unlistedRequests: unlisted
        )
    }
}

/// Reads the gaps without starting the live client.
protocol InboxFeedGapsReading: Sendable {
    func inboxFeedGaps(environmentIDs: [String]) -> [InboxFeedGaps]
    /// Asks the computers for their whole list again.
    func reloadInboxFeed(environmentIDs: [String])
}

extension LiveGoatCoreClient: InboxFeedGapsReading {
    func inboxFeedGaps(environmentIDs: [String]) -> [InboxFeedGaps] {
        environmentIDs.map(frames.inboxFeedGaps(environmentID:)).filter { !$0.isEmpty }
    }

    /// One fixed `subId`: the host replaces the feed that has it, so repeated retries never add up.
    func reloadInboxFeed(environmentIDs: [String]) {
        for id in environmentIDs {
            guard let socketID = try? requireAttachedSocket(for: id) else { continue }
            try? bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON([
                "type": "subscribe_inbox", "subId": "decisions-retry", "acceptParts": true,
            ]))
        }
    }
}

extension CutoverGatedGoatCoreClient: InboxFeedGapsReading {
    func inboxFeedGaps(environmentIDs: [String]) -> [InboxFeedGaps] {
        (readyForwardingTarget as? any InboxFeedGapsReading)?.inboxFeedGaps(environmentIDs: environmentIDs) ?? []
    }

    func reloadInboxFeed(environmentIDs: [String]) {
        (readyForwardingTarget as? any InboxFeedGapsReading)?.reloadInboxFeed(environmentIDs: environmentIDs)
    }
}

extension DeferredLiveGoatCoreClient: InboxFeedGapsReading {
    func inboxFeedGaps(environmentIDs: [String]) -> [InboxFeedGaps] {
        (resolvedClientIfReady() as? any InboxFeedGapsReading)?.inboxFeedGaps(environmentIDs: environmentIDs) ?? []
    }

    func reloadInboxFeed(environmentIDs: [String]) {
        (resolvedClientIfReady() as? any InboxFeedGapsReading)?.reloadInboxFeed(environmentIDs: environmentIDs)
    }
}

struct InboxUnreadableThread: Identifiable, Equatable {
    let machineID: String
    let threadID: String
    let title: String
    let machineName: String
    var id: String { "\(machineID)::\(threadID)" }
}

/// What Decisions says about the gaps of the connected computers.
struct InboxFeedGapsSummary: Equatable {
    static let maxNamedThreads = 5
    var threads: [InboxUnreadableThread] = []
    var moreUnreadable = 0
    var unlisted = 0
    var isEmpty: Bool { threads.isEmpty && moreUnreadable == 0 && unlisted == 0 }

    init() {}

    init(gaps: [InboxFeedGaps], machines: [MachineSummary], threads summaries: [ThreadSummary]) {
        var named: [InboxUnreadableThread] = []
        for gap in gaps {
            guard let machine = machines.first(where: { $0.id == gap.environmentID }), !inboxMachineIsOffline(machine.status) else { continue }
            for threadID in gap.unreadableThreadIDs {
                let scoped = HostScopedThreadID.format(environmentID: gap.environmentID, threadID: threadID)
                named.append(InboxUnreadableThread(
                    machineID: gap.environmentID, threadID: scoped,
                    title: summaries.first { $0.id == scoped }.map { GoatThreadTitle.display($0.title) } ?? GoatThreadTitle.untitled, machineName: machine.name
                ))
            }
            moreUnreadable += gap.unreadableTotal - gap.unreadableThreadIDs.count
            unlisted += gap.unlistedRequests
        }
        threads = Array(named.prefix(Self.maxNamedThreads))
        moreUnreadable += named.count - threads.count
    }

    func moreLine(locale: Locale) -> String? {
        guard moreUnreadable > 0 else { return nil }
        return SettingsL10n.pair(
            en: moreUnreadable == 1 ? "1 more thread could not be read." : "\(moreUnreadable) more threads could not be read.",
            ko: "읽지 못한 스레드가 \(moreUnreadable)개 더 있습니다.", locale: locale
        )
    }

    /// RN `unlistedApprovalsNotice` (packages/client-runtime/src/state/decisionInbox.ts:143-147).
    func unlistedLine(locale: Locale) -> String? {
        guard unlisted > 0 else { return nil }
        return SettingsL10n.pair(
            en: unlisted == 1
                ? "1 request is not listed here. It is in its thread, which the thread list shows as waiting for you."
                : "\(unlisted) requests are not listed here. Each is in its thread, which the thread list shows as waiting for you.",
            ko: unlisted == 1
                ? "여기에 표시되지 않은 요청이 1개 있습니다. 이 요청은 해당 스레드에 있으며, 스레드 목록에 응답 대기로 표시됩니다."
                : "여기에 표시되지 않은 요청이 \(unlisted)개 있습니다. 각 요청은 해당 스레드에 있으며, 스레드 목록에 응답 대기로 표시됩니다.",
            locale: locale
        )
    }
}

/// RN DecisionsRouteScreen.tsx:165-194.
struct InboxFeedGapsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let summary: InboxFeedGapsSummary
    let onOpenThread: (InboxUnreadableThread) -> Void
    let onRetry: () -> Void

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 12) {
            if !summary.threads.isEmpty || summary.moreUnreadable > 0 {
                Text(SettingsL10n.pair(en: "Some decisions could not be loaded.", ko: "일부 결정을 불러오지 못했습니다.", locale: locale))
                    .foregroundStyle(palette.danger.color)
                ForEach(summary.threads) { thread in
                    VStack(alignment: .leading, spacing: 8) {
                        line(SettingsL10n.pair(
                            en: "\(thread.title) on \(thread.machineName) could not be read.",
                            ko: "\(thread.machineName)의 \(thread.title) 스레드를 읽지 못했습니다.", locale: locale
                        ))
                        GoatCardActionButton(SettingsL10n.pair(en: "Go to thread", ko: "스레드로 이동", locale: locale)) { onOpenThread(thread) }
                    }
                }
                if let more = summary.moreLine(locale: locale) { line(more) }
                GoatCardActionButton(GoatL10n.string(.actionRetry, locale: locale), action: onRetry)
            }
            if let unlisted = summary.unlistedLine(locale: locale) { line(unlisted) }
        }
        .font(.system(size: 14))
    }

    private func line(_ text: String) -> some View {
        Text(text).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
    }
}
