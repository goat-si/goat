import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension GoatBotPageProjection {
    /// A request inside a run names its card, and the card's line can come after the request.
    static func approvalCards(in entries: [[String: Any]]) -> [String: [String: Any]] {
        var cards: [String: [String: Any]] = [:]
        for entry in entries {
            if let item = entry["item"] as? [String: Any], item["type"] as? String == "approval_request", let id = nonEmpty(item["id"]) {
                cards[id] = item
            }
        }
        return cards
    }

    static func sessionClearedRow(_ entry: [String: Any], index: Int, at date: Date) -> GoatBotChatRow {
        let reason = entry["reason"] as? String == "bot_session_reset" ? "bot_session_reset" : "user_clear"
        let seq = LiveGoatCoreClientProjections.uint64Value(entry["seq"]) ?? UInt64(index + 1)
        return GoatBotChatRow(id: "session_cleared:\(reason):\(seq)", kind: .sessionCleared, text: "", createdAt: date)
    }

    static let placeholderReplies: Set<String> = [
        "no_reply", "nothing_to_do", "no response", "no response.", "(no response)", "(응답 없음)", "[silent]",
    ]
    static let humanSourceKinds: Set<String> = ["", "user", "slack", "discord", "telegram", "sidecar"]
    static let sentenceEndCharacters: Set<Character> = [".", "!", "?", "…", "。", "！", "？"]

    struct UserNotifiedEntry {
        let seq: UInt64, runID: String?, kind: String, source: String?, text: String, createdAt: Date
    }

    struct RunWatermarks {
        var inputs: [String] = [], answered: Set<String> = [], results: Set<String> = []
    }

    struct PreparedPage {
        let entries: [[String: Any]], dates: [Date], hasMoreHistory: Bool, oldestSeq: UInt64?, fallbackNow: Date
    }

    static func selectUserNotifiedIndices(
        entries: [(index: Int, entry: UserNotifiedEntry)],
        completedAssistantTextsByRun: [String: [String]],
        activeRunID: String?,
        activeStreamingTexts: [String]
    ) -> Set<Int> {
        guard !entries.isEmpty else { return [] }
        var remainingByRun = completedAssistantTextsByRun.mapValues { $0.map(sanitizeBotReplyText).filter { !$0.isEmpty } }
        var remainingStreaming = activeStreamingTexts.map(sanitizeBotReplyText).filter { !$0.isEmpty }
        var selected: Set<Int> = []
        for pair in entries {
            let entry = pair.entry
            if isPlaceholder(entry.text) { continue }
            let sanitized = sanitizeBotReplyText(entry.text)
            if sanitized.isEmpty || isPlaceholder(sanitized) { continue }
            if let rid = entry.runID, entry.source == "session" {
                if var completed = remainingByRun[rid], !completed.isEmpty,
                   let idx = completed.firstIndex(where: { entry.kind == "result" ? isFinalTextMirror(assistantText: $0, notifiedText: sanitized) : $0 == sanitized }) {
                    completed.remove(at: idx); remainingByRun[rid] = completed; continue
                }
                if rid == activeRunID, let sIdx = remainingStreaming.firstIndex(of: sanitized) {
                    remainingStreaming.remove(at: sIdx); continue
                }
            }
            selected.insert(pair.index)
        }
        return selected
    }

    static func isFinalTextMirror(assistantText: String, notifiedText: String) -> Bool {
        if assistantText == notifiedText { return true }
        guard assistantText.count > notifiedText.count, assistantText.hasSuffix(notifiedText) else { return false }
        let prefix = assistantText[..<assistantText.index(assistantText.endIndex, offsetBy: -notifiedText.count)]
        guard prefix.last?.isWhitespace == true, let endChar = prefix.trimmingCharacters(in: .whitespacesAndNewlines).last else { return false }
        return sentenceEndCharacters.contains(endChar)
    }

    static func isPersonInput(_ entry: [String: Any]) -> Bool {
        let createdBy = ((entry["createdBy"] as? String) ?? "").lowercased()
        if ["agent", "system", "t3code", "automation"].contains(createdBy) || ((entry["creationSource"] as? String) ?? "").lowercased() == "mcp" { return false }
        for key in ["from", "source"] {
            if let dict = entry[key] as? [String: Any], !humanSourceKinds.contains(((dict["kind"] as? String) ?? "").lowercased()) { return false }
            if let raw = entry[key] as? String, !humanSourceKinds.contains(raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) { return false }
        }
        return nonEmpty(entry["senderThreadId"]) == nil
    }

    static func isBotInternalNoticeText(_ text: String) -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty else { return false }
        #if canImport(GoatClientCore)
        if t.hasPrefix("Decision answered:") || t.hasPrefix("Decision expired:") || t.hasPrefix("Decision withdrawn:")
            || GoatClientCore.parsePrWatchWake(text: t) != nil || GoatClientCore.parseBoardWake(text: t) != nil { return true }
        let input = FfiInternalDeliveryInput(
            text: t, messageId: nil, createdBy: nil, senderThreadId: nil, creationSource: nil, scheduledTaskId: nil, hasGuest: false
        )
        return GoatClientCore.isHiddenInBotChat(input: input)
        #else
        return false
        #endif
    }

    static func preparePage(pageJSON: String?) -> PreparedPage {
        let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON)
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let unsorted = (pageObj?["lines"] as? [[String: Any]]) ?? (pageObj?["items"] as? [[String: Any]]) ?? (pageObj?["messages"] as? [[String: Any]]) ?? []
        let sorted = unsorted.enumerated().sorted { lhs, rhs in
            if let l = LiveGoatCoreClientProjections.uint64Value(lhs.element["seq"]),
               let r = LiveGoatCoreClientProjections.uint64Value(rhs.element["seq"]), l != r { return l < r }
            return lhs.offset < rhs.offset
        }.map(\.element)
        let hasMore = (pageObj?["hasMore"] as? Bool) ?? (root?["hasMore"] as? Bool) ?? false
        let oldest = LiveGoatCoreClientProjections.uint64Value(pageObj?["nextBefore"])
            ?? LiveGoatCoreClientProjections.uint64Value(root?["nextBefore"])
            ?? sorted.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.min()
        return prepared(sorted, hasMore: hasMore, oldest: oldest)
    }

    /// The lines this phone holds of a chat, without those of an opened turn far above.
    static func preparePage(window: ThreadParsedPage) -> PreparedPage {
        let lines = window.lines.filter { line in
            guard let start = window.oldestSeq, let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) else { return true }
            return seq >= start
        }
        return prepared(lines, hasMore: window.hasMore, oldest: window.oldestSeq)
    }

    private static func prepared(_ sorted: [[String: Any]], hasMore: Bool, oldest: UInt64?) -> PreparedPage {
        let now = Date()
        var dates: [Date] = []; dates.reserveCapacity(sorted.count); var running = now
        for entry in sorted {
            let (c, u) = LiveGoatCoreClientProjections.parseDates(entry)
            if let d = c ?? u { running = d }
            dates.append(running)
        }
        return PreparedPage(entries: sorted, dates: dates, hasMoreHistory: hasMore, oldestSeq: oldest, fallbackNow: now)
    }

    static func decodeInlineProposal(_ container: [String: Any], allowSelf: Bool) -> GoatBotProposal? {
        guard let obj = (container["botProposal"] as? [String: Any]) ?? (container["proposal"] as? [String: Any]) ?? (allowSelf ? container : nil) else { return nil }
        return GoatBotProposalProjection.parse(obj)
    }

    static func decodeArtifactRef(_ entry: [String: Any], defaultMachineID: String?) -> GoatBotArtifactRef? {
        let obj = (entry["artifact"] as? [String: Any]) ?? entry
        guard let artifactID = nonEmpty(obj["artifactId"]) ?? nonEmpty(obj["id"]) else { return nil }
        let title = nonEmpty(obj["title"]) ?? nonEmpty(obj["name"]) ?? artifactID
        let version = (obj["version"] as? Int) ?? (obj["version"] as? NSNumber)?.intValue
        let machineID = nonEmpty(obj["environmentId"]) ?? nonEmpty(obj["machineId"]) ?? defaultMachineID
        // A machine id is not a name: without a label the viewer shows the machine's name when it opens.
        let label = nonEmpty(obj["machineLabel"]) ?? nonEmpty(obj["environmentLabel"]) ?? ""
        return GoatBotArtifactRef(artifactID: artifactID, title: title, version: version, machineLabel: label, machineID: machineID)
    }

    /// The names of documents sent without a word. A photo's name is an internal one, so it gives no text.
    static func attachmentFallbackText(_ attachments: [ThreadMessageAttachment]) -> String {
        attachments.filter { !isMedia($0) }.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: ", ")
    }

    static func isMedia(_ attachment: ThreadMessageAttachment) -> Bool {
        attachment.kind == .image || attachment.mimeType.hasPrefix("image/") || attachment.mimeType.hasPrefix("video/")
    }

    /// The raw words of an error, whichever line carries them.
    static func failureText(_ entry: [String: Any]) -> String? {
        let raw = nonEmpty(entry["message"]) ?? nonEmpty(entry["error"]) ?? nonEmpty((entry["error"] as? [String: Any])?["message"]) ?? nonEmpty(entry["text"])
        return raw.flatMap { isPlaceholder($0) ? nil : $0 }
    }

    static func isPlaceholder(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        if MobileWireFeedBridge.isNoReplySuppressed(trimmed, bot: true) || placeholderReplies.contains(trimmed.lowercased()) { return true }
        #if canImport(GoatClientCore)
        if GoatClientCore.isSuppressedAssistantMessage(text: trimmed, streaming: false) { return true }
        let sanitized = sanitizeBotReplyText(trimmed)
        if sanitized.isEmpty { return true }
        return sanitized != trimmed && (GoatClientCore.isSuppressedAssistantMessage(text: sanitized, streaming: false) || placeholderReplies.contains(sanitized.lowercased()))
        #else
        return false
        #endif
    }

    /// Whether a message is a bot's note to itself between its work. An engine that names no phase writes answers.
    static func isWorkingNote(_ item: [String: Any]) -> Bool {
        ["commentary", "partial_answer"].contains(((item["phase"] as? String) ?? "").lowercased())
    }

    static func sanitizeBotReplyText(_ text: String) -> String {
        ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(text).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func isSuppressedStreamingBotText(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        #if canImport(GoatClientCore)
        return GoatClientCore.isSuppressedAssistantMessage(text: trimmed, streaming: true) || isPlaceholder(trimmed)
        #else
        return isPlaceholder(trimmed)
        #endif
    }

    static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let t = str.trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? nil : t
    }

    /// The choices of a request, and nothing the request did not name. A code cell is approved one call at a time
    /// (singleCallApprovalOptions, threadProjection.ts).
    static func approvalOptions(_ request: [String: Any], card: [String: Any]?) -> [GoatBotApprovalOption] {
        let item = request["item"] as? [String: Any], approval = request["approval"] as? [String: Any]
        let sources = [approval?["options"], item?["options"], request["approvalOptions"], card?["options"]]
        let named = sources.lazy.compactMap { $0 as? [[String: Any]] }.first { !$0.isEmpty } ?? []
        let isSingleCall = request["codeCellApproval"] is [String: Any]
        let options = named.compactMap { option -> GoatBotApprovalOption? in
            guard let decision = (option["decision"] as? String).flatMap(GoatBotApprovalDecision.init(rawValue:)) else { return nil }
            if isSingleCall, decision == .acceptForSession || decision == .acceptAlways { return nil }
            return GoatBotApprovalOption(
                decision: decision, label: nonEmpty(option["label"]) ?? decision.fallbackLabel, warning: nonEmpty(option["warning"])
            )
        }
        return options.isEmpty && !named.isEmpty ? [GoatBotApprovalOption(decision: .cancel, label: BotL10n.dismiss(GoatL10n.activeLocale))] : options
    }

    /// card is the approval item the request names through itemId, when the page holds it.
    static func parseOpenApproval(
        _ obj: [String: Any], isCheckpoint: Bool, canOperate: Bool, card: [String: Any]? = nil
    ) -> GoatBotApproval? {
        let kind = ((obj["kind"] as? String) ?? "").lowercased()
        if isCheckpoint {
            guard !["question", "decision", "usage_limit"].contains(kind), !GoatBotPersonRequest.isPersonKind(kind) else { return nil }
        }
        else { guard kind == "approval" || kind == "signin" else { return nil } }
        guard let reqID = nonEmpty(obj["requestId"]) ?? nonEmpty(obj["id"]) else { return nil }
        let itemObj = obj["item"] as? [String: Any], approvalObj = obj["approval"] as? [String: Any]
        let rawKind = ((itemObj?["requestKind"] as? String) ?? (approvalObj?["kind"] as? String) ?? (obj["requestKind"] as? String) ?? kind)
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if rawKind == "codex-hooks" || rawKind == "codex_hooks" { return nil }
        let requestKind: GoatBotApprovalRequestKind = switch rawKind {
        case "file", "file-change", "file_change", "edit": .fileChange
        case "read", "file-read", "file_read": .fileRead
        case "mcp-elicitation", "mcp_elicitation": .mcpElicitation
        case "permission": .permission
        default: .command
        }
        let detail = nonEmpty(itemObj?["prompt"]) ?? nonEmpty(approvalObj?["command"]) ?? nonEmpty(approvalObj?["prompt"]) ?? nonEmpty(obj["context"]) ?? nonEmpty(obj["summary"]) ?? nonEmpty(obj["text"])
        let reason = nonEmpty(itemObj?["reason"]) ?? nonEmpty(approvalObj?["reason"]) ?? nonEmpty(obj["reason"])
        let humanApproval = AgentApprovalsCore.projectHumanApprovalCard(wireObject: obj)
            ?? card.flatMap { AgentApprovalsCore.projectHumanApprovalCard(wireObject: $0) }
        // Structured human_approval/1 cards never promote untrusted root summary/title into the bold card heading.
        let title = if humanApproval != nil {
            nonEmpty(obj["threadTitle"]) ?? nonEmpty(card?["threadTitle"]) ?? ""
        } else {
            nonEmpty(obj["summary"]) ?? nonEmpty(obj["title"]) ?? nonEmpty(itemObj?["title"]) ?? nonEmpty(approvalObj?["title"]) ?? ""
        }
        // Access to one app is the only request without choices of its own that may last for the conversation. A code
        // cell's request stays a single call (dock/requests.ts:449-470).
        let grantedApp = obj["codeCellApproval"] is [String: Any] ? nil : nonEmpty((obj["computerUseApp"] as? [String: Any])?["app"])
        return GoatBotApproval(
            requestID: reqID, threadTitle: title, requestKind: requestKind, appName: grantedApp.map { "Computer use: \($0)" },
            detail: detail, reason: reason, options: kind == "signin" ? [] : approvalOptions(obj, card: card), canOperate: canOperate,
            mayOfferSession: grantedApp != nil, isAppGrant: grantedApp != nil, humanApproval: humanApproval
        )
    }

    /// The reply being written: it takes the open bot row, or a new one at the end.
    static func appendStreamingTail(_ text: String, trimmed: String, now: Date, to rows: inout [GoatBotChatRow]) {
        let lastBotMatches = rows.last(where: { $0.kind == .bot })?.text
            .trimmingCharacters(in: .whitespacesAndNewlines) == trimmed
        if let lastStreamingIdx = rows.lastIndex(where: { $0.kind == .bot && $0.isStreaming }) {
            rows[lastStreamingIdx].text = text
        } else if !lastBotMatches {
            let anchoredDate = rows.last?.createdAt ?? now
            rows.append(GoatBotChatRow(
                id: "streaming-tail", kind: .bot, text: text,
                createdAt: anchoredDate, isStreaming: true
            ))
        }
    }
}
