import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

// MARK: - Bot Chat D3 Clean-View DTOs (R-19C `evaluate_bot_chat_clean_view`)

public enum BotChatCleanViewItemKind: Sendable, Equatable {
    case userMessage, assistantMessage, turnMemory, toolCall, systemRow
}

public enum BotChatCleanViewSuppressionReason: Sendable, Equatable {
    case internalDelivery, silentOrNoReply, emptyAfterProtocolSanitize
    case botChatRecalledMemoryHidden, botChatWorkTraceHidden
}

public struct BotChatCleanViewDecision: Sendable, Equatable {
    public let hidden: Bool
    public let reason: BotChatCleanViewSuppressionReason?
    public let sanitizedText: String?
}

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

    #if !canImport(GoatClientCore)
    private static let standaloneRoleHeaders: Set<String> = ["user", "assistant", "model", "system"]
    private static let noReplyFirstLineRegex = try? NSRegularExpression(pattern: #"^[\s`"'()*\[\]<>*_.\-—–]*NO_REPLY[\s`"'()*\[\]<>*_.!…\-—–。]*$"#)
    private static let silentFirstLineRegex = try? NSRegularExpression(pattern: #"^[\s`"'()*]*\[SILENT\](?:\s|$)"#)
    private static let internalTailLineRegex = try? NSRegularExpression(
        pattern: #"^(?:(?:user|assistant|model|system)$|<USER_REQUEST\b|</USER_REQUEST>|<ADDITIONAL_METADATA\b|</ADDITIONAL_METADATA>|<remote_reports\b|</remote_reports>|\[GOAT watchdog:|\[GOAT work ledger:|\[GOAT work queue\]|\[GOAT runtime note:|\[GOAT: (?:the agent in GOAT thread|this message came through GOAT's tools))"#,
        options: [.caseInsensitive]
    )
    private static let protocolOpenBeforeRoleRegex = try? NSRegularExpression(pattern: #"^[ \t]*<(?:USER_REQUEST|ADDITIONAL_METADATA)>"#, options: [.caseInsensitive])
    private static let streamingInternalTailPrefixes: [String] = [
        "user", "assistant", "model", "system", "<user_request>", "</user_request>",
        "<additional_metadata>", "</additional_metadata>", "<remote_reports>", "</remote_reports>",
        "[goat watchdog:", "[goat work ledger:", "[goat work queue]", "[goat runtime note:",
        "[goat: the agent in goat thread", "[goat: this message came through goat's tools",
    ]
    private static let plaintextFenceInfos: [String] = ["text", "txt", "plain", "plaintext", "markdown", "md"]
    private static let memoryToolNames: Set<String> = [
        "memory_search", "memory_read", "memory_read_file", "memory_write", "memory_write_file",
        "memory_forget", "memory_turn_receipt", "memory_recall", "memory.search", "memory.read", "memory.write", "memory.forget",
    ]
    #endif

    struct UserNotifiedEntry {
        let seq: UInt64, runID: String?, kind: String, source: String?, text: String, createdAt: Date
    }

    struct RunWatermarks {
        var inputs: [String] = [], answered: Set<String> = [], results: Set<String> = []
    }

    struct PreparedPage {
        let entries: [[String: Any]], dates: [Date], hasMoreHistory: Bool, oldestSeq: UInt64?, fallbackNow: Date
    }

    /// Canonical Bot Chat D3 clean-view evaluator delegating directly to Rust R-19C
    /// `evaluate_bot_chat_clean_view` when `GoatClientCore` is linked, with 1:1 SwiftPM fallback.
    static func evaluateCleanView(
        isBotChat: Bool,
        itemKind: BotChatCleanViewItemKind,
        text: String,
        streaming: Bool = false,
        hasAttachments: Bool = false,
        toolName: String? = nil,
        messageID: String? = nil,
        createdBy: String? = nil,
        senderThreadID: String? = nil,
        creationSource: String? = nil,
        scheduledTaskID: String? = nil,
        hasGuest: Bool = false,
        senderBot: CrossThreadBot? = nil
    ) -> BotChatCleanViewDecision {
        #if canImport(GoatClientCore)
        let ffiKind: FfiBotChatItemKind = switch itemKind {
        case .userMessage: .userMessage; case .assistantMessage: .assistantMessage
        case .turnMemory: .turnMemory; case .toolCall: .toolCall; case .systemRow: .systemRow
        }
        let d = GoatClientCore.evaluateBotChatCleanView(input: FfiBotChatCleanViewInput(
            isBotChat: isBotChat, itemKind: ffiKind, text: text, streaming: streaming, hasAttachments: hasAttachments,
            toolName: toolName, messageId: messageID, createdBy: createdBy, senderThreadId: senderThreadID,
            creationSource: creationSource, scheduledTaskId: scheduledTaskID, hasGuest: hasGuest,
            senderBotId: senderBot?.botID, senderBotName: senderBot?.name
        ))
        let reason: BotChatCleanViewSuppressionReason? = d.reason.map {
            switch $0 {
            case .internalDelivery: .internalDelivery; case .silentOrNoReply: .silentOrNoReply
            case .emptyAfterProtocolSanitize: .emptyAfterProtocolSanitize
            case .botChatRecalledMemoryHidden: .botChatRecalledMemoryHidden
            case .botChatWorkTraceHidden: .botChatWorkTraceHidden
            }
        }
        return BotChatCleanViewDecision(hidden: d.hidden, reason: reason, sanitizedText: d.sanitizedText)
        #else
        switch itemKind {
        case .turnMemory:
            return BotChatCleanViewDecision(hidden: isBotChat, reason: isBotChat ? .botChatRecalledMemoryHidden : nil, sanitizedText: nil)
        case .toolCall:
            guard isBotChat else { return BotChatCleanViewDecision(hidden: false, reason: nil, sanitizedText: nil) }
            let isMem = toolName.map { memoryToolNames.contains($0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) } == true || isRecalledMemorySummary(text)
            return BotChatCleanViewDecision(hidden: true, reason: isMem ? .botChatRecalledMemoryHidden : .botChatWorkTraceHidden, sanitizedText: nil)
        case .assistantMessage:
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            if !hasAttachments && !trimmed.isEmpty && (!streaming || isBotChat) && (streaming ? isSuppressedStreamingBotText(text) : isPlaceholder(text)) {
                return BotChatCleanViewDecision(hidden: true, reason: .silentOrNoReply, sanitizedText: nil)
            }
            let sanitized = sanitizeBotReplyText(text)
            if !streaming && sanitized.isEmpty && !hasAttachments {
                return BotChatCleanViewDecision(hidden: true, reason: .emptyAfterProtocolSanitize, sanitizedText: nil)
            }
            return BotChatCleanViewDecision(hidden: false, reason: nil, sanitizedText: sanitized != text ? sanitized : nil)
        case .userMessage, .systemRow:
            if itemKind == .systemRow && isBotChat && isRecalledMemorySummary(text) {
                return BotChatCleanViewDecision(hidden: true, reason: .botChatRecalledMemoryHidden, sanitizedText: nil)
            }
            guard !hasGuest else { return BotChatCleanViewDecision(hidden: false, reason: nil, sanitizedText: nil) }
            let createdNorm = createdBy?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let sourceNorm = creationSource?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let hasScheduledTask = !(scheduledTaskID?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
            let hasLegacyAutomationMsgID = messageID.map { isLegacyAutomationMessageID($0) } == true
            if hasScheduledTask || (text.hasPrefix("[Triggered by schedule task: ") && (hasLegacyAutomationMsgID || createdNorm == "agent")) {
                return BotChatCleanViewDecision(hidden: isBotChat, reason: isBotChat ? .internalDelivery : nil, sanitizedText: nil)
            }
            let isSys = itemKind == .systemRow || createdNorm.map { ["system", "agent", "t3code", "automation"].contains($0) } == true
                || !(senderThreadID?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true) || sourceNorm == "mcp"
            let humanTyped = createdNorm == "user" && sourceNorm != "provider"
            if humanTyped && !text.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("<remote_reports>") {
                return BotChatCleanViewDecision(hidden: false, reason: nil, sanitizedText: nil)
            }
            if ThreadInternalDeliveryClassifier.parseGateScriptOutput(text) != nil {
                return BotChatCleanViewDecision(hidden: isBotChat, reason: isBotChat ? .internalDelivery : nil, sanitizedText: nil)
            }
            guard let classified = ThreadInternalDeliveryClassifier.classify(rawText: text, isSystemRole: isSys) else {
                return BotChatCleanViewDecision(hidden: false, reason: nil, sanitizedText: nil)
            }
            if isBotChat {
                if classified.kind == .decision {
                    let cleaned = ThreadInternalDeliveryClassifier.stripLeadingRuntimeNotes(text.trimmingCharacters(in: .whitespacesAndNewlines))
                    return BotChatCleanViewDecision(hidden: false, reason: nil, sanitizedText: cleaned != text ? cleaned : nil)
                }
                return BotChatCleanViewDecision(hidden: true, reason: .internalDelivery, sanitizedText: nil)
            }
            return BotChatCleanViewDecision(hidden: false, reason: nil, sanitizedText: nil)
        }
        #endif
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
        if t.hasPrefix("[GOAT:") || t.hasPrefix("[GOAT watchdog:") || t.hasPrefix("[GOAT work ledger:")
            || t.hasPrefix("[GOAT work queue]") || t.hasPrefix("[GOAT runtime note:")
            || t.hasPrefix("<remote_reports>") || t.hasPrefix("<remote_reports ")
            || t.hasPrefix("<goat_skill") || t.hasPrefix("Decision answered:")
            || t.hasPrefix("Decision expired:") || t.hasPrefix("Decision withdrawn:")
            || ThreadBoardWakeParser.isBoardWakeText(t) { return true }
        return ThreadPrWatchParser.parse(t) != nil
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
        let label = nonEmpty(obj["machineLabel"]) ?? nonEmpty(obj["environmentLabel"]) ?? machineID ?? ""
        return GoatBotArtifactRef(artifactID: artifactID, title: title, version: version, machineLabel: label, machineID: machineID)
    }

    static func attachmentFallbackText(_ attachments: [ThreadMessageAttachment]) -> String {
        guard !attachments.isEmpty else { return "" }
        let names = attachments.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        return names.isEmpty ? (attachments.count == 1 ? "1 attachment" : "\(attachments.count) attachments") : names.joined(separator: ", ")
    }

    static func isPlaceholder(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        #if canImport(GoatClientCore)
        if GoatClientCore.isSuppressedAssistantMessage(text: trimmed, streaming: false) || placeholderReplies.contains(trimmed.lowercased()) { return true }
        let sanitized = sanitizeBotReplyText(trimmed)
        if sanitized.isEmpty { return true }
        return sanitized != trimmed && (GoatClientCore.isSuppressedAssistantMessage(text: sanitized, streaming: false) || placeholderReplies.contains(sanitized.lowercased()))
        #else
        if MobileWireFeedBridge.isNoReplySuppressed(trimmed) || placeholderReplies.contains(trimmed.lowercased()) { return true }
        if let fencedEnd = fencedNoReplyEndIndex(in: trimmed), isInternalTailAfterNoReply(String(trimmed[fencedEnd...])) { return true }
        let normalized = trimmed.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let splitIdx = normalized.firstIndex(of: "\n")
        let firstLine = splitIdx.map { String(normalized[..<$0]) } ?? normalized
        let rest = splitIdx.map { String(normalized[normalized.index(after: $0)...]) } ?? ""
        if matchesRegex(silentFirstLineRegex, in: firstLine) && (splitIdx == nil || rest.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || isInternalTailAfterNoReply(rest)) { return true }
        if matchesRegex(noReplyFirstLineRegex, in: firstLine) && isInternalTailAfterNoReply(rest) { return true }
        let sanitized = sanitizeBotReplyText(trimmed)
        if sanitized.isEmpty { return true }
        if sanitized != trimmed {
            if MobileWireFeedBridge.isNoReplySuppressed(sanitized) || placeholderReplies.contains(sanitized.lowercased()) { return true }
            if let fencedEnd = fencedNoReplyEndIndex(in: sanitized), isInternalTailAfterNoReply(String(sanitized[fencedEnd...])) { return true }
        }
        return false
        #endif
    }

    static func sanitizeBotReplyText(_ text: String) -> String {
        guard !text.isEmpty else { return "" }
        #if canImport(GoatClientCore)
        return ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(text).trimmingCharacters(in: .whitespacesAndNewlines)
        #else
        return ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(stripStandaloneRoleHeaderBeforeProtocolTag(text)).trimmingCharacters(in: .whitespacesAndNewlines)
        #endif
    }

    static func isSuppressedStreamingBotText(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        #if canImport(GoatClientCore)
        return GoatClientCore.isSuppressedAssistantMessage(text: trimmed, streaming: true) || isPlaceholder(trimmed)
        #else
        if isPlaceholder(trimmed) { return true }
        if isStreamingNonPlaintextCodeFence(trimmed) { return false }
        if MobileWireFeedBridge.couldBeNoReplySuppressedPrefix(trimmed) { return true }
        let normalized = trimmed.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        if isStreamingFencedNoReplyPrefix(normalized) { return true }
        let splitIdx = normalized.firstIndex(of: "\n")
        let firstLine = splitIdx.map { String(normalized[..<$0]) } ?? normalized
        let rest = splitIdx.map { String(normalized[normalized.index(after: $0)...]) } ?? ""
        if (matchesRegex(noReplyFirstLineRegex, in: firstLine) || matchesRegex(silentFirstLineRegex, in: firstLine)) && isInternalTailAfterNoReply(rest, streaming: true) { return true }
        return isInternalTailAfterNoReply(normalized, streaming: true)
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
        let title = nonEmpty(obj["summary"]) ?? nonEmpty(obj["title"]) ?? nonEmpty(itemObj?["title"]) ?? nonEmpty(approvalObj?["title"]) ?? ""
        // Access to one app is the only request without choices of its own that may last for the conversation. A code
        // cell's request stays a single call (dock/requests.ts:449-470).
        let grantedApp = obj["codeCellApproval"] is [String: Any] ? nil : nonEmpty((obj["computerUseApp"] as? [String: Any])?["app"])
        return GoatBotApproval(
            requestID: reqID, threadTitle: title, requestKind: requestKind, appName: grantedApp.map { "Computer use: \($0)" },
            detail: detail, reason: reason, options: kind == "signin" ? [] : approvalOptions(obj, card: card), canOperate: canOperate,
            mayOfferSession: grantedApp != nil, isAppGrant: grantedApp != nil
        )
    }

    #if !canImport(GoatClientCore)
    private static func isLegacyAutomationMessageID(_ messageID: String) -> Bool {
        guard let rest = messageID.hasPrefix("scheduled-task-message:") ? String(messageID.dropFirst("scheduled-task-message:".count)) : nil,
              let lastColon = rest.lastIndex(of: ":") else { return false }
        let kind = rest[rest.index(after: lastColon)...]
        guard kind == "scheduled" || kind == "manual" else { return false }
        let beforeKind = rest[..<lastColon]
        guard let tsColon = beforeKind.lastIndex(of: ":") else { return false }
        let ts = beforeKind[beforeKind.index(after: tsColon)...]
        return !beforeKind[..<tsColon].isEmpty && !ts.isEmpty && ts.allSatisfy { $0.isASCII && $0.isNumber }
    }

    private static func isRecalledMemorySummary(_ text: String) -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if ["recalled memories", "recalling memories", "recalling memories…", "recalling memories..."].contains(t) { return true }
        guard t.hasPrefix("recalled ") else { return false }
        let rest = t.dropFirst("recalled ".count)
        let digits = rest.prefix(while: { $0.isASCII && $0.isNumber })
        guard !digits.isEmpty else { return false }
        let after = rest.dropFirst(digits.count).trimmingCharacters(in: .whitespaces)
        return after == "memory" || after == "memories"
    }

    private static func stripStandaloneRoleHeaderBeforeProtocolTag(_ text: String) -> String {
        guard text.range(of: "<user_request", options: .caseInsensitive) != nil || text.range(of: "<additional_metadata", options: .caseInsensitive) != nil else { return text }
        let lines = text.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n").split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var out: [String] = [], fenceChar: Character?, fenceLen = 0
        for line in lines {
            if let active = fenceChar {
                out.append(line)
                if let f = matchFenceRun(line), f.marker == active, f.length >= fenceLen, f.rest.trimmingCharacters(in: .whitespaces).isEmpty { fenceChar = nil; fenceLen = 0 }
                continue
            }
            if let f = matchFenceRun(line) { fenceChar = f.marker; fenceLen = f.length; out.append(line); continue }
            if matchesRegex(protocolOpenBeforeRoleRegex, in: line) {
                var dropIdx = out.count
                while dropIdx > 0 && out[dropIdx - 1].trimmingCharacters(in: .whitespaces).isEmpty { dropIdx -= 1 }
                if dropIdx > 0 && standaloneRoleHeaders.contains(out[dropIdx - 1].trimmingCharacters(in: .whitespaces).lowercased()) { out.removeSubrange((dropIdx - 1)..<out.count) }
            }
            out.append(line)
        }
        return out.joined(separator: "\n")
    }

    private static func fencedNoReplyEndIndex(in text: String) -> String.Index? {
        guard let firstEnd = text.firstIndex(where: { $0 == "\n" || $0 == "\r" }), let opener = matchFenceRun(String(text[..<firstEnd])) else { return nil }
        let info = opener.rest.trimmingCharacters(in: .whitespaces).lowercased()
        guard info.isEmpty || plaintextFenceInfos.contains(info) else { return nil }
        var cursor = advancePastLineBreak(in: text, from: firstEnd), sawNoReply = false
        while cursor < text.endIndex {
            let lineEnd = text[cursor...].firstIndex(where: { $0 == "\n" || $0 == "\r" }) ?? text.endIndex
            let line = String(text[cursor..<lineEnd]), next = lineEnd < text.endIndex ? advancePastLineBreak(in: text, from: lineEnd) : text.endIndex
            if line.trimmingCharacters(in: .whitespaces).isEmpty { cursor = next; continue }
            if !sawNoReply { guard matchesRegex(noReplyFirstLineRegex, in: line) else { return nil }; sawNoReply = true; cursor = next; continue }
            if let closer = matchFenceRun(line), closer.marker == opener.marker, closer.length >= opener.length, closer.rest.trimmingCharacters(in: .whitespaces).isEmpty { return next }
            return nil
        }
        return nil
    }

    private static func advancePastLineBreak(in text: String, from index: String.Index) -> String.Index {
        guard index < text.endIndex else { return index }
        let next = text.index(after: index)
        return (text[index] == "\r" && next < text.endIndex && text[next] == "\n") ? text.index(after: next) : next
    }

    private static func matchFenceRun(_ line: String) -> (marker: Character, length: Int, rest: Substring)? {
        var idx = line.startIndex, lead = 0
        while idx < line.endIndex && (line[idx] == " " || line[idx] == "\t") && lead < 3 { idx = line.index(after: idx); lead += 1 }
        guard idx < line.endIndex, line[idx] == "`" || line[idx] == "~" else { return nil }
        let marker = line[idx]; var end = idx, count = 0
        while end < line.endIndex && line[end] == marker { end = line.index(after: end); count += 1 }
        return count >= 3 ? (marker, count, line[end...]) : nil
    }

    private static func isStreamingNonPlaintextCodeFence(_ text: String) -> Bool {
        let first = text.split(maxSplits: 1, omittingEmptySubsequences: false, whereSeparator: { $0 == "\n" || $0 == "\r" }).first.map(String.init) ?? text
        guard let opener = matchFenceRun(first) else { return false }
        let info = opener.rest.trimmingCharacters(in: .whitespaces).lowercased()
        return !info.isEmpty && !plaintextFenceInfos.contains { $0.hasPrefix(info) }
    }

    private static func isStreamingFencedNoReplyPrefix(_ normalized: String) -> Bool {
        let lines = normalized.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard let first = lines.first, let opener = matchFenceRun(first) else { return false }
        let info = opener.rest.trimmingCharacters(in: .whitespaces).lowercased()
        if !info.isEmpty && !plaintextFenceInfos.contains(where: { $0.hasPrefix(info) }) { return false }
        let body = lines.dropFirst().map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard let firstBody = body.first else { return true }
        let upper = firstBody.trimmingCharacters(in: CharacterSet(charactersIn: "`\"'()*[]<>_.-—–!…。")).uppercased()
        if body.count == 1 { return "NO_REPLY".hasPrefix(upper) || matchesRegex(noReplyFirstLineRegex, in: firstBody) }
        return body.count == 2 && matchesRegex(noReplyFirstLineRegex, in: firstBody) && body[1].allSatisfy { $0 == opener.marker }
    }

    private static func isInternalTailAfterNoReply(_ rawTail: String, streaming: Bool = false) -> Bool {
        let stripped = sanitizeBotReplyText(rawTail)
        if stripped.isEmpty { return true }
        let tailLines = stripped.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
            .split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        if tailLines.isEmpty || tailLines.allSatisfy({ standaloneRoleHeaders.contains($0.lowercased()) }) { return true }
        let first = tailLines[0]
        if matchesRegex(internalTailLineRegex, in: first) {
            if tailLines.count == 1 || !standaloneRoleHeaders.contains(first.lowercased()) { return true }
            let second = tailLines[1]
            if matchesRegex(internalTailLineRegex, in: second) { return true }
            return streaming && tailLines.count == 2 && streamingInternalTailPrefixes.contains { $0.hasPrefix(second.lowercased()) }
        }
        return streaming && tailLines.count == 1 && streamingInternalTailPrefixes.contains { $0.hasPrefix(first.lowercased()) }
    }

    private static func matchesRegex(_ regex: NSRegularExpression?, in text: String) -> Bool {
        regex.map { $0.firstMatch(in: text, options: [], range: NSRange(text.startIndex..., in: text)) != nil } ?? false
    }
    #endif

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
