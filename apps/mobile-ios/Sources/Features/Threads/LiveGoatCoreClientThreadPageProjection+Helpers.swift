import Foundation

extension LiveGoatCoreClientProjections {
    static func formatResolvedQuestionSummary(
        entry: [String: Any],
        ask: ThreadAskRequestCard?,
        outcome: String
    ) -> String {
        if let answersMap = entry["answers"] as? [String: Any], !answersMap.isEmpty {
            var lines: [String] = []
            if let ask, !ask.questions.isEmpty {
                for q in ask.questions {
                    guard let rawVal = answersMap[q.id], let formatted = formatAnswerValue(rawVal, options: q.options) else {
                        continue
                    }
                    let prefix = q.question.trimmingCharacters(in: .whitespacesAndNewlines)
                    lines.append(prefix.isEmpty ? formatted : "\(prefix): \(formatted)")
                }
            }
            if lines.isEmpty {
                for key in answersMap.keys.sorted() {
                    if let formatted = formatAnswerValue(answersMap[key], options: []) {
                        lines.append("\(key): \(formatted)")
                    }
                }
            }
            if !lines.isEmpty {
                return lines.joined(separator: "\n")
            }
        }
        if let text = (entry["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty {
            return text
        }
        if let optionID = (entry["optionId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !optionID.isEmpty {
            return optionID
        }
        switch outcome {
        case "cancel", "cancelled", "withdrawn", "expired": return "Dismissed"
        default: return "Answered"
        }
    }

    static func formatAnswerValue(_ raw: Any?, options: [ThreadUserInputOption]) -> String? {
        func displayLabel(for value: String) -> String {
            let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
            if let match = options.first(where: { $0.submitValue == trimmed || $0.label == trimmed }) {
                return match.label
            }
            return trimmed
        }
        if let str = raw as? String {
            let text = displayLabel(for: str)
            return text.isEmpty ? nil : text
        }
        if let arr = raw as? [String] {
            let joined = arr.map(displayLabel).filter { !$0.isEmpty }.joined(separator: ", ")
            return joined.isEmpty ? nil : joined
        }
        if let arr = raw as? [Any] {
            let strings = arr.compactMap { $0 as? String }.map(displayLabel).filter { !$0.isEmpty }
            return strings.isEmpty ? nil : strings.joined(separator: ", ")
        }
        if let obj = raw as? [String: Any], let nested = obj["answers"] {
            return formatAnswerValue(nested, options: options)
        }
        return nil
    }

    static func parseDates(_ entry: [String: Any]) -> (createdAt: Date?, updatedAt: Date?) {
        let created = parseSingleDate(entry, keys: ["createdAtMs", "created_at_ms", "at", "createdAt", "startedAt", "timestamp"])
        let updated = parseSingleDate(entry, keys: ["updatedAtMs", "updated_at_ms", "updatedAt", "completedAt"])
        return (created, updated ?? created)
    }

    static func parseSingleDate(_ entry: [String: Any], keys: [String]) -> Date? {
        for key in keys {
            if let ms = uint64Value(entry[key]), ms > 0 {
                return Date(timeIntervalSince1970: Double(ms) / 1000.0)
            }
            if let str = entry[key] as? String, let date = ThreadRFC3339Parser.parseDate(str) {
                return date
            }
        }
        return nil
    }

    /// Extracts host-advertised provider slash commands (`slashCommands`) when carried on a thread page
    /// or `thread.created`/`thread.changed` metadata entry, preserving host order.
    static func extractProviderSlashCommands(
        from root: [String: Any]?,
        lines: [[String: Any]] = []
    ) -> [ComposerProviderSlashCommand] {
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let rawList: [[String: Any]]? = (pageObj?["slashCommands"] as? [[String: Any]])
            ?? (root?["slashCommands"] as? [[String: Any]])
            ?? lines.lazy.reversed().compactMap { entry -> [[String: Any]]? in
                (entry["slashCommands"] as? [[String: Any]])
                    ?? ((entry["provider"] as? [String: Any])?["slashCommands"] as? [[String: Any]])
            }.first
        guard let rawList, !rawList.isEmpty else { return [] }
        var seen = Set<String>()
        var result: [ComposerProviderSlashCommand] = []
        result.reserveCapacity(rawList.count)
        for item in rawList {
            let rawName = ((item["name"] as? String) ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let name = rawName.hasPrefix("/") ? String(rawName.dropFirst()) : rawName
            guard !name.isEmpty, seen.insert(name).inserted else { continue }
            let desc = ((item["description"] as? String)
                ?? ((item["input"] as? [String: Any])?["hint"] as? String)
                ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            result.append(ComposerProviderSlashCommand(name: name, description: desc))
        }
        return result
    }

    static func approvalTitle(for rawKind: String?, fallback: String?) -> String {
        switch (rawKind ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "command", "exec", "shell", "command_execution": return "Run a command"
        case "file", "file-change", "file_change", "edit": return "Edit files"
        case "file-read", "file_read", "read": return "Read files"
        case "network", "web": return "Network access"
        case "mcp", "mcp-elicitation", "mcp_elicitation", "tool", "dynamic_tool": return "Use a tool"
        case "permission": return "Permission required"
        default:
            return fallback?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? "Approval required"
        }
    }

    /// Extracts ordered pre-fork ancestor log lines from `HostFrame::Page.inheritedHistory.segments` (`P0-10`).
    static func extractInheritedHistoryLines(from pageObj: [String: Any]?, root: [String: Any]?) -> [[String: Any]] {
        let inheritedObj = (pageObj?["inheritedHistory"] as? [String: Any])
            ?? (root?["inheritedHistory"] as? [String: Any])
        guard let segments = inheritedObj?["segments"] as? [[String: Any]], !segments.isEmpty else {
            return []
        }
        var out: [[String: Any]] = []
        for segment in segments {
            let contextLines = sortedEntriesBySeqAscending((segment["contextLines"] as? [[String: Any]]) ?? [])
            let segLines = sortedEntriesBySeqAscending((segment["lines"] as? [[String: Any]]) ?? [])
            out.append(contentsOf: contextLines)
            out.append(contentsOf: segLines)
        }
        return out
    }

    static func extractInheritedHistoryLines(fromSegments segments: [[String: Any]]) -> [[String: Any]] {
        guard !segments.isEmpty else { return [] }
        var out: [[String: Any]] = []
        for segment in segments {
            let contextLines = sortedEntriesBySeqAscending((segment["contextLines"] as? [[String: Any]]) ?? [])
            let segLines = sortedEntriesBySeqAscending((segment["lines"] as? [[String: Any]]) ?? [])
            out.append(contentsOf: contextLines)
            out.append(contentsOf: segLines)
        }
        return out
    }

    static func collectContextRecordsByInputID(from rawEntries: [[String: Any]]) -> [String: [[String: Any]]] {
        var map: [String: [[String: Any]]] = [:]
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            guard tag == "input.accepted",
                  let records = entry["contextRecords"] as? [[String: Any]], !records.isEmpty,
                  let inputID = ((entry["inputId"] as? String) ?? (entry["id"] as? String))?
                    .trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty else { continue }
            map[inputID] = records
        }
        return map
    }

    static func parseUserInputQuestions(_ rawList: [[String: Any]]?) -> [ThreadUserInputQuestion] {
        guard let rawList else { return [] }
        return rawList.enumerated().compactMap { index, qObj in
            let qID = (qObj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? "q-\(index)"
            let qText = (qObj["question"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (qObj["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? ""
            guard !qText.isEmpty else { return nil }
            let header = (qObj["header"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let options: [ThreadUserInputOption] = ((qObj["options"] as? [[String: Any]]) ?? []).compactMap { opt in
                let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? ""
                guard !label.isEmpty else { return nil }
                let value = (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                let desc = (opt["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                return ThreadUserInputOption(label: label, value: value, description: desc)
            }
            return ThreadUserInputQuestion(
                id: qID,
                header: header,
                question: qText,
                options: options,
                multiSelect: (qObj["multiSelect"] as? Bool) ?? false,
                allowCustomAnswer: (qObj["allowCustomAnswer"] as? Bool) ?? (qObj["allowsCustomAnswer"] as? Bool) ?? true,
                required: (qObj["required"] as? Bool) ?? true
            )
        }
    }

    struct InputAttribution: Sendable, Equatable {
        let isNonHuman: Bool
        let attribution: ThreadInputAttribution?
        let scheduledTaskId: String?
    }

    /// Stably sorts raw log lines by ascending `seq`, preserving original order for ties or unsequenced lines.
    static func sortedEntriesBySeqAscending(_ rawEntries: [[String: Any]]) -> [[String: Any]] {
        guard rawEntries.count > 1 else { return rawEntries }
        var alreadySorted = true
        var lastSeq: UInt64 = 0
        var sawUnsequenced = false
        for entry in rawEntries {
            if let seq = uint64Value(entry["seq"]) {
                if sawUnsequenced || seq < lastSeq {
                    alreadySorted = false
                    break
                }
                lastSeq = seq
            } else {
                sawUnsequenced = true
            }
        }
        if alreadySorted { return rawEntries }
        let indexed = rawEntries.enumerated().map { (offset: $0.offset, seq: uint64Value($0.element["seq"]), entry: $0.element) }
        return indexed.sorted { lhs, rhs in
            switch (lhs.seq, rhs.seq) {
            case (let l?, let r?):
                return l != r ? l < r : lhs.offset < rhs.offset
            case (_?, nil):
                return true
            case (nil, _?):
                return false
            case (nil, nil):
                return lhs.offset < rhs.offset
            }
        }.map(\.entry)
    }

    private static let humanInputFromKinds: Set<String> = ["user", "slack", "discord", "telegram", "sidecar"]

    static func collectInputAttributions(from rawEntries: [[String: Any]]) -> [String: InputAttribution] {
        var map: [String: InputAttribution] = [:]
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            guard tag == "input.accepted" else { continue }
            let resolved = resolveInputAttribution(entry: entry, inherited: nil)
            let attr = InputAttribution(
                isNonHuman: resolved.role == .system,
                attribution: resolved.attribution,
                scheduledTaskId: resolved.scheduledTaskId
            )
            if let inputID = (entry["inputId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                map[inputID] = attr
            }
            if let id = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                map[id] = attr
            }
        }
        return map
    }

    static func collectInputAttachments(from rawEntries: [[String: Any]]) -> [String: [ThreadMessageAttachment]] {
        var map: [String: [ThreadMessageAttachment]] = [:]
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            guard tag == "input.accepted" else { continue }
            let decoded = decodeMessageAttachments(entry["attachments"])
            guard !decoded.isEmpty else { continue }
            if let inputID = (entry["inputId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                map[inputID] = decoded
            }
            if let id = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                map[id] = decoded
            }
        }
        return map
    }

    static func isNonHumanInput(_ entry: [String: Any]) -> Bool {
        let createdBy = ((entry["createdBy"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let creationSource = ((entry["creationSource"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let text = ((entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)

        // `<remote_reports>` frames are always host-generated remote reports.
        if text.hasPrefix("<remote_reports>") {
            return true
        }
        if createdBy == "system" || createdBy == "agent" || createdBy == "t3code" || createdBy == "automation" {
            return true
        }
        if creationSource == "mcp" {
            return true
        }
        if let fromObj = entry["from"] as? [String: Any],
           let fromKind = (fromObj["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        {
            if fromKind == "child"
                || fromKind == "system"
                || fromKind == "automation"
                || fromKind == "schedule"
                || fromKind == "scheduled_task"
                || fromKind == "routine"
                || fromKind == "gate_script"
            {
                return true
            }
        }
        if let senderThread = (entry["senderThreadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !senderThread.isEmpty
        {
            return true
        }
        // Keep human-pasted `[GOAT: ...]` text as user messages when `createdBy == "user"` (or human channel `from.kind`)
        // and `creationSource != "provider"` (matching RN `mobileInternalTurnNotice.ts:488`).
        let fromKind = ((entry["from"] as? [String: Any])?["kind"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased() ?? ""
        if (createdBy == "user" || (createdBy.isEmpty && humanInputFromKinds.contains(fromKind))) && creationSource != "provider" {
            return false
        }
        if ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(text) {
            return true
        }
        return false
    }

    static func extractScheduledTaskId(from entry: [String: Any]) -> String? {
        let taskIDKeys = ["scheduledTaskId", "scheduled_task_id", "routineId", "routine_id"]
        for key in taskIDKeys {
            if let value = (entry[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                return value
            }
        }
        let nestedContainers: [(key: String, allowBareID: Bool)] = [
            ("from", false),
            ("context", false),
            ("metadata", false),
            ("input", false),
            ("schedule", true),
            ("automation", true),
            ("routine", true),
        ]
        for (containerKey, allowBareID) in nestedContainers {
            if let container = entry[containerKey] as? [String: Any] {
                for key in taskIDKeys {
                    if let value = (container[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                        return value
                    }
                }
                if allowBareID,
                   let value = (container["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                    return value
                }
            }
        }
        for idKey in ["messageId", "inputId", "id"] {
            if let legacy = ThreadAutomationMessageClassifier.legacyScheduledTaskId(from: entry[idKey] as? String) {
                return legacy
            }
        }
        return nil
    }

    static func resolveInputAttribution(
        entry: [String: Any],
        inherited: InputAttribution?
    ) -> (role: ThreadMessageRole, attribution: ThreadInputAttribution?, scheduledTaskId: String?) {
        let createdBy = ((entry["createdBy"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let creationSource = ((entry["creationSource"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let fromKind = (((entry["from"] as? [String: Any])?["kind"] as? String) ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
        let senderThread = ((entry["senderThreadId"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let text = ((entry["text"] as? String) ?? extractLineBody(entry))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let scheduledTaskId = extractScheduledTaskId(from: entry) ?? inherited?.scheduledTaskId

        let isExplicitHuman = (createdBy == "user" && creationSource != "provider")
            || (createdBy.isEmpty && humanInputFromKinds.contains(fromKind) && creationSource != "provider")
            || (inherited?.attribution == .human && createdBy.isEmpty && fromKind.isEmpty && creationSource != "mcp" && senderThread.isEmpty)

        // 1. Explicit `scheduledTaskId`, `createdBy == "automation"`, automation/routine source kind,
        //    or legacy/replayed automation & gate-script prompt (when not explicitly human-authored).
        if scheduledTaskId != nil
            || inherited?.attribution == .automation
            || createdBy == "automation"
            || fromKind == "automation"
            || fromKind == "schedule"
            || fromKind == "scheduled_task"
            || fromKind == "routine"
            || fromKind == "gate_script"
            || creationSource == "automation"
            || creationSource == "schedule"
            || creationSource == "scheduled_task"
            || creationSource == "routine"
        {
            return (.user, .automation, scheduledTaskId)
        }
        let isAgentOrCrossThread = inherited?.attribution == .agent
            || createdBy == "agent"
            || creationSource == "mcp"
            || fromKind == "child"
            || !senderThread.isEmpty
        if !isExplicitHuman
            && !isAgentOrCrossThread
            && createdBy != "user"
            && !humanInputFromKinds.contains(fromKind)
            && inherited?.attribution != .human,
           ThreadAutomationMessageClassifier.matchesLegacyAutomationText(text)
        {
            return (.user, .automation, nil)
        }

        // 2. Agent-originated prompts keep `.system` role (preserving existing internal delivery /
        //    `<remote_reports>` / `LiveTF3MediaAndAlignmentTests` invariants) while carrying `.agent`
        //    attribution so plain agent prompts fold cleanly into left-aligned internal delivery cards.
        if inherited?.attribution == .agent
            || createdBy == "agent"
            || creationSource == "mcp"
            || fromKind == "child"
            || !senderThread.isEmpty
        {
            return (.system, .agent, nil)
        }

        // 3. System / host-generated envelopes (`PR watch`, `Board wake`, `<remote_reports>`, `[GOAT: ...]`).
        //    `<remote_reports>` always renders as a report card; other host envelopes never hijack an
        //    echoed `user_message` whose originating `input.accepted` was explicitly human.
        if text.hasPrefix("<remote_reports>") {
            return (.system, nil, nil)
        }
        if !isExplicitHuman && (inherited?.isNonHuman == true || isNonHumanInput(entry)) {
            return (.system, nil, nil)
        }

        // 4. Genuine human message.
        return (.user, .human, nil)
    }

    static func resolveInputRole(entry: [String: Any], inherited: InputAttribution?) -> ThreadMessageRole {
        resolveInputAttribution(entry: entry, inherited: inherited).role
    }

    static func collectCompletedAssistantTextsByRun(from rawEntries: [[String: Any]]) -> [String: [String]] {
        var byRun: [String: [String]] = [:]
        var activeRunID: String?
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "run.started",
               let rid = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                activeRunID = rid
            } else if tag == "run.finished" {
                let rid = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                if rid == nil || activeRunID == nil || activeRunID == rid {
                    activeRunID = nil
                }
            } else if tag == "item.completed",
                      let nested = entry["item"] as? [String: Any],
                      ((nested["type"] as? String) ?? "").lowercased() == "assistant_message",
                      let text = (nested["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty,
                      let rid = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                        ?? (nested["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                        ?? activeRunID
            {
                byRun[rid, default: []].append(text)
            }
        }
        return byRun
    }

    /// Projects a `user.notified` log line with exact RN parity (`threadProjection.ts:1645-1671`):
    /// host notices (`kind == "notice"` or `source == "watchdog"|"routine"`) map to `.system`,
    /// session results/acks map to `.assistant`, and same-run duplicates of an existing completed
    /// `assistant_message` are suppressed so they never duplicate or pin out of order. NEVER `.user`.
    static func resolveLatestReadUserRowID(rows: [WireFeedReadReceiptRow]) -> String? {
        MobileWireFeedBridge.resolveLatestReadUserRowID(rows: rows)
    }

    static func projectUserNotifiedEntry(
        _ entry: [String: Any],
        index: Int,
        runID: String?,
        createdAt: Date?,
        updatedAt: Date?,
        completedAssistantTextsByRun: [String: [String]]
    ) -> ThreadMessageItem? {
        let text = extractLineBody(entry)
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !MobileWireFeedBridge.isNoReplySuppressed(trimmed) else { return nil }
        let classified = MobileWireFeedBridge.classifyLogLine(entry: entry)
        guard !classified.suppressedPlaceholder else { return nil }
        let isHostNotice = classified.role == "system"
        if !isHostNotice, let runID, let runReplies = completedAssistantTextsByRun[runID] {
            if runReplies.contains(where: { $0 == trimmed || $0.hasPrefix(trimmed) || trimmed.hasPrefix($0) }) {
                return nil
            }
        }
        let id = (entry["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? uint64Value(entry["seq"]).map { "user-notified-\($0)" }
            ?? "user-notified-\(index)"
        let role: ThreadMessageRole = isHostNotice ? .system : .assistant
        return ThreadMessageItem(
            id: id,
            role: role,
            authorLabel: isHostNotice ? "System" : "GOAT",
            body: text,
            timestampLabel: "",
            isStreaming: false,
            createdAt: createdAt,
            updatedAt: updatedAt ?? createdAt
        )
    }

    static func mapKnownMessageRole(
        typeTag: String,
        entry: [String: Any],
        inheritedAttribution: InputAttribution?
    ) -> ThreadMessageRole? {
        switch typeTag {
        case "input.accepted", "user_message", "user":
            return resolveInputRole(entry: entry, inherited: inheritedAttribution)
        case "assistant_message", "assistant", "proposed_plan":
            return .assistant
        case "tool", "tool_call", "command_execution", "dynamic_tool":
            return .tool
        case "system", "system_notice", "status", "error":
            return .system
        default:
            if typeTag.contains("approval") || typeTag.contains("permission")
                || typeTag.contains("question") || typeTag.contains("decision")
            {
                return .assistant
            }
            return nil
        }
    }

    static func extractLineBody(_ entry: [String: Any]) -> String {
        for key in ["text", "body", "content", "summary", "message"] {
            if let str = entry[key] as? String, !str.isEmpty { return str }
        }
        if let payload = entry["payload"] as? [String: Any] {
            for key in ["text", "summary", "prompt"] {
                if let str = payload[key] as? String, !str.isEmpty { return str }
            }
        }
        return ""
    }

    static func parseInlineApproval(_ entry: [String: Any], typeTag: String) -> ThreadInlineApprovalCard? {
        let reqKind = (entry["kind"] as? String ?? "").lowercased()
        let isRequestOpened = (typeTag == "request.opened" || typeTag == "request_opened")
        // Only `approval` and `signin` open an inline approval card; `secret`, `handoff`, `resend`,
        // `usage_limit`, `question`, and `decision` are distinct RequestKinds (`P1-07`).
        let isRequestApproval = isRequestOpened && (reqKind == "approval" || reqKind == "signin")
        guard typeTag.contains("approval") || typeTag.contains("permission") || isRequestApproval else {
            return nil
        }
        let requestID = (entry["requestId"] as? String) ?? (entry["id"] as? String) ?? ""
        guard !requestID.isEmpty else { return nil }
        let itemObj = entry["item"] as? [String: Any]
        let approvalObj = entry["approval"] as? [String: Any]
        let approvalKind = (itemObj?["requestKind"] as? String)
            ?? (approvalObj?["kind"] as? String)
            ?? (entry["requestKind"] as? String)
            ?? reqKind
        // `codex-hooks` is a non-approvable trust notice (`turn_item/types.rs:210-214`).
        let normalizedKind = approvalKind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if normalizedKind == "codex-hooks" || normalizedKind == "codex_hooks" {
            return nil
        }
        let fallbackTitle = (entry["summary"] as? String) ?? (entry["title"] as? String) ?? (itemObj?["title"] as? String)
        let title = approvalTitle(for: approvalKind, fallback: fallbackTitle)
        let summary = (itemObj?["prompt"] as? String)
            ?? (approvalObj?["prompt"] as? String)
            ?? (entry["context"] as? String)
            ?? (entry["summary"] as? String)
            ?? extractLineBody(entry)
        return ThreadInlineApprovalCard(
            decisionID: requestID,
            title: title,
            summary: summary.isEmpty ? title : summary,
            requiresBiometricApproval: false,
            resolutionLabel: entry["resolution"] as? String
        )
    }

    static func parseAskRequest(_ entry: [String: Any], typeTag: String) -> ThreadAskRequestCard? {
        let reqKind = (entry["kind"] as? String ?? "").lowercased()
        let isRequestAsk = (typeTag == "request.opened" || typeTag == "request_opened")
            && (reqKind == "question" || reqKind == "decision")
        guard typeTag.contains("question") || typeTag.contains("user_input") || typeTag.contains("decision") || isRequestAsk else {
            return nil
        }
        let requestID = (entry["requestId"] as? String) ?? (entry["id"] as? String) ?? ""
        guard !requestID.isEmpty else { return nil }
        if reqKind == "decision" {
            let decisionOptions: [ThreadUserInputOption] = ((entry["options"] as? [[String: Any]]) ?? []).compactMap { opt in
                let optID = (opt["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? optID
                    ?? ""
                guard !label.isEmpty else { return nil }
                let desc = (opt["consequence"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (opt["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                return ThreadUserInputOption(label: label, value: optID ?? label, description: desc)
            }
            let summary = (entry["summary"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (entry["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            let context = (entry["context"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            let header = (summary != nil && context != nil && summary != context) ? (summary ?? "") : ""
            let questionText = context ?? summary ?? extractLineBody(entry).trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? "Decision required"
            return ThreadAskRequestCard(
                decisionID: requestID,
                questions: [ThreadUserInputQuestion(
                    id: "goat2:decision",
                    header: header,
                    question: questionText,
                    options: decisionOptions,
                    multiSelect: false,
                    allowCustomAnswer: (entry["allowCustomAnswer"] as? Bool) ?? true,
                    required: true
                )],
                dismissible: (entry["dismissible"] as? Bool) ?? true,
                canRespond: (entry["canRespond"] as? Bool) ?? true,
                answeredText: entry["answeredText"] as? String
            )
        }
        let rawQuestions = ((entry["item"] as? [String: Any])?["questions"] as? [[String: Any]])
            ?? (entry["restartQuestions"] as? [[String: Any]])
            ?? ((entry["pending"] as? [String: Any])?["questions"] as? [[String: Any]])
            ?? (entry["questions"] as? [[String: Any]])
        let structured = parseUserInputQuestions(rawQuestions)
        if !structured.isEmpty {
            return ThreadAskRequestCard(
                decisionID: requestID, questions: structured,
                dismissible: (entry["dismissible"] as? Bool) ?? true,
                canRespond: (entry["canRespond"] as? Bool) ?? true,
                answeredText: entry["answeredText"] as? String
            )
        }
        let question = (entry["question"] as? String) ?? extractLineBody(entry)
        let options: [String] = (entry["options"] as? [String])
            ?? (entry["options"] as? [[String: Any]])?.compactMap { opt in
                (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (opt["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            } ?? []
        return ThreadAskRequestCard(
            decisionID: requestID, question: question.isEmpty ? "Host requested input" : question,
            options: options, allowCustomAnswer: (entry["allowCustomAnswer"] as? Bool) ?? true,
            answeredText: entry["answeredText"] as? String
        )
    }

    static func isRicherAskCard(incoming: ThreadAskRequestCard, existing: ThreadAskRequestCard?) -> Bool {
        guard let existing else { return true }
        if incoming.questions.count != existing.questions.count { return incoming.questions.count > existing.questions.count }
        let inOpts = incoming.questions.reduce(0) { $0 + $1.options.count }
        let exOpts = existing.questions.reduce(0) { $0 + $1.options.count }
        if inOpts != exOpts { return inOpts > exOpts }
        let exPlaceholder = existing.questions.count == 1 && existing.questions[0].id == existing.decisionID && existing.questions[0].options.isEmpty
        let inSpecific = incoming.questions.first.map { $0.id != incoming.decisionID || !$0.options.isEmpty || !$0.header.isEmpty } ?? false
        return exPlaceholder && inSpecific
    }
}


private extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
