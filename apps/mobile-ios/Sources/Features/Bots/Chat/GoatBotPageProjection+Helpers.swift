import Foundation

extension GoatBotPageProjection {
    static let placeholderReplies: Set<String> = [
        "no_reply",
        "nothing_to_do",
        "no response",
        "no response.",
        "(no response)",
        "(응답 없음)",
        "[silent]",
    ]

    private static let standaloneRoleHeaders: Set<String> = [
        "user", "assistant", "model", "system",
    ]

    private static let noReplyFirstLineRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"^[\s`"'()*\[\]<>*_.\-—–]*NO_REPLY[\s`"'()*\[\]<>*_.!…\-—–。]*$"#,
        options: []
    )
    private static let silentFirstLineRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"^[\s`"'()*]*\[SILENT\](?:\s|$)"#,
        options: [.caseInsensitive]
    )
    private static let internalTailLineRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"^(?:(?:user|assistant|model|system)$|<USER_REQUEST\b|</USER_REQUEST>|<ADDITIONAL_METADATA\b|</ADDITIONAL_METADATA>|<remote_reports\b|</remote_reports>|\[GOAT watchdog:|\[GOAT work ledger:|\[GOAT work queue\]|\[GOAT runtime note:|\[GOAT: (?:the agent in GOAT thread|this message came through GOAT's tools))"#,
        options: [.caseInsensitive]
    )
    private static let protocolOpenBeforeRoleRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"^[ \t]*<(?:USER_REQUEST|ADDITIONAL_METADATA)>"#,
        options: [.caseInsensitive]
    )

    /// Rust `InputSource::is_human()` (`crates/goat2-contracts/src/log/input_events.rs:84-94`).
    static let humanSourceKinds: Set<String> = [
        "", "user", "slack", "discord", "telegram", "sidecar",
    ]
    static let sentenceEndCharacters: Set<Character> = [
        ".", "!", "?", "…", "。", "！", "？",
    ]

    private static let streamingInternalTailPrefixes: [String] = [
        "user", "assistant", "model", "system",
        "<user_request>", "</user_request>",
        "<additional_metadata>", "</additional_metadata>",
        "<remote_reports>", "</remote_reports>",
        "[goat watchdog:", "[goat work ledger:", "[goat work queue]",
        "[goat runtime note:",
        "[goat: the agent in goat thread",
        "[goat: this message came through goat's tools",
    ]
    private static let plaintextFenceInfos: [String] = [
        "text", "txt", "plain", "plaintext", "markdown", "md",
    ]

    struct UserNotifiedEntry {
        let seq: UInt64
        let runID: String?
        let kind: String
        let source: String?
        let text: String
        let createdAt: Date
    }

    struct RunWatermarks {
        var inputs: [String] = []
        var answered: Set<String> = []
        var results: Set<String> = []
    }

    static func selectUserNotifiedIndices(
        entries: [(index: Int, entry: UserNotifiedEntry)],
        completedAssistantTextsByRun: [String: [String]],
        activeRunID: String?,
        activeStreamingTexts: [String]
    ) -> Set<Int> {
        guard !entries.isEmpty else { return [] }
        // Normalize completed & streaming texts through `sanitizeBotReplyText` so a leaked protocol block
        // trailing an assistant_message never prevents deduplicating its clean `user.notified` mirror.
        var remainingByRun: [String: [String]] = completedAssistantTextsByRun.mapValues { texts in
            texts.map(sanitizeBotReplyText).filter { !$0.isEmpty }
        }
        var remainingStreaming = activeStreamingTexts.map(sanitizeBotReplyText).filter { !$0.isEmpty }
        var selected: Set<Int> = []
        for pair in entries {
            let entry = pair.entry
            if isPlaceholder(entry.text) { continue }
            let sanitizedNotified = sanitizeBotReplyText(entry.text)
            if sanitizedNotified.isEmpty || isPlaceholder(sanitizedNotified) { continue }
            if let rid = entry.runID, entry.source == "session" {
                if var completed = remainingByRun[rid], !completed.isEmpty {
                    let allowSuffix = entry.kind == "result"
                    if let idx = completed.firstIndex(where: {
                        allowSuffix
                            ? isFinalTextMirror(assistantText: $0, notifiedText: sanitizedNotified)
                            : $0 == sanitizedNotified
                    }) {
                        completed.remove(at: idx)
                        remainingByRun[rid] = completed
                        continue
                    }
                }
                if rid == activeRunID, let sIdx = remainingStreaming.firstIndex(of: sanitizedNotified) {
                    remainingStreaming.remove(at: sIdx)
                    continue
                }
            }
            selected.insert(pair.index)
        }
        return selected
    }

    static func isFinalTextMirror(assistantText: String, notifiedText: String) -> Bool {
        if assistantText == notifiedText { return true }
        guard assistantText.count > notifiedText.count, assistantText.hasSuffix(notifiedText) else { return false }
        let prefixRaw = assistantText[..<assistantText.index(assistantText.endIndex, offsetBy: -notifiedText.count)]
        guard let lastChar = prefixRaw.last, lastChar.isWhitespace else { return false }
        guard let endChar = prefixRaw.trimmingCharacters(in: .whitespacesAndNewlines).last else { return false }
        return sentenceEndCharacters.contains(endChar)
    }

    static func isPersonInput(_ entry: [String: Any]) -> Bool {
        let createdBy = ((entry["createdBy"] as? String) ?? "").lowercased()
        if createdBy == "agent" || createdBy == "system" || createdBy == "t3code" || createdBy == "automation" {
            return false
        }
        if ((entry["creationSource"] as? String) ?? "").lowercased() == "mcp" { return false }
        for key in ["from", "source"] {
            if let dict = entry[key] as? [String: Any] {
                let kind = ((dict["kind"] as? String) ?? "").lowercased()
                if !humanSourceKinds.contains(kind) { return false }
            } else if let raw = entry[key] as? String {
                let kind = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if !humanSourceKinds.contains(kind) { return false }
            }
        }
        return nonEmpty(entry["senderThreadId"]) == nil
    }

    static func isBotInternalNoticeText(_ text: String) -> Bool {
        guard !text.isEmpty else { return false }
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if t.hasPrefix("[GOAT:") || t.hasPrefix("[GOAT watchdog:") || t.hasPrefix("[GOAT work ledger:")
            || t.hasPrefix("[GOAT work queue]") || t.hasPrefix("[GOAT runtime note:")
            || t.hasPrefix("<remote_reports>") || t.hasPrefix("<remote_reports ")
            || t.hasPrefix("<goat_skill") || t.hasPrefix("Decision answered:")
            || t.hasPrefix("Decision expired:") || t.hasPrefix("Decision withdrawn:")
            || ThreadBoardWakeParser.isBoardWakeText(t) {
            return true
        }
        return ThreadPrWatchParser.parse(t) != nil
    }

    struct PreparedPage {
        let entries: [[String: Any]]
        let dates: [Date]
        let hasMoreHistory: Bool
        let oldestSeq: UInt64?
        let fallbackNow: Date
    }

    static func preparePage(pageJSON: String?) -> PreparedPage {
        let root = LiveGoatCoreClientProjections.parseJSONObject(pageJSON)
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let unsorted = (pageObj?["lines"] as? [[String: Any]])
            ?? (pageObj?["items"] as? [[String: Any]])
            ?? (pageObj?["messages"] as? [[String: Any]])
            ?? []
        let sorted: [[String: Any]] = unsorted.enumerated().sorted { lhs, rhs in
            let lSeq = LiveGoatCoreClientProjections.uint64Value(lhs.element["seq"])
            let rSeq = LiveGoatCoreClientProjections.uint64Value(rhs.element["seq"])
            if let lSeq, let rSeq, lSeq != rSeq { return lSeq < rSeq }
            return lhs.offset < rhs.offset
        }.map(\.element)
        let hasMore = (pageObj?["hasMore"] as? Bool) ?? (root?["hasMore"] as? Bool) ?? false
        let oldest = LiveGoatCoreClientProjections.uint64Value(pageObj?["nextBefore"])
            ?? LiveGoatCoreClientProjections.uint64Value(root?["nextBefore"])
            ?? sorted.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.min()
        let now = Date()
        var dates: [Date] = []
        dates.reserveCapacity(sorted.count)
        var running = now
        for entry in sorted {
            let (c, u) = LiveGoatCoreClientProjections.parseDates(entry)
            if let d = c ?? u { running = d }
            dates.append(running)
        }
        return PreparedPage(entries: sorted, dates: dates, hasMoreHistory: hasMore, oldestSeq: oldest, fallbackNow: now)
    }

    static func decodeInlineProposal(_ container: [String: Any], allowSelf: Bool) -> GoatBotProposal? {
        guard let proposalObj = (container["botProposal"] as? [String: Any])
            ?? (container["proposal"] as? [String: Any])
            ?? (allowSelf ? container : nil) else {
            return nil
        }
        return GoatBotProposalProjection.parse(proposalObj)
    }

    static func decodeArtifactRef(_ entry: [String: Any], defaultMachineID: String?) -> GoatBotArtifactRef? {
        let obj = (entry["artifact"] as? [String: Any]) ?? entry
        guard let artifactID = nonEmpty(obj["artifactId"]) ?? nonEmpty(obj["id"]) else { return nil }
        let title = nonEmpty(obj["title"]) ?? nonEmpty(obj["name"]) ?? artifactID
        let version: Int? = (obj["version"] as? Int) ?? (obj["version"] as? NSNumber)?.intValue
        let machineID = nonEmpty(obj["environmentId"]) ?? nonEmpty(obj["machineId"]) ?? defaultMachineID
        let machineLabel = nonEmpty(obj["machineLabel"]) ?? nonEmpty(obj["environmentLabel"]) ?? machineID ?? ""
        return GoatBotArtifactRef(artifactID: artifactID, title: title, version: version, machineLabel: machineLabel, machineID: machineID)
    }

    static func attachmentFallbackText(_ attachments: [ThreadMessageAttachment]) -> String {
        guard !attachments.isEmpty else { return "" }
        let names = attachments.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        if !names.isEmpty { return names.joined(separator: ", ") }
        return attachments.count == 1 ? "1 attachment" : "\(attachments.count) attachments"
    }

    /// Matches RN `mobileInternalTurnNotice.ts:41-104,310-371` + `MobileWireFeedBridge.isNoReplySuppressed`:
    /// suppresses `NO_REPLY`, fenced `NO_REPLY`, `[SILENT] ...`, `(응답 없음)`, `NOTHING_TO_DO`,
    /// `NO_REPLY` + leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` / `<remote_reports>` / `[GOAT ...]` tails,
    /// and pure leaked protocol blocks with no user-facing prose left after stripping.
    static func isPlaceholder(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        if MobileWireFeedBridge.isNoReplySuppressed(trimmed) { return true }
        if placeholderReplies.contains(trimmed.lowercased()) { return true }

        // Fenced NO_REPLY block (e.g. ```\nNO_REPLY\n``` or ~~~text\nNO_REPLY.\n~~~), optionally followed by internal tail.
        if let fencedEnd = fencedNoReplyEndIndex(in: trimmed) {
            let tail = String(trimmed[fencedEnd...])
            if isInternalTailAfterNoReply(tail) { return true }
        }

        // First non-empty line is NO_REPLY (including wrapped punctuation/backticks) or `[SILENT] ...`.
        let normalized = trimmed
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let splitIdx = normalized.firstIndex(of: "\n")
        let firstLine = splitIdx.map { String(normalized[..<$0]) } ?? normalized
        let restAfterFirstLine = splitIdx.map { String(normalized[normalized.index(after: $0)...]) } ?? ""

        if matchesRegex(silentFirstLineRegex, in: firstLine) {
            if restAfterFirstLine.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                || isInternalTailAfterNoReply(restAfterFirstLine) {
                return true
            }
            // Single-line `[SILENT] reason...` is always suppressed.
            if splitIdx == nil { return true }
        }

        if matchesRegex(noReplyFirstLineRegex, in: firstLine) && isInternalTailAfterNoReply(restAfterFirstLine) {
            return true
        }

        // Strip leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` / `<remote_reports>` protocol tags
        // (and any standalone echoed role header before them); suppress if nothing user-facing remains.
        let sanitized = sanitizeBotReplyText(trimmed)
        if sanitized.isEmpty { return true }
        if sanitized != trimmed {
            if MobileWireFeedBridge.isNoReplySuppressed(sanitized) { return true }
            if placeholderReplies.contains(sanitized.lowercased()) { return true }
            if let fencedEnd = fencedNoReplyEndIndex(in: sanitized),
               isInternalTailAfterNoReply(String(sanitized[fencedEnd...])) {
                return true
            }
        }
        return false
    }

    /// Strips leaked `<USER_REQUEST>...</USER_REQUEST>`, `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>`,
    /// `<remote_reports>...</remote_reports>`, and standalone echoed role headers (`user`/`assistant`/`model`/`system`)
    /// immediately preceding a leaked protocol open tag, while preserving fenced code blocks intact.
    static func sanitizeBotReplyText(_ text: String) -> String {
        guard !text.isEmpty else { return "" }
        let withoutRolePrefix = stripStandaloneRoleHeaderBeforeProtocolTag(text)
        let stripped = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(withoutRolePrefix)
        return stripped.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func stripStandaloneRoleHeaderBeforeProtocolTag(_ text: String) -> String {
        guard text.range(of: "<user_request", options: .caseInsensitive) != nil
            || text.range(of: "<additional_metadata", options: .caseInsensitive) != nil else {
            return text
        }
        let normalized = text
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var out: [String] = []
        var fenceChar: Character?
        var fenceLen = 0

        for line in lines {
            if let activeFence = fenceChar {
                out.append(line)
                if let fence = matchFenceRun(line),
                   fence.marker == activeFence,
                   fence.length >= fenceLen,
                   fence.rest.trimmingCharacters(in: .whitespaces).isEmpty {
                    fenceChar = nil
                    fenceLen = 0
                }
                continue
            }
            if let fence = matchFenceRun(line) {
                fenceChar = fence.marker
                fenceLen = fence.length
                out.append(line)
                continue
            }
            if matchesRegex(protocolOpenBeforeRoleRegex, in: line) {
                var dropIdx = out.count
                while dropIdx > 0 && out[dropIdx - 1].trimmingCharacters(in: .whitespaces).isEmpty {
                    dropIdx -= 1
                }
                if dropIdx > 0 && standaloneRoleHeaders.contains(out[dropIdx - 1].trimmingCharacters(in: .whitespaces).lowercased()) {
                    out.removeSubrange((dropIdx - 1)..<out.count)
                }
            }
            out.append(line)
        }
        return out.joined(separator: "\n")
    }

    private static func fencedNoReplyEndIndex(in text: String) -> String.Index? {
        guard let firstLineEnd = text.firstIndex(where: { $0 == "\n" || $0 == "\r" }) else { return nil }
        let openerLine = String(text[..<firstLineEnd])
        guard let opener = matchFenceRun(openerLine) else { return nil }
        let info = opener.rest.trimmingCharacters(in: .whitespaces).lowercased()
        let allowedInfos: Set<String> = ["", "text", "txt", "plain", "plaintext", "markdown", "md"]
        guard allowedInfos.contains(info) else { return nil }

        var cursor = advancePastLineBreak(in: text, from: firstLineEnd)
        var sawNoReply = false
        while cursor < text.endIndex {
            let lineEnd = text[cursor...].firstIndex(where: { $0 == "\n" || $0 == "\r" }) ?? text.endIndex
            let line = String(text[cursor..<lineEnd])
            let nextCursor = lineEnd < text.endIndex ? advancePastLineBreak(in: text, from: lineEnd) : text.endIndex
            if !sawNoReply {
                if line.trimmingCharacters(in: .whitespaces).isEmpty {
                    cursor = nextCursor
                    continue
                }
                guard matchesRegex(noReplyFirstLineRegex, in: line) else { return nil }
                sawNoReply = true
                cursor = nextCursor
                continue
            }
            if line.trimmingCharacters(in: .whitespaces).isEmpty {
                cursor = nextCursor
                continue
            }
            if let closer = matchFenceRun(line),
               closer.marker == opener.marker,
               closer.length >= opener.length,
               closer.rest.trimmingCharacters(in: .whitespaces).isEmpty {
                return nextCursor
            }
            return nil
        }
        return nil
    }

    private static func advancePastLineBreak(in text: String, from index: String.Index) -> String.Index {
        guard index < text.endIndex else { return index }
        if text[index] == "\r" {
            let next = text.index(after: index)
            if next < text.endIndex && text[next] == "\n" {
                return text.index(after: next)
            }
            return next
        }
        return text.index(after: index)
    }

    private static func matchFenceRun(_ line: String) -> (marker: Character, length: Int, rest: Substring)? {
        var idx = line.startIndex
        var leadingSpaces = 0
        while idx < line.endIndex && (line[idx] == " " || line[idx] == "\t") && leadingSpaces < 3 {
            idx = line.index(after: idx)
            leadingSpaces += 1
        }
        guard idx < line.endIndex else { return nil }
        let marker = line[idx]
        guard marker == "`" || marker == "~" else { return nil }
        var end = idx
        var count = 0
        while end < line.endIndex && line[end] == marker {
            end = line.index(after: end)
            count += 1
        }
        guard count >= 3 else { return nil }
        return (marker: marker, length: count, rest: line[end...])
    }

    /// Suppresses partial streaming prefixes of `NO_REPLY`, `[SILENT]`, `(응답 없음)`, fenced `NO_REPLY`,
    /// or leaked `<USER_REQUEST>` tails (matching RN `mobileInternalTurnNotice.ts:310-371`) without stalling
    /// legitimate non-plaintext code fences such as ```` ```swift ```` or ```` ```ts ````.
    static func isSuppressedStreamingBotText(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        if isPlaceholder(trimmed) { return true }
        if isStreamingNonPlaintextCodeFence(trimmed) { return false }
        if MobileWireFeedBridge.couldBeNoReplySuppressedPrefix(trimmed) { return true }

        let normalized = trimmed
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        if isStreamingFencedNoReplyPrefix(normalized) { return true }

        let splitIdx = normalized.firstIndex(of: "\n")
        let firstLine = splitIdx.map { String(normalized[..<$0]) } ?? normalized
        let rest = splitIdx.map { String(normalized[normalized.index(after: $0)...]) } ?? ""
        if matchesRegex(noReplyFirstLineRegex, in: firstLine)
            || matchesRegex(silentFirstLineRegex, in: firstLine) {
            if isInternalTailAfterNoReply(rest, streaming: true) { return true }
        }
        if isInternalTailAfterNoReply(normalized, streaming: true) { return true }
        return false
    }

    private static func isStreamingNonPlaintextCodeFence(_ text: String) -> Bool {
        let firstLine = text.split(maxSplits: 1, omittingEmptySubsequences: false, whereSeparator: { $0 == "\n" || $0 == "\r" })
            .first.map(String.init) ?? text
        guard let opener = matchFenceRun(firstLine) else { return false }
        let info = opener.rest.trimmingCharacters(in: .whitespaces).lowercased()
        guard !info.isEmpty else { return false }
        return !plaintextFenceInfos.contains { $0.hasPrefix(info) }
    }

    private static func isStreamingFencedNoReplyPrefix(_ normalized: String) -> Bool {
        let lines = normalized.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard let first = lines.first, let opener = matchFenceRun(first) else { return false }
        let info = opener.rest.trimmingCharacters(in: .whitespaces).lowercased()
        if !info.isEmpty && !plaintextFenceInfos.contains(where: { $0.hasPrefix(info) }) {
            return false
        }
        let bodyLines = lines.dropFirst().map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        guard let firstBody = bodyLines.first else { return true }
        let upper = firstBody.trimmingCharacters(in: CharacterSet(charactersIn: "`\"'()*[]<>_.-—–!…。")).uppercased()
        if bodyLines.count == 1 {
            return "NO_REPLY".hasPrefix(upper) || matchesRegex(noReplyFirstLineRegex, in: firstBody)
        }
        if matchesRegex(noReplyFirstLineRegex, in: firstBody), bodyLines.count == 2 {
            let second = bodyLines[1]
            return second.allSatisfy { $0 == opener.marker }
        }
        return false
    }

    private static func isInternalTailAfterNoReply(_ rawTail: String, streaming: Bool = false) -> Bool {
        let stripped = sanitizeBotReplyText(rawTail)
        if stripped.isEmpty { return true }
        let tailLines = stripped
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
            .split(separator: "\n")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        if tailLines.isEmpty { return true }
        if tailLines.allSatisfy({ standaloneRoleHeaders.contains($0.lowercased()) }) { return true }
        let first = tailLines[0]
        if matchesRegex(internalTailLineRegex, in: first) {
            if tailLines.count == 1 || !standaloneRoleHeaders.contains(first.lowercased()) {
                return true
            }
            let second = tailLines[1]
            if matchesRegex(internalTailLineRegex, in: second) { return true }
            if streaming && tailLines.count == 2 {
                let lowerSecond = second.lowercased()
                if streamingInternalTailPrefixes.contains(where: { $0.hasPrefix(lowerSecond) }) {
                    return true
                }
            }
            return false
        }
        if streaming && tailLines.count == 1 {
            let lowerFirst = first.lowercased()
            if streamingInternalTailPrefixes.contains(where: { $0.hasPrefix(lowerFirst) }) {
                return true
            }
        }
        return false
    }

    private static func matchesRegex(_ regex: NSRegularExpression?, in text: String) -> Bool {
        guard let regex else { return false }
        let range = NSRange(text.startIndex..., in: text)
        return regex.firstMatch(in: text, options: [], range: range) != nil
    }

    static func nonEmpty(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    static func parseOpenApproval(
        _ obj: [String: Any],
        isCheckpoint: Bool,
        canOperate: Bool
    ) -> GoatBotApproval? {
        let kind = ((obj["kind"] as? String) ?? "").lowercased()
        if isCheckpoint {
            guard kind != "question" && kind != "decision" && kind != "usage_limit" else { return nil }
        } else {
            guard kind == "approval" || kind == "signin" else { return nil }
        }
        guard let reqID = nonEmpty(obj["requestId"]) ?? nonEmpty(obj["id"]) else { return nil }
        let itemObj = obj["item"] as? [String: Any]
        let approvalObj = obj["approval"] as? [String: Any]
        let rawKind = (
            (itemObj?["requestKind"] as? String)
                ?? (approvalObj?["kind"] as? String)
                ?? (obj["requestKind"] as? String)
                ?? kind
        ).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if rawKind == "codex-hooks" || rawKind == "codex_hooks" { return nil }
        let requestKind: GoatBotApprovalRequestKind = switch rawKind {
        case "file", "file-change", "file_change", "edit": .fileChange
        case "read", "file-read", "file_read": .fileRead
        case "mcp-elicitation", "mcp_elicitation": .mcpElicitation
        case "permission": .permission
        default: .command
        }
        let detail = nonEmpty(itemObj?["prompt"])
            ?? nonEmpty(approvalObj?["command"])
            ?? nonEmpty(approvalObj?["prompt"])
            ?? nonEmpty(obj["context"])
            ?? nonEmpty(obj["summary"])
            ?? nonEmpty(obj["text"])
        let reason = nonEmpty(itemObj?["reason"]) ?? nonEmpty(approvalObj?["reason"]) ?? nonEmpty(obj["reason"])
        let title = nonEmpty(obj["summary"])
            ?? nonEmpty(obj["title"])
            ?? nonEmpty(itemObj?["title"])
            ?? nonEmpty(approvalObj?["title"])
            ?? "Approval required"
        return GoatBotApproval(
            requestID: reqID, threadTitle: title, requestKind: requestKind,
            detail: detail, reason: reason, canOperate: canOperate
        )
    }

    static func updateActiveWork(
        id: String,
        title: String?,
        threadID: String?,
        machineID: String?,
        defaultMachineID: String?,
        status: String,
        byID: inout [String: GoatBotActiveWorkItem],
        order: inout [String]
    ) {
        let normalizedStatus = status.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isTerminal = [
            "completed", "done", "succeeded", "failed", "error",
            "cancelled", "canceled", "stopped", "idle", "ready", "closed",
        ].contains(normalizedStatus)
        if isTerminal {
            byID.removeValue(forKey: id)
            return
        }
        guard ["running", "working", "in_progress", "active"].contains(normalizedStatus) else { return }
        let resolvedTitle = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let existing = byID[id]
        let finalTitle = resolvedTitle.isEmpty ? (existing?.title ?? "") : resolvedTitle
        let finalThreadID = threadID ?? existing?.threadID
        let finalMachineID = machineID ?? existing?.machineID ?? defaultMachineID
        if byID[id] == nil { order.append(id) }
        byID[id] = GoatBotActiveWorkItem(id: id, title: finalTitle, threadID: finalThreadID, machineID: finalMachineID)
    }

    static func recordCheckpointActiveTasks(
        _ tasks: [[String: Any]]?,
        defaultMachineID: String?,
        byID: inout [String: GoatBotActiveWorkItem],
        order: inout [String]
    ) {
        for taskObj in tasks ?? [] {
            guard let tid = nonEmpty(taskObj["taskId"]) ?? nonEmpty(taskObj["id"]) else { continue }
            let workerObj = taskObj["worker"] as? [String: Any]
            let wThread = nonEmpty(taskObj["workerThreadId"]) ?? nonEmpty(workerObj?["threadId"]) ?? nonEmpty(taskObj["threadId"])
            let wEnv = nonEmpty(taskObj["environmentId"]) ?? nonEmpty(workerObj?["environmentId"])
            let status = (taskObj["status"] as? String) ?? "running"
            updateActiveWork(
                id: tid, title: nonEmpty(taskObj["title"]), threadID: wThread, machineID: wEnv,
                defaultMachineID: defaultMachineID, status: status, byID: &byID, order: &order
            )
        }
    }

    static func recordTaskLifecycleEntry(
        tag: String,
        entry: [String: Any],
        defaultMachineID: String?,
        byID: inout [String: GoatBotActiveWorkItem],
        order: inout [String]
    ) {
        guard let tid = nonEmpty(entry["taskId"]) ?? nonEmpty(entry["id"]) else { return }
        let workerObj = entry["worker"] as? [String: Any]
        let wThread = nonEmpty(entry["workerThreadId"]) ?? nonEmpty(workerObj?["threadId"]) ?? nonEmpty(entry["threadId"])
        let wEnv = nonEmpty(entry["environmentId"]) ?? nonEmpty(workerObj?["environmentId"])
        let defaultStatus: String = switch tag {
        case "task.completed": "completed"
        case "task.failed": "failed"
        case "task.cancelled", "task.stopped": "cancelled"
        case "task.started", "task.progress": "running"
        default: ""
        }
        let status = nonEmpty(entry["status"]) ?? defaultStatus
        updateActiveWork(
            id: tid, title: nonEmpty(entry["title"]) ?? nonEmpty(entry["summary"]),
            threadID: wThread, machineID: wEnv, defaultMachineID: defaultMachineID,
            status: status, byID: &byID, order: &order
        )
    }

    static func correlateUserReadReceipts(
        rows: inout [GoatBotChatRow],
        rowRunIDByRowID: [String: String],
        unacceptedUserRowIDs: Set<String>
    ) {
        sanitizeBotRows(&rows)
        var botAtByRunID: [String: Date] = [:]
        var latestSubsequentNonProactiveBotAt: Date?
        for idx in rows.indices.reversed() {
            let row = rows[idx]
            if row.kind == .bot {
                if let rid = rowRunIDByRowID[row.id] {
                    botAtByRunID[rid] = row.createdAt
                }
                if !row.isProactive {
                    latestSubsequentNonProactiveBotAt = row.createdAt
                }
            } else if row.kind == .user, row.delivery == .sent, !unacceptedUserRowIDs.contains(row.id) {
                let correlatedAt: Date? = if let rid = rowRunIDByRowID[row.id] {
                    botAtByRunID[rid]
                } else {
                    latestSubsequentNonProactiveBotAt
                }
                if let correlatedAt {
                    rows[idx].delivery = .read(at: correlatedAt)
                }
            }
        }
    }

    /// Strips leaked `<USER_REQUEST>` / `<ADDITIONAL_METADATA>` / `<remote_reports>` protocol blocks from
    /// emitted `.bot` rows and removes any `.bot` row that becomes empty or suppressed (including streaming
    /// `NO_REPLY` / `[SILENT]` / fenced prefixes) BEFORE read-receipt correlation runs.
    private static func sanitizeBotRows(_ rows: inout [GoatBotChatRow]) {
        var cleaned: [GoatBotChatRow] = []
        cleaned.reserveCapacity(rows.count)
        for var row in rows {
            if row.kind == .bot {
                if row.isStreaming {
                    if isSuppressedStreamingBotText(row.text) { continue }
                } else {
                    if isPlaceholder(row.text) { continue }
                }
                let sanitized = sanitizeBotReplyText(row.text)
                if sanitized.isEmpty || (row.isStreaming ? isSuppressedStreamingBotText(sanitized) : isPlaceholder(sanitized)) {
                    continue
                }
                if sanitized != row.text { row.text = sanitized }
            }
            cleaned.append(row)
        }
        rows = cleaned
    }
}
