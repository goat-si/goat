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
        resolvedScopedThreadID: String? = nil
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
            resolvedScopedThreadID: resolvedScopedThreadID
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
            resolvedScopedThreadID: live.id
        )
    }
}

/// Extracts and merges turn thread cards from `thread_created` items and completed GOAT thread/task
/// tool calls (`packages/shared/src/turnThreadTargets.ts:38-205`, `apps/web/src/components/chat/turnThreadTargets.ts:44-169`).
public enum TurnThreadCardsExtractor {
    public static let visibleCardLimit = 3

    private enum ToolKind {
        case launch
        case createMany
        case sshLaunch
        case task
        case send

        var childKind: ThreadChildKind {
            switch self {
            case .task: return .subagent
            case .launch, .createMany, .sshLaunch, .send: return .subthread
            }
        }

        var via: ThreadFeedTurnThreadCard.Via {
            self == .send ? .send : .launch
        }
    }

    /// Normalizes MCP-namespaced tool identifiers (`goat.goat_call`, `mcp__goat__delegate_task`,
    /// `mcp_goat_goat_call`, `goat:thread.launch`, etc.), matching
    /// `packages/shared/src/goatMcpToolPresentationBase.ts:893-931,983-988`.
    private static func normalizeToolLeaf(_ raw: String) -> String {
        let lower = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !lower.isEmpty else { return "" }
        // Strip MCP server prefixes: `mcp__goat__foo`, `mcp_goat_foo`, `goat.foo`, `goat:foo`, `goat/foo`.
        var s = lower
        if let doubleUnderscoreRange = s.range(of: "__", options: .backwards) {
            s = String(s[doubleUnderscoreRange.upperBound...])
        } else if s.hasPrefix("mcp_goat_") {
            s = String(s.dropFirst("mcp_goat_".count))
        } else if let sep = s.lastIndex(where: { $0 == ":" || $0 == "/" }) {
            s = String(s[s.index(after: sep)...])
        }
        if s.hasPrefix("goat.") {
            s = String(s.dropFirst("goat.".count))
        }
        return s
    }

    private static func parseObjectOrJSON(_ raw: Any?) -> [String: Any]? {
        if let dict = raw as? [String: Any] { return dict }
        if let str = raw as? String,
           let data = str.data(using: .utf8),
           let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            return parsed
        }
        return nil
    }

    private static func resolveToolKind(toolName: String, inputObj: [String: Any]?) -> (ToolKind, [String: Any])? {
        let leaf = normalizeToolLeaf(toolName)
        if leaf == "goat_call" || leaf == "call" {
            let path = nonEmptyString(inputObj?["path"])
                ?? nonEmptyString(inputObj?["name"])
                ?? nonEmptyString(inputObj?["tool"])
                ?? ""
            let args = parseObjectOrJSON(inputObj?["args"])
                ?? parseObjectOrJSON(inputObj?["arguments"])
                ?? [:]
            guard let kind = mapToolIdentifier(normalizeToolLeaf(path)) ?? mapToolIdentifier(path.lowercased()) else {
                return nil
            }
            return (kind, args)
        }
        guard let kind = mapToolIdentifier(leaf) ?? mapToolIdentifier(toolName.lowercased()) else {
            return nil
        }
        return (kind, inputObj ?? [:])
    }

    private static func mapToolIdentifier(_ raw: String) -> ToolKind? {
        switch raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "goat_thread_launch", "thread.launch", "thread_launch":
            return .launch
        case "create_threads", "goat_create_threads", "thread.create_many":
            return .createMany
        case "goat_ssh_thread_launch", "ssh.thread_launch", "ssh_thread_launch":
            return .sshLaunch
        case "delegate_task", "goat_delegate_task", "task.create", "task_create", "goat_task_create":
            return .task
        case "goat_thread_send", "thread.send", "thread_send":
            return .send
        default:
            return nil
        }
    }

    /// Parses a completed `dynamic_tool` / `tool_call` item into its first `ThreadFeedTurnThreadCard`.
    public static func parseDynamicToolCard(
        toolName: String,
        inputObj: [String: Any]?,
        outputRaw: Any?,
        outputMeta: [String: Any]?,
        sourceItemID: String? = nil,
        outputOmitted: Bool = false
    ) -> ThreadFeedTurnThreadCard? {
        parseDynamicToolCards(
            toolName: toolName,
            inputObj: inputObj,
            outputRaw: outputRaw,
            outputMeta: outputMeta,
            sourceItemID: sourceItemID,
            outputOmitted: outputOmitted
        ).first
    }

    /// Parses all thread targets produced by a completed GOAT thread/task call (`create_threads`
    /// returns multiple cards; `outputOmitted` retains `pendingSourceItemID` for `get_turn_item` recovery).
    public static func parseDynamicToolCards(
        toolName: String,
        inputObj: [String: Any]?,
        outputRaw: Any?,
        outputMeta: [String: Any]?,
        sourceItemID: String? = nil,
        outputOmitted: Bool = false
    ) -> [ThreadFeedTurnThreadCard] {
        guard let (kind, args) = resolveToolKind(toolName: toolName, inputObj: inputObj) else {
            return []
        }
        let records = extractResultRecords(outputRaw: outputRaw, outputMeta: outputMeta)
        guard !records.isEmpty else { return [] }

        let argTitle = nonEmptyString(args["title"])
        let argHost = nonEmptyString(args["host"])
            ?? nonEmptyString((args["target"] as? [String: Any])?["host"])
        let argModel = nonEmptyString(args["model"])
            ?? nonEmptyString((args["modelSelection"] as? [String: Any])?["model"])
            ?? nonEmptyString((args["target"] as? [String: Any])?["model"])

        let placed = !outputOmitted && (outputRaw != nil)
        let pendingID = placed ? nil : sourceItemID

        var cards: [ThreadFeedTurnThreadCard] = []
        for record in records {
            let threadObj = record["thread"] as? [String: Any]
            let threadID = nonEmptyString(record["threadId"])
                ?? nonEmptyString(threadObj?["threadId"])
                ?? nonEmptyString(record["id"])
            guard let threadID else { continue }
            let nodeID = nonEmptyString(record["peerNodeId"])
                ?? nonEmptyString((record["targetMachine"] as? [String: Any])?["nodeId"])
            // Parity with `packages/shared/src/turnThreadTargets.ts:24,99`: a local launch's result
            // names this machine with `peerNodeId == nil`, so only remote launches (`nodeID != nil`)
            // or `thread.send` attach a `hostLabel`.
            let host: String? = (kind == .send || nodeID != nil)
                ? (nonEmptyString(record["host"])
                    ?? nonEmptyString((record["targetMachine"] as? [String: Any])?["name"])
                    ?? argHost)
                : nil
            let title: String? = (kind == .send || records.count > 1)
                ? (nonEmptyString(record["title"]) ?? nonEmptyString(threadObj?["title"]))
                : (argTitle ?? nonEmptyString(record["title"]) ?? nonEmptyString(threadObj?["title"]))
            let model = nonEmptyString(record["model"]) ?? argModel
            cards.append(ThreadFeedTurnThreadCard(
                threadID: threadID,
                title: title,
                childKind: kind.childKind,
                via: kind.via,
                hostLabel: host,
                nodeID: nodeID,
                modelLabel: model,
                status: nil,
                excerpt: nil,
                placed: placed,
                pendingSourceItemID: pendingID
            ))
        }
        return cards
    }

    /// Parses kept `get_turn_item` output to recover `(hostLabel, nodeID)` for an unplaced card
    /// (`packages/shared/src/turnThreadTargets.ts:99,216-225` `keptResultPlace`).
    public static func keptResultPlace(
        threadID: String,
        keptOutputRaw: String,
        via: ThreadFeedTurnThreadCard.Via = .launch
    ) -> (hostLabel: String?, nodeID: String?)? {
        let records = extractResultRecords(outputRaw: keptOutputRaw, outputMeta: nil)
        for record in records {
            let threadObj = record["thread"] as? [String: Any]
            let candidateID = nonEmptyString(record["threadId"])
                ?? nonEmptyString(threadObj?["threadId"])
                ?? nonEmptyString(record["id"])
            guard candidateID == threadID else { continue }
            let nodeID = nonEmptyString(record["peerNodeId"])
                ?? nonEmptyString((record["targetMachine"] as? [String: Any])?["nodeId"])
            let host = (via == .send || nodeID != nil)
                ? (nonEmptyString(record["host"]) ?? nonEmptyString((record["targetMachine"] as? [String: Any])?["name"]))
                : nil
            return (host, nodeID)
        }
        return nil
    }

    private static func extractResultRecords(outputRaw: Any?, outputMeta: [String: Any]?) -> [[String: Any]] {
        if let unwrapped = unwrapResultObject(outputRaw) {
            let extracted = recordsFromContainer(unwrapped)
            if !extracted.isEmpty { return extracted }
        }
        if let meta = outputMeta {
            let extracted = recordsFromContainer(meta)
            if !extracted.isEmpty { return extracted }
        }
        return []
    }

    private static func recordsFromContainer(_ container: Any) -> [[String: Any]] {
        guard let dict = container as? [String: Any] else { return [] }
        if let arr = dict["threads"] as? [[String: Any]], !arr.isEmpty {
            return arr
        }
        if let ids = dict["threads"] as? [String], !ids.isEmpty {
            return ids.map { ["threadId": $0] }
        }
        if let ids = dict["threadIds"] as? [String], !ids.isEmpty {
            return ids.map { ["threadId": $0] }
        }
        let threadObj = dict["thread"] as? [String: Any]
        if nonEmptyString(dict["threadId"]) != nil
            || nonEmptyString(threadObj?["threadId"]) != nil
            || nonEmptyString(dict["id"]) != nil {
            return [dict]
        }
        return []
    }

    public static func parseThreadCreatedCard(
        item: [String: Any],
        hostTitle: String
    ) -> ThreadFeedTurnThreadCard? {
        guard let targetThreadID = nonEmptyString(item["targetThreadId"]) else { return nil }
        let targetMachine = item["targetMachine"] as? [String: Any]
        let hostName = nonEmptyString(targetMachine?["name"])
        let nodeID = nonEmptyString(targetMachine?["nodeId"])
        let targetModel = nonEmptyString(item["targetModel"])
        let viaRaw = nonEmptyString(item["via"])?.lowercased()
        let kind: ThreadChildKind = (viaRaw == "delegate_task") ? .subagent : .subthread
        let title = nonEmptyString(hostTitle) ?? nonEmptyString(item["title"])
        let placed = (nodeID != nil || hostName != nil)
        return ThreadFeedTurnThreadCard(
            threadID: targetThreadID,
            title: title,
            childKind: kind,
            via: .launch,
            hostLabel: hostName,
            nodeID: nodeID,
            modelLabel: targetModel,
            status: nil,
            excerpt: nil,
            placed: placed,
            pendingSourceItemID: nil
        )
    }

    /// Deduplicates turn thread cards for a single run, matching `packages/shared/src/turnThreadTargets.ts:132-162`:
    /// `.launch` outranks `.send`, `.subagent` is preserved over generic `.subthread`, and unplaced mentions
    /// never merge into a remote `send` on another machine.
    public static func deduplicateAndMerge(_ cards: [ThreadFeedTurnThreadCard]) -> [ThreadFeedTurnThreadCard] {
        var result: [ThreadFeedTurnThreadCard] = []
        for card in cards {
            if let idx = result.firstIndex(where: { sameTarget($0, card) }) {
                let existing = result[idx]
                let placedBy: ThreadFeedTurnThreadCard? = existing.placed ? existing : (card.placed ? card : nil)
                let mergedVia: ThreadFeedTurnThreadCard.Via =
                    (existing.via == .launch || card.via == .launch) ? .launch : .send
                let mergedKind: ThreadChildKind =
                    (existing.childKind == .subagent || card.childKind == .subagent) ? .subagent : existing.childKind
                let pending = placedBy == nil ? (existing.pendingSourceItemID ?? card.pendingSourceItemID) : nil
                result[idx] = ThreadFeedTurnThreadCard(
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
                    pendingSourceItemID: pending
                )
            } else {
                result.append(card)
            }
        }
        return result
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

    private static func unwrapResultObject(_ raw: Any?, depth: Int = 0) -> Any? {
        guard depth <= 4, let raw else { return nil }
        if let str = raw as? String {
            guard let data = str.data(using: .utf8),
                  let parsed = try? JSONSerialization.jsonObject(with: data) else {
                return nil
            }
            return unwrapResultObject(parsed, depth: depth + 1)
        }
        guard let dict = raw as? [String: Any] else { return raw }
        if let structured = dict["structuredContent"] as? [String: Any] {
            return unwrapResultObject(structured, depth: depth + 1)
        }
        if (dict["status"] as? String) == "ok", let value = dict["value"] {
            return unwrapResultObject(value, depth: depth + 1)
        }
        if let content = dict["content"] as? [[String: Any]], let text = content.first?["text"] {
            return unwrapResultObject(text, depth: depth + 1)
        }
        return dict
    }

    private static func nonEmptyString(_ raw: Any?) -> String? {
        guard let s = (raw as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty else {
            return nil
        }
        return s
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
    @State private var showAll = false

    public init(
        cards: [ThreadFeedTurnThreadCard],
        onOpenThread: ((String) -> Void)?,
        context: TurnThreadCardsContext? = nil,
        resolveLiveThread: ((ThreadFeedTurnThreadCard) -> ThreadSummary?)? = nil,
        resolveKeptOutput: (@Sendable (String) async -> String?)? = nil
    ) {
        self.cards = cards
        self.onOpenThread = onOpenThread
        self.context = context
        self.resolveLiveThread = resolveLiveThread
        self.resolveKeptOutput = resolveKeptOutput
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
                    resolveKeptOutput: resolveKeptOutput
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

/// Single inline card for a launched subthread or delegated subagent task in the chat feed.
public struct TurnThreadCardView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    public let card: ThreadFeedTurnThreadCard
    public let onOpenThread: ((String) -> Void)?
    public let context: TurnThreadCardsContext?
    public let resolveLiveThread: ((ThreadFeedTurnThreadCard) -> ThreadSummary?)?
    public let resolveKeptOutput: (@Sendable (String) async -> String?)?
    @State private var recoveredPlacement: (hostLabel: String?, nodeID: String?)?

    public init(
        card: ThreadFeedTurnThreadCard,
        onOpenThread: ((String) -> Void)?,
        context: TurnThreadCardsContext? = nil,
        resolveLiveThread: ((ThreadFeedTurnThreadCard) -> ThreadSummary?)? = nil,
        resolveKeptOutput: (@Sendable (String) async -> String?)? = nil
    ) {
        self.card = card
        self.onOpenThread = onOpenThread
        self.context = context
        self.resolveLiveThread = resolveLiveThread
        self.resolveKeptOutput = resolveKeptOutput
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var effectiveCard: ThreadFeedTurnThreadCard {
        let placed = recoveredPlacement.map { card.withPlacement(hostLabel: $0.hostLabel, nodeID: $0.nodeID) } ?? card
        return placed.enriched(with: resolveLiveThread?(placed))
    }

    private func displayTitle(for card: ThreadFeedTurnThreadCard) -> String {
        if let title = card.title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty {
            return title
        }
        return GoatL10n.isKoreanLocale(effectiveLocale) ? "다른 스레드" : "Another thread"
    }

    private func subtitleText(for card: ThreadFeedTurnThreadCard) -> String {
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        if let excerpt = card.excerpt, !excerpt.isEmpty {
            if let host = card.hostLabel, !host.isEmpty {
                return "\(host) · \(excerpt)"
            }
            return excerpt
        }
        var parts: [String] = []
        if let host = card.hostLabel, !host.isEmpty {
            parts.append(host)
        }
        if let model = card.modelLabel, !model.isEmpty {
            parts.append(model)
        }
        if parts.isEmpty {
            if card.via == .send {
                parts.append(isKo ? "이 턴에서 메시지 전송" : "Messaged in this turn")
            } else {
                parts.append(isKo ? "이 턴에서 시작됨" : "Started in this turn")
            }
        }
        return parts.joined(separator: " · ")
    }

    /// RN `TurnThreadCards.tsx:38-44` / Web `TurnThreadCards.tsx:21-27` compact status dot & label.
    private func statusBadge(for status: ThreadListStatus, isKo: Bool, isDark: Bool) -> (label: String, dot: Color) {
        switch status {
        case .working:
            return (isKo ? "작업 중" : "Working", GoatHexColor(hex: isDark ? 0x38BDF8 : 0x0284C7).color)
        case .waiting, .approval, .input, .request, .limited:
            return (isKo ? "대기 중" : "Waiting", GoatHexColor(hex: isDark ? 0xFBBF24 : 0xD97706).color)
        case .ready:
            return (isKo ? "완료" : "Done", GoatHexColor(hex: isDark ? 0x34D399 : 0x059669).color)
        case .failed:
            return (isKo ? "실패" : "Failed", GoatHexColor(hex: isDark ? 0xFB7185 : 0xE11D48).color)
        }
    }

    public var body: some View {
        let resolved = effectiveCard
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
        let title = displayTitle(for: resolved)
        let subtitle = subtitleText(for: resolved)
        let statusInfo = resolved.status.map { statusBadge(for: $0, isKo: isKo, isDark: colorScheme == .dark) }
        // RN `TurnThreadCards.tsx:180-207` / Web `TurnThreadCards.tsx:151-170`:
        // Neutral muted icon square + title/subtitle + compact status dot & label (+ subtle chevron).
        let rowContent = HStack(spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(palette.groupedCard.color)
                Image(systemName: resolved.via == .send ? "bubble.left" : "arrow.up.right.circle")
                    .font(.system(size: 15, weight: .regular))
                    .foregroundStyle(palette.iconMuted.color)
            }
            .frame(width: 32, height: 32)
            .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(GoatL10n.font(size: 14, weight: .medium, locale: effectiveLocale))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Text(subtitle)
                    .font(GoatL10n.font(size: 12, weight: .regular, locale: effectiveLocale))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            HStack(spacing: 6) {
                if let statusInfo {
                    HStack(spacing: 5) {
                        Circle()
                            .fill(statusInfo.dot)
                            .frame(width: 6, height: 6)
                        Text(statusInfo.label)
                            .font(GoatL10n.font(size: 12, weight: .regular, locale: effectiveLocale))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                if onOpenThread != nil {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
            .fixedSize(horizontal: true, vertical: false)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .contentShape(RoundedRectangle(cornerRadius: 10, style: .continuous))

        let accessibilitySummary: String = {
            if let statusInfo {
                return isKo ? "\(title) 열기, \(statusInfo.label)" : "Open \(title), \(statusInfo.label)"
            }
            return isKo ? "\(title) 열기" : "Open \(title)"
        }()

        Group {
            if let onOpenThread {
                Button {
                    onOpenThread(resolved.openThreadID(in: context))
                } label: {
                    rowContent
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(accessibilitySummary)
                .accessibilityHint(subtitle)
            } else {
                rowContent
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("\(title). \(subtitle)")
            }
        }
        .task(id: card.pendingSourceItemID) {
            guard !card.placed,
                  recoveredPlacement == nil,
                  let sourceItemID = card.pendingSourceItemID,
                  let resolveKeptOutput,
                  let keptRaw = await resolveKeptOutput(sourceItemID),
                  let found = TurnThreadCardsExtractor.keptResultPlace(
                      threadID: card.threadID,
                      keptOutputRaw: keptRaw,
                      via: card.via
                  ) else {
                return
            }
            recoveredPlacement = found
        }
    }
}
