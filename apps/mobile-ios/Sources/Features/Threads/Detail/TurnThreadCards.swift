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

    public var id: String { "\(nodeID ?? hostLabel ?? ""):\(threadID)" }

    public init(
        threadID: String,
        title: String? = nil,
        childKind: ThreadChildKind,
        via: Via = .launch,
        hostLabel: String? = nil,
        nodeID: String? = nil,
        modelLabel: String? = nil,
        status: ThreadListStatus? = nil
    ) {
        self.threadID = threadID
        self.title = title
        self.childKind = childKind
        self.via = via
        self.hostLabel = hostLabel
        self.nodeID = nodeID
        self.modelLabel = modelLabel
        self.status = status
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

    private static func resolveToolKind(toolName: String, inputObj: [String: Any]?) -> (ToolKind, [String: Any])? {
        let trimmed = toolName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if trimmed == "goat_call" || trimmed.hasSuffix("_goat_call") || trimmed == "mcp_goat_goat_call" {
            let path = ((inputObj?["path"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let args = (inputObj?["args"] as? [String: Any]) ?? [:]
            guard let kind = mapToolIdentifier(path) else { return nil }
            return (kind, args)
        }
        guard let kind = mapToolIdentifier(trimmed) else { return nil }
        return (kind, inputObj ?? [:])
    }

    private static func mapToolIdentifier(_ raw: String) -> ToolKind? {
        switch raw {
        case "goat_thread_launch", "thread.launch", "thread_launch", "mcp_goat_goat_thread_launch":
            return .launch
        case "create_threads", "thread.create_many":
            return .createMany
        case "goat_ssh_thread_launch", "ssh.thread_launch", "ssh_thread_launch":
            return .sshLaunch
        case "delegate_task", "task.create", "task_create", "goat_task_create", "mcp_goat_goat_task_create":
            return .task
        case "goat_thread_send", "thread.send", "thread_send", "mcp_goat_goat_thread_send":
            return .send
        default:
            return nil
        }
    }

    /// Parses a completed `dynamic_tool` / `tool_call` item into a `ThreadFeedTurnThreadCard` when it
    /// launches, delegates, or messages a thread (`packages/shared/src/turnThreadTargets.ts:76-107`).
    public static func parseDynamicToolCard(
        toolName: String,
        inputObj: [String: Any]?,
        outputRaw: Any?,
        outputMeta: [String: Any]?
    ) -> ThreadFeedTurnThreadCard? {
        parseDynamicToolCards(
            toolName: toolName,
            inputObj: inputObj,
            outputRaw: outputRaw,
            outputMeta: outputMeta
        ).first
    }

    public static func parseDynamicToolCards(
        toolName: String,
        inputObj: [String: Any]?,
        outputRaw: Any?,
        outputMeta: [String: Any]?
    ) -> [ThreadFeedTurnThreadCard] {
        guard let (kind, args) = resolveToolKind(toolName: toolName, inputObj: inputObj) else {
            return []
        }
        let unwrapped = unwrapResultObject(outputRaw)
        let records: [[String: Any]]
        if let dict = unwrapped as? [String: Any] {
            if let arr = dict["threads"] as? [[String: Any]], !arr.isEmpty {
                records = arr
            } else {
                records = [dict]
            }
        } else if let meta = outputMeta {
            records = [meta]
        } else {
            records = []
        }

        let argTitle = nonEmptyString(args["title"])
        let argHost = nonEmptyString(args["host"])
            ?? nonEmptyString((args["target"] as? [String: Any])?["host"])
        let argModel = nonEmptyString(args["model"])
            ?? nonEmptyString((args["modelSelection"] as? [String: Any])?["model"])
            ?? nonEmptyString((args["target"] as? [String: Any])?["model"])

        var cards: [ThreadFeedTurnThreadCard] = []
        for record in records {
            let threadObj = record["thread"] as? [String: Any]
            let threadID = nonEmptyString(record["threadId"])
                ?? nonEmptyString(threadObj?["threadId"])
                ?? nonEmptyString(record["id"])
                ?? nonEmptyString(outputMeta?["threadId"])
            guard let threadID else { continue }
            let nodeID = nonEmptyString(record["peerNodeId"])
                ?? nonEmptyString((record["targetMachine"] as? [String: Any])?["nodeId"])
            let host = nonEmptyString(record["host"])
                ?? nonEmptyString((record["targetMachine"] as? [String: Any])?["name"])
                ?? ((kind == .send || nodeID != nil) ? argHost : argHost)
            let title: String? = (kind == .send || records.count > 1)
                ? nonEmptyString(record["title"]) ?? nonEmptyString(threadObj?["title"])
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
                status: nil
            ))
        }
        return cards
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
        return ThreadFeedTurnThreadCard(
            threadID: targetThreadID,
            title: title,
            childKind: kind,
            via: .launch,
            hostLabel: hostName,
            nodeID: nodeID,
            modelLabel: targetModel,
            status: nil
        )
    }

    /// Deduplicates turn thread cards for a single run, matching `packages/shared/src/turnThreadTargets.ts:132-162`:
    /// `.launch` outranks `.send`, `.subagent` is preserved over generic `.subthread`, and richer metadata merges cleanly.
    public static func deduplicateAndMerge(_ cards: [ThreadFeedTurnThreadCard]) -> [ThreadFeedTurnThreadCard] {
        var result: [ThreadFeedTurnThreadCard] = []
        for card in cards {
            if let idx = result.firstIndex(where: { sameTarget($0, card) }) {
                let existing = result[idx]
                let mergedVia: ThreadFeedTurnThreadCard.Via =
                    (existing.via == .launch || card.via == .launch) ? .launch : .send
                let mergedKind: ThreadChildKind =
                    (existing.childKind == .subagent || card.childKind == .subagent) ? .subagent : existing.childKind
                result[idx] = ThreadFeedTurnThreadCard(
                    threadID: existing.threadID,
                    title: existing.title ?? card.title,
                    childKind: mergedKind,
                    via: mergedVia,
                    hostLabel: existing.hostLabel ?? card.hostLabel,
                    nodeID: existing.nodeID ?? card.nodeID,
                    modelLabel: existing.modelLabel ?? card.modelLabel,
                    status: card.status ?? existing.status
                )
            } else {
                result.append(card)
            }
        }
        return result
    }

    private static func sameTarget(_ lhs: ThreadFeedTurnThreadCard, _ rhs: ThreadFeedTurnThreadCard) -> Bool {
        guard lhs.threadID == rhs.threadID else { return false }
        let lPlaced = lhs.hostLabel != nil || lhs.nodeID != nil
        let rPlaced = rhs.hostLabel != nil || rhs.nodeID != nil
        if lPlaced && rPlaced {
            return lhs.hostLabel == rhs.hostLabel && lhs.nodeID == rhs.nodeID
        }
        return true
    }

    /// Collects turn thread cards per run and attaches them to each run's terminal assistant reply
    /// (`apps/web/src/components/chat/turnThreadTargets.ts:127-169`, `apps/mobile/src/features/threads/turnThreadCards.logic.ts:30-42`).
    static func cardsByTerminalMessage(_ feed: [ThreadFeedGroupedEntry]) -> [String: [ThreadFeedTurnThreadCard]] {
        var byRun: [String: [ThreadFeedTurnThreadCard]] = [:]
        var terminalByRun: [String: String] = [:]
        var runlessKey: String?
        for entry in feed {
            if let user = entry.userMessage {
                runlessKey = user.runID == nil ? "runless:\(user.id)" : nil
                continue
            }
            guard let runID = ThreadFeedRunFolds.foldRunID(entry, runlessKey: runlessKey) else { continue }
            switch entry {
            case .message(let message):
                terminalByRun[runID] = message.id
            case .group(let group):
                for activity in group.activities {
                    if let card = activity.turnThreadCard {
                        byRun[runID, default: []].append(card)
                    } else if activity.kind == .threadCreated, let childID = activity.notifiedChildThreadID {
                        byRun[runID, default: []].append(ThreadFeedTurnThreadCard(
                            threadID: childID,
                            title: activity.label.isEmpty ? nil : activity.label,
                            childKind: .subthread,
                            via: .launch,
                            modelLabel: activity.detail
                        ))
                    }
                }
            case .item:
                continue
            }
        }
        var result: [String: [ThreadFeedTurnThreadCard]] = [:]
        for (runID, rawCards) in byRun {
            guard let messageID = terminalByRun[runID], !rawCards.isEmpty else { continue }
            result[messageID] = deduplicateAndMerge(rawCards)
        }
        return result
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
    @State private var showAll = false

    public init(cards: [ThreadFeedTurnThreadCard], onOpenThread: ((String) -> Void)?) {
        self.cards = cards
        self.onOpenThread = onOpenThread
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
                TurnThreadCardView(card: card, onOpenThread: onOpenThread)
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

    public init(card: ThreadFeedTurnThreadCard, onOpenThread: ((String) -> Void)?) {
        self.card = card
        self.onOpenThread = onOpenThread
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var displayTitle: String {
        if let title = card.title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty {
            return title
        }
        return GoatL10n.isKoreanLocale(effectiveLocale)
            ? (card.childKind == .subagent ? "서브에이전트 작업" : "하위 스레드")
            : (card.childKind == .subagent ? "Subagent task" : "Another thread")
    }

    private var subtitleText: String {
        let isKo = GoatL10n.isKoreanLocale(effectiveLocale)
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

    public var body: some View {
        let style = ThreadChildKindBadgeStyle.resolve(for: card.childKind, isDark: colorScheme == .dark)
        let rowContent = HStack(spacing: 10) {
            ZStack {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(style.background.color)
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .strokeBorder(style.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                Image(systemName: card.via == .send ? "paperplane" : card.childKind.systemImage)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(style.foreground.color)
            }
            .frame(width: 32, height: 32)
            .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(displayTitle)
                        .font(GoatL10n.font(size: 14, weight: .medium, locale: effectiveLocale))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    ThreadChildKindBadge(kind: card.childKind)
                }
                HStack(spacing: 6) {
                    Text(subtitleText)
                        .font(GoatL10n.font(size: 12, weight: .regular, locale: effectiveLocale))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                    Spacer(minLength: 0)
                    if let status = card.status, let statusPresentation = ThreadRowStatusPresentation.presentation(for: status) {
                        HStack(spacing: 4) {
                            Circle()
                                .fill(statusPresentation.color(palette))
                                .frame(width: 6, height: 6)
                            Text(statusPresentation.label)
                                .font(GoatL10n.font(size: 12, weight: .medium, locale: effectiveLocale))
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                    if onOpenThread != nil {
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))

        if let onOpenThread {
            Button {
                onOpenThread(card.threadID)
            } label: {
                rowContent
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(card.childKind.localizedLabel(locale: effectiveLocale)): \(displayTitle), \(subtitleText)")
            .accessibilityHint(GoatL10n.isKoreanLocale(effectiveLocale) ? "스레드 열기" : "Opens thread")
        } else {
            rowContent
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(card.childKind.localizedLabel(locale: effectiveLocale)): \(displayTitle), \(subtitleText)")
        }
    }
}
