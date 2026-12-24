import Foundation
import SwiftUI

/// One child/launched thread card rendered inline after an assistant turn reply.
/// Faithful native port of Desktop (`apps/web/src/components/chat/TurnThreadCards.tsx`,
/// `turnThreadTargets.ts`) and RN (`apps/mobile/src/features/threads/TurnThreadCards.tsx`,
/// `packages/shared/src/turnThreadTargets.ts:38-205`).
public struct ThreadFeedTurnThreadCard: Identifiable, Sendable, Equatable, Hashable {
    public enum Via: String, Sendable, Equatable, Hashable, Codable {
        case launch
        case send
    }

    public let threadID: String
    public let title: String?
    public let childKind: ThreadChildKind
    public let via: Via
    public let hostLabel: String?
    public let nodeID: String?
    public let modelLabel: String?
    public let status: ThreadListStatus?
    public let excerpt: String?
    /// True when the source item carried its full result placement (`outputOmitted != true`),
    /// matching `packages/shared/src/turnThreadTargets.ts:35,127`.
    public let placed: Bool
    /// Source tool item ID when `outputOmitted == true` so `get_turn_item` can recover remote placement.
    public let pendingSourceItemID: String?

    /// Unique live scoped thread ID (`env::rawID`) resolved from `WorkspaceViewModel` for `host`-only cards.
    public let resolvedScopedThreadID: String?
    /// What the turn sent there, and the bot it reached. Nil for a thread it only started.
    public let sent: CrossThreadSend?

    public var id: String { "\(nodeID ?? hostLabel ?? ""):\(threadID)" }

    /// Preserves remote machine scoping (`live.id` or `goat2-remote:<nodeId>:<threadId>`) when tapping a card
    /// (parity with RN `turnThreadCards.logic.ts:154-193` and `WorkspaceThreadResolution.swift:230`).
    public var resolvedOpenThreadID: String {
        if let resolvedScopedThreadID, !resolvedScopedThreadID.isEmpty {
            return resolvedScopedThreadID
        }
        if let nodeID, !nodeID.isEmpty,
           !threadID.hasPrefix("goat2-remote:"),
           HostScopedThreadID.parse(threadID) == nil {
            return "goat2-remote:\(nodeID):\(threadID)"
        }
        return threadID
    }

    public init(
        threadID: String,
        title: String? = nil,
        childKind: ThreadChildKind,
        via: Via = .launch,
        hostLabel: String? = nil,
        nodeID: String? = nil,
        modelLabel: String? = nil,
        status: ThreadListStatus? = nil,
        excerpt: String? = nil,
        placed: Bool = true,
        pendingSourceItemID: String? = nil,
        resolvedScopedThreadID: String? = nil,
        sent: CrossThreadSend? = nil
    ) {
        self.threadID = threadID
        self.title = title
        self.childKind = childKind
        self.via = via
        self.hostLabel = hostLabel
        self.nodeID = nodeID
        self.modelLabel = modelLabel
        self.status = status
        self.excerpt = excerpt
        self.placed = placed
        self.pendingSourceItemID = pendingSourceItemID
        self.resolvedScopedThreadID = resolvedScopedThreadID
        self.sent = sent
    }

    public func withPlacement(hostLabel: String?, nodeID: String?) -> ThreadFeedTurnThreadCard {
        ThreadFeedTurnThreadCard(
            threadID: threadID,
            title: title,
            childKind: childKind,
            via: via,
            hostLabel: hostLabel ?? self.hostLabel,
            nodeID: nodeID ?? self.nodeID,
            modelLabel: modelLabel,
            status: status,
            excerpt: excerpt,
            placed: true,
            pendingSourceItemID: nil,
            resolvedScopedThreadID: resolvedScopedThreadID,
            sent: sent
        )
    }

    /// Enriches a static feed card with live `ThreadSummary` title, excerpt, status, canonical kind,
    /// and unique scoped thread ID so `host`-only cards never fall back to ambiguous bare IDs.
    public func enriched(with live: ThreadSummary?) -> ThreadFeedTurnThreadCard {
        guard let live else { return self }
        let liveTitle = live.title.trimmingCharacters(in: .whitespacesAndNewlines)
        // A worker told to stay silent answers with a marker such as NO_REPLY; the card then says what it said before.
        let liveExcerpt = (ThreadRowView.previewLine(live) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let liveKind = ThreadChildKind.classify(live)
        let resolvedKind: ThreadChildKind = (liveKind == .subagent || childKind == .subagent) ? .subagent : childKind
        return ThreadFeedTurnThreadCard(
            threadID: threadID,
            title: liveTitle.isEmpty ? title : liveTitle,
            childKind: resolvedKind,
            via: via,
            hostLabel: hostLabel,
            nodeID: nodeID,
            modelLabel: modelLabel,
            status: live.status,
            excerpt: liveExcerpt.isEmpty ? excerpt : liveExcerpt,
            placed: placed,
            pendingSourceItemID: pendingSourceItemID,
            resolvedScopedThreadID: live.id,
            sent: sent
        )
    }
}

/// Extracts and merges turn thread cards from `thread_created` items and completed GOAT thread/task
/// tool calls (`packages/shared/src/turnThreadTargets.ts:38-205`, `apps/web/src/components/chat/turnThreadTargets.ts:44-169`).
public enum TurnThreadCardsExtractor {
    public static let visibleCardLimit = 3

    /// Deduplicates turn thread cards for a single run, matching `packages/shared/src/turnThreadTargets.ts:132-162`:
    /// `.launch` outranks `.send`, `.subagent` is preserved over generic `.subthread`, and unplaced mentions
    /// never merge into a remote `send` on another machine.
    public static func deduplicateAndMerge(_ cards: [ThreadFeedTurnThreadCard]) -> [ThreadFeedTurnThreadCard] {
        var result: [ThreadFeedTurnThreadCard] = []
        for card in cards {
            if let idx = result.firstIndex(where: { sameTarget($0, card) }) {
                result[idx] = merged(result[idx], card)
            } else {
                result.append(card)
            }
        }
        return result
    }

    /// Two mentions of one thread as one card.
    static func merged(_ existing: ThreadFeedTurnThreadCard, _ card: ThreadFeedTurnThreadCard) -> ThreadFeedTurnThreadCard {
        let placedBy: ThreadFeedTurnThreadCard? = existing.placed ? existing : (card.placed ? card : nil)
        let mergedVia: ThreadFeedTurnThreadCard.Via =
            (existing.via == .launch || card.via == .launch) ? .launch : .send
        let mergedKind: ThreadChildKind =
            (existing.childKind == .subagent || card.childKind == .subagent) ? .subagent : existing.childKind
        let pending = placedBy == nil ? (existing.pendingSourceItemID ?? card.pendingSourceItemID) : nil
        return ThreadFeedTurnThreadCard(
            threadID: existing.threadID,
            title: existing.title ?? card.title,
            childKind: mergedKind,
            via: mergedVia,
            hostLabel: (placedBy ?? existing).hostLabel ?? card.hostLabel,
            nodeID: (placedBy ?? existing).nodeID ?? card.nodeID,
            modelLabel: existing.modelLabel ?? card.modelLabel,
            status: card.status ?? existing.status,
            excerpt: card.excerpt ?? existing.excerpt,
            placed: placedBy != nil,
            pendingSourceItemID: pending,
            sent: CrossThreadSend.merged(existing.sent, card.sent)
        )
    }

    /// Exact port of `packages/shared/src/turnThreadTargets.ts:132-141` `sameThread`.
    private static func sameTarget(_ lhs: ThreadFeedTurnThreadCard, _ rhs: ThreadFeedTurnThreadCard) -> Bool {
        guard lhs.threadID == rhs.threadID else { return false }
        if lhs.placed && rhs.placed {
            return lhs.hostLabel == rhs.hostLabel && lhs.nodeID == rhs.nodeID
        }
        if !lhs.placed && !rhs.placed {
            return true
        }
        let placed = lhs.placed ? lhs : rhs
        return placed.via == .launch || (placed.hostLabel == nil && placed.nodeID == nil)
    }

    /// Collects turn thread cards per run and attaches them to each run's settled terminal assistant reply
    /// (`apps/web/src/components/chat/turnThreadTargets.ts:127-169`, `apps/mobile/src/features/threads/turnThreadCards.logic.ts:30-42`).
    /// Only marks a run in `coveredRunIDs` when its terminal assistant message will actually display
    /// `turnThreadCards` (`!unsettled && !isStreaming`), so live/streaming turns never drop `thread_created`.
    static func cardsByTerminalMessage(
        _ feed: [ThreadFeedGroupedEntry],
        activeRunID: String? = nil
    ) -> (byMessage: [String: [ThreadFeedTurnThreadCard]], coveredRunIDs: Set<String>) {
        var byRun: [String: [ThreadFeedTurnThreadCard]] = [:]
        var terminalByRun: [String: ThreadFeedMessage] = [:]
        var runlessKey: String?
        for entry in feed {
            if let user = entry.userMessage {
                runlessKey = user.runID == nil ? "runless:\(user.id)" : nil
                continue
            }
            guard let runID = ThreadFeedRunFolds.foldRunID(entry, runlessKey: runlessKey) else { continue }
            switch entry {
            case .message(let message):
                if message.item.role != .user {
                    terminalByRun[runID] = message
                }
            case .group(let group):
                for activity in group.activities {
                    if !activity.turnThreadCards.isEmpty {
                        byRun[runID, default: []].append(contentsOf: activity.turnThreadCards)
                    } else if activity.kind == .threadCreated, let childID = activity.notifiedChildThreadID {
                        byRun[runID, default: []].append(ThreadFeedTurnThreadCard(
                            threadID: childID,
                            title: activity.label.isEmpty ? nil : activity.label,
                            childKind: .subthread,
                            via: .launch,
                            modelLabel: activity.detail,
                            placed: false
                        ))
                    }
                }
            case .item:
                continue
            }
        }
        var byMessage: [String: [ThreadFeedTurnThreadCard]] = [:]
        var coveredRunIDs = Set<String>()
        for (runID, rawCards) in byRun {
            guard let terminal = terminalByRun[runID], !rawCards.isEmpty else { continue }
            let unsettled = activeRunID != nil && terminal.runID == activeRunID
            guard !unsettled && !terminal.item.isStreaming else { continue }
            byMessage[terminal.id] = deduplicateAndMerge(rawCards)
            coveredRunIDs.insert(runID)
        }
        return (byMessage, coveredRunIDs)
    }

    /// Resolves a matching live `ThreadSummary` for a card from workspace threads (respecting remote node/host).
    public static func matchLiveThread(
        for card: ThreadFeedTurnThreadCard,
        in threads: [ThreadSummary]
    ) -> ThreadSummary? {
        guard !threads.isEmpty else { return nil }
        let rawTarget = HostScopedThreadID.rawThreadID(from: card.threadID)
        let scopedTarget = card.resolvedOpenThreadID
        if let exact = threads.first(where: { $0.id == scopedTarget || HostScopedThreadID.rawThreadID(from: $0.id) == scopedTarget }) {
            return exact
        }
        let candidates = threads.filter { HostScopedThreadID.rawThreadID(from: $0.id) == rawTarget }
        if candidates.isEmpty { return nil }
        if let nodeID = card.nodeID, !nodeID.isEmpty,
           let byNode = candidates.first(where: { $0.machineID == nodeID }) {
            return byNode
        }
        if let host = card.hostLabel?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !host.isEmpty {
            let byHost = candidates.filter { $0.machineName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == host }
            if byHost.count == 1 { return byHost[0] }
        }
        if candidates.count == 1 { return candidates[0] }
        // One machine listed directly and through a relay is still one thread; two machines leave it open.
        let machines = Set(candidates.map { $0.machineName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
        guard machines.count == 1, machines.first?.isEmpty == false else { return nil }
        return candidates.max { ($0.updatedAt ?? .distantPast, $1.id) < ($1.updatedAt ?? .distantPast, $0.id) }
    }
}

/// Inline stack of child/launched thread cards rendered beneath an assistant reply
/// (`apps/mobile/src/features/threads/TurnThreadCards.tsx:86-119`, `VISIBLE_CARDS = 3`).
public struct TurnThreadCardsStackView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let cards: [ThreadFeedTurnThreadCard]
    public let onOpenThread: ((String) -> Void)?
    public let context: TurnThreadCardsContext?
    public let resolveLiveThread: ((ThreadFeedTurnThreadCard) -> ThreadSummary?)?
    public let resolveKeptOutput: (@Sendable (String) async -> String?)?
    public let bots: TurnThreadCardBots
    @State private var showAll = false

    public init(
        cards: [ThreadFeedTurnThreadCard],
        onOpenThread: ((String) -> Void)?,
        context: TurnThreadCardsContext? = nil,
        resolveLiveThread: ((ThreadFeedTurnThreadCard) -> ThreadSummary?)? = nil,
        resolveKeptOutput: (@Sendable (String) async -> String?)? = nil,
        bots: TurnThreadCardBots = TurnThreadCardBots()
    ) {
        self.cards = cards
        self.onOpenThread = onOpenThread
        self.context = context
        self.resolveLiveThread = resolveLiveThread
        self.resolveKeptOutput = resolveKeptOutput
        self.bots = bots
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        let shown = showAll ? cards : Array(cards.prefix(TurnThreadCardsExtractor.visibleCardLimit))
        let hidden = max(0, cards.count - shown.count)
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        VStack(alignment: .leading, spacing: 6) {
            ForEach(shown) { card in
                TurnThreadCardView(
                    card: card,
                    onOpenThread: onOpenThread,
                    context: context,
                    resolveLiveThread: resolveLiveThread,
                    resolveKeptOutput: resolveKeptOutput,
                    bots: bots
                )
            }
            if hidden > 0 {
                Button {
                    showAll = true
                } label: {
                    Text(isKo ? "\(hidden)개 더 보기" : "+\(hidden) more")
                        .font(GoatL10n.font(size: 12, weight: .medium, locale: effectiveLocale))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.top, 8)
    }
}
