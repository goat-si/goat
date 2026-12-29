import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension LiveGoatCoreClientProjections {
    struct InputAttribution: Sendable, Equatable {
        let isNonHuman: Bool; let attribution: ThreadInputAttribution?; let scheduledTaskId: String?
        /// The thread the host logged as the sender (`senderThreadId`).
        var senderThreadID: String?
    }

    static func formatResolvedQuestionSummary(entry: [String: Any], ask: ThreadAskRequestCard?, outcome: String) -> String {
        if let answersMap = entry["answers"] as? [String: Any], !answersMap.isEmpty {
            var lines = (ask?.questions ?? []).compactMap { q -> String? in
                formatAnswerValue(answersMap[q.id], options: q.options).map { formatted in
                    let p = q.question.trimmingCharacters(in: .whitespacesAndNewlines)
                    return p.isEmpty ? formatted : "\(p): \(formatted)"
                }
            }
            if lines.isEmpty { lines = answersMap.keys.sorted().compactMap { k in formatAnswerValue(answersMap[k], options: []).map { "\(k): \($0)" } } }
            if !lines.isEmpty { return lines.joined(separator: "\n") }
        }
        if let text = (entry["text"] as? String)?.helperTrimmedNonEmpty { return text }
        if let summary = (entry["resolvedAnswerSummary"] as? String)?.helperTrimmedNonEmpty { return summary }
        if let optionID = (entry["optionId"] as? String)?.helperTrimmedNonEmpty { return optionID }
        return ["cancel", "cancelled", "withdrawn", "expired"].contains(outcome) ? "Dismissed" : "Answered"
    }

    static func formatAnswerValue(_ raw: Any?, options: [ThreadUserInputOption]) -> String? {
        func label(_ v: String) -> String {
            let t = v.trimmingCharacters(in: .whitespacesAndNewlines)
            return options.first(where: { $0.submitValue == t || $0.label == t })?.label ?? t
        }
        if let s = raw as? String { return label(s).helperTrimmedNonEmpty }
        if let a = raw as? [String] { return a.map(label).filter { !$0.isEmpty }.joined(separator: ", ").helperTrimmedNonEmpty }
        if let a = raw as? [Any] { return a.compactMap { $0 as? String }.map(label).filter { !$0.isEmpty }.joined(separator: ", ").helperTrimmedNonEmpty }
        if let o = raw as? [String: Any], let n = o["answers"] { return formatAnswerValue(n, options: options) }
        return nil
    }

    static func parseDates(_ entry: [String: Any]) -> (createdAt: Date?, updatedAt: Date?) {
        let c = parseSingleDate(entry, keys: ["createdAtMs", "created_at_ms", "at", "createdAt", "startedAt", "timestamp"])
        let u = parseSingleDate(entry, keys: ["updatedAtMs", "updated_at_ms", "updatedAt", "completedAt"])
        return (c, u ?? c)
    }

    static func parseSingleDate(_ entry: [String: Any], keys: [String]) -> Date? {
        for key in keys {
            if let ms = uint64Value(entry[key]), ms > 0 { return Date(timeIntervalSince1970: Double(ms) / 1000.0) }
            if let str = entry[key] as? String, let d = ThreadRFC3339Parser.parseDate(str) { return d }
        }
        return nil
    }

    static func extractProviderSlashCommands(from root: [String: Any]?, lines: [[String: Any]] = []) -> [ComposerProviderSlashCommand] {
        let page = (root?["page"] as? [String: Any]) ?? root
        let rawList: [[String: Any]]? = (page?["slashCommands"] as? [[String: Any]]) ?? (root?["slashCommands"] as? [[String: Any]])
            ?? lines.lazy.reversed().compactMap { ($0["slashCommands"] as? [[String: Any]]) ?? (($0["provider"] as? [String: Any])?["slashCommands"] as? [[String: Any]]) }.first
        var seen = Set<String>()
        return (rawList ?? []).compactMap { item in
            let raw = ((item["name"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let name = raw.hasPrefix("/") ? String(raw.dropFirst()) : raw
            guard !name.isEmpty, seen.insert(name).inserted else { return nil }
            let desc = ((item["description"] as? String) ?? ((item["input"] as? [String: Any])?["hint"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return ComposerProviderSlashCommand(name: name, description: desc)
        }
    }

    static func approvalTitle(for rawKind: String?, fallback: String?) -> String {
        switch (rawKind ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "command", "exec", "shell", "command_execution": "Run a command"
        case "file", "file-change", "file_change", "edit": "Edit files"
        case "file-read", "file_read", "read": "Read files"
        case "network", "web": "Network access"
        case "mcp", "mcp-elicitation", "mcp_elicitation", "tool", "dynamic_tool": "Use a tool"
        case "permission": "Permission required"
        default: fallback?.helperTrimmedNonEmpty ?? "Approval required"
        }
    }

    /// The titles and the summary above stay English in the card, which is compared and matched by its words.
    static func shownApprovalText(_ text: String, locale: Locale? = nil) -> String {
        switch text {
        case "Run a command": GoatL10n.sourceText("Run a command", locale: locale)
        case "Edit files": GoatL10n.sourceText("Edit files", locale: locale)
        case "Read files": GoatL10n.sourceText("Read files", locale: locale)
        case "Network access": GoatL10n.sourceText("Network access", locale: locale)
        case "Use a tool": GoatL10n.sourceText("Use a tool", locale: locale)
        case "Permission required": GoatL10n.sourceText("Permission required", locale: locale)
        case "Approval required": GoatL10n.sourceText("Approval required", locale: locale)
        default: text
        }
    }

    static func extractInheritedHistoryLines(from pageObj: [String: Any]?, root: [String: Any]?) -> [[String: Any]] {
        let inherited = (pageObj?["inheritedHistory"] as? [String: Any]) ?? (root?["inheritedHistory"] as? [String: Any])
        return extractInheritedHistoryLines(fromSegments: (inherited?["segments"] as? [[String: Any]]) ?? [])
    }

    static func extractInheritedHistoryLines(fromSegments segments: [[String: Any]]) -> [[String: Any]] {
        withoutOpenRequests(segments.flatMap { sortedEntriesBySeqAscending(($0["contextLines"] as? [[String: Any]]) ?? []) + sortedEntriesBySeqAscending(($0["lines"] as? [[String: Any]]) ?? []) })
    }

    /// A request the parent thread still waits on belongs to the parent. The fork has no such request, so it does not ask.
    /// A settled one stays as history.
    private static func withoutOpenRequests(_ lines: [[String: Any]]) -> [[String: Any]] {
        func text(_ value: Any?) -> String? { (value as? String)?.helperTrimmedNonEmpty }
        func type(_ line: [String: Any]) -> String { ((line["type"] as? String) ?? "").lowercased() }
        var settled: Set<String> = [], openItems: Set<String> = [], open: Set<String> = []
        for line in lines where ["request.resolved", "request_resolved"].contains(type(line)) {
            if let id = text(line["requestId"]) { settled.insert(id) }
        }
        for line in lines where ["request.opened", "request_opened"].contains(type(line)) {
            guard let id = text(line["requestId"]) ?? text(line["id"]), !settled.contains(id) else { continue }
            open.insert(id)
            if let item = text(line["itemId"]) ?? text((line["item"] as? [String: Any])?["id"]) { openItems.insert(item) }
        }
        return lines.filter { line in
            if ["request.opened", "request_opened"].contains(type(line)) {
                return (text(line["requestId"]) ?? text(line["id"])).map { !open.contains($0) } ?? true
            }
            guard let item = line["item"] as? [String: Any],
                  ["approval_request", "user_input_request", "secret_request", "human_handoff"].contains(type(item)) else { return true }
            let ids = [text(item["requestId"]), text(line["requestId"]), text(item["id"])].compactMap { $0 }
            if ids.contains(where: { open.contains($0) || openItems.contains($0) }) { return false }
            // Without a request line the item speaks for itself.
            return ids.contains(where: settled.contains) || !["pending", "waiting", "running", "in_progress", "open"].contains(text(item["status"]) ?? "")
        }
    }

    static func collectContextRecordsByInputID(from rawEntries: [[String: Any]]) -> [String: [[String: Any]]] {
        var map: [String: [[String: Any]]] = [:]
        for entry in rawEntries where ((entry["type"] as? String) ?? "").lowercased() == "input.accepted" {
            if let records = entry["contextRecords"] as? [[String: Any]], !records.isEmpty,
               let id = (entry["inputId"] as? String)?.helperTrimmedNonEmpty ?? (entry["id"] as? String)?.helperTrimmedNonEmpty { map[id] = records }
        }
        return map
    }

    static func parseUserInputQuestions(_ rawList: [[String: Any]]?) -> [ThreadUserInputQuestion] {
        (rawList ?? []).enumerated().compactMap { idx, q in
            guard let text = (q["question"] as? String)?.helperTrimmedNonEmpty ?? (q["prompt"] as? String)?.helperTrimmedNonEmpty else { return nil }
            let opts: [ThreadUserInputOption] = ((q["options"] as? [[String: Any]]) ?? []).compactMap { o in
                guard let lbl = (o["label"] as? String)?.helperTrimmedNonEmpty ?? (o["value"] as? String)?.helperTrimmedNonEmpty else { return nil }
                // The preview is markdown: kept as sent, so indented code stays indented.
                let preview = (o["preview"] as? String).flatMap { $0.helperTrimmedNonEmpty == nil ? nil : $0 }
                return ThreadUserInputOption(label: lbl, value: (o["value"] as? String)?.helperTrimmedNonEmpty, description: (o["description"] as? String)?.helperTrimmedNonEmpty, preview: preview)
            }
            return ThreadUserInputQuestion(
                id: (q["id"] as? String)?.helperTrimmedNonEmpty ?? "q-\(idx)",
                header: (q["header"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "",
                question: text, options: opts, multiSelect: (q["multiSelect"] as? Bool) ?? false,
                allowCustomAnswer: (q["allowCustomAnswer"] as? Bool) ?? (q["allowsCustomAnswer"] as? Bool) ?? true,
                required: (q["required"] as? Bool) ?? true
            )
        }
    }

    static func sortedEntriesBySeqAscending(_ rawEntries: [[String: Any]]) -> [[String: Any]] {
        guard rawEntries.count > 1 else { return rawEntries }
        var lastSeq: UInt64 = 0, sawUnseq = false, sorted = true
        for e in rawEntries {
            if let s = uint64Value(e["seq"]) { if sawUnseq || s < lastSeq { sorted = false; break }; lastSeq = s } else { sawUnseq = true }
        }
        if sorted { return rawEntries }
        return rawEntries.enumerated().map { (offset: $0.offset, seq: uint64Value($0.element["seq"]), entry: $0.element) }.sorted { l, r in
            switch (l.seq, r.seq) {
            case (let ls?, let rs?): ls != rs ? ls < rs : l.offset < r.offset
            case (_?, nil): true; case (nil, _?): false; case (nil, nil): l.offset < r.offset
            }
        }.map(\.entry)
    }

    private static let humanInputFromKinds: Set<String> = ["user", "slack", "discord", "telegram", "sidecar"]
    private static let automationKinds: Set<String> = ["automation", "schedule", "scheduled_task", "routine", "gate_script"]

    static func collectInputAttributions(from rawEntries: [[String: Any]]) -> [String: InputAttribution] {
        var map: [String: InputAttribution] = [:]
        for entry in rawEntries where ((entry["type"] as? String) ?? "").lowercased() == "input.accepted" {
            let res = resolveInputAttribution(entry: entry, inherited: nil)
            let attr = InputAttribution(isNonHuman: res.role == .system, attribution: res.attribution, scheduledTaskId: res.scheduledTaskId,
                                        senderThreadID: recordedSender(entry, attribution: res.attribution, inherited: nil))
            if let iid = (entry["inputId"] as? String)?.helperTrimmedNonEmpty { map[iid] = attr }
            if let id = (entry["id"] as? String)?.helperTrimmedNonEmpty { map[id] = attr }
        }
        return map
    }

    /// Who the host recorded as the sender of an agent's input. The accepted input wins over an engine's echo of it.
    static func recordedSender(
        _ entry: [String: Any], attribution: ThreadInputAttribution?, inherited: InputAttribution?
    ) -> String? {
        guard attribution == .agent else { return nil }
        return inherited?.senderThreadID ?? (entry["senderThreadId"] as? String)?.helperTrimmedNonEmpty
    }

    static func collectInputAttachments(from rawEntries: [[String: Any]]) -> [String: [ThreadMessageAttachment]] {
        var map: [String: [ThreadMessageAttachment]] = [:]
        for entry in rawEntries where ((entry["type"] as? String) ?? "").lowercased() == "input.accepted" {
            let decoded = decodeMessageAttachments(entry["attachments"])
            guard !decoded.isEmpty else { continue }
            if let iid = (entry["inputId"] as? String)?.helperTrimmedNonEmpty { map[iid] = decoded }
            if let id = (entry["id"] as? String)?.helperTrimmedNonEmpty { map[id] = decoded }
        }
        return map
    }

    static func isNonHumanInput(_ entry: [String: Any]) -> Bool {
        let by = ((entry["createdBy"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let src = ((entry["creationSource"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let text = ((entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let from = (((entry["from"] as? [String: Any])?["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if text.hasPrefix("<remote_reports>") || ["system", "agent", "t3code", "automation"].contains(by) || src == "mcp"
            || from == "child" || from == "system" || automationKinds.contains(from)
            || ((entry["senderThreadId"] as? String)?.helperTrimmedNonEmpty != nil) { return true }
        if (by == "user" || (by.isEmpty && humanInputFromKinds.contains(from))) && src != "provider" { return false }
        #if canImport(GoatClientCore)
        if let rawRole = GoatClientCore.wireExtractInheritedInputRoleJson(lineJson: encodeJSON(entry)),
           let roleObj = parseJSONObject(rawRole)?["role"] as? [String: Any] {
            let rf = ((roleObj["fromKind"] as? String) ?? "").lowercased()
            let rby = ((roleObj["createdBy"] as? String) ?? "").lowercased()
            let rsrc = ((roleObj["creationSource"] as? String) ?? "").lowercased()
            let rsender = (roleObj["senderThreadId"] as? String)?.helperTrimmedNonEmpty
            if rsender != nil || ["system", "agent", "t3code", "automation"].contains(rby) || rsrc == "mcp" || (!rf.isEmpty && !humanInputFromKinds.contains(rf)) {
                return true
            }
        }
        #endif
        return ThreadInternalDeliveryClassifier.hasHostEnvelopePrefix(text)
    }

    private static func extractScheduledTaskId(from entry: [String: Any]) -> String? {
        let keys = ["scheduledTaskId", "scheduled_task_id", "routineId", "routine_id"]
        for k in keys { if let v = (entry[k] as? String)?.helperTrimmedNonEmpty { return v } }
        for (ck, bare) in [("from", false), ("context", false), ("metadata", false), ("input", false), ("schedule", true), ("automation", true), ("routine", true)] {
            guard let c = entry[ck] as? [String: Any] else { continue }
            for k in keys { if let v = (c[k] as? String)?.helperTrimmedNonEmpty { return v } }
            if bare, let v = (c["id"] as? String)?.helperTrimmedNonEmpty { return v }
        }
        for k in ["messageId", "inputId", "id"] { if let legacy = ThreadAutomationMessageClassifier.legacyScheduledTaskId(from: entry[k] as? String) { return legacy } }
        return nil
    }

    static func resolveInputAttribution(entry: [String: Any], inherited: InputAttribution?) -> (role: ThreadMessageRole, attribution: ThreadInputAttribution?, scheduledTaskId: String?) {
        let by = ((entry["createdBy"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let src = ((entry["creationSource"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let from = (((entry["from"] as? [String: Any])?["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let sender = ((entry["senderThreadId"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let text = ((entry["text"] as? String) ?? extractLineBody(entry)).trimmingCharacters(in: .whitespacesAndNewlines)
        let taskID = extractScheduledTaskId(from: entry) ?? inherited?.scheduledTaskId
        let isExplicitHuman = (by == "user" && src != "provider")
            || (by.isEmpty && humanInputFromKinds.contains(from) && src != "provider")
            || (inherited?.attribution == .human && by.isEmpty && from.isEmpty && src != "mcp" && sender.isEmpty)
        if taskID != nil || inherited?.attribution == .automation || by == "automation" || automationKinds.contains(from) || automationKinds.contains(src) {
            return (.user, .automation, taskID)
        }
        let isAgent = inherited?.attribution == .agent || by == "agent" || src == "mcp" || from == "child" || !sender.isEmpty
        if !isExplicitHuman && !isAgent && by != "user" && !humanInputFromKinds.contains(from) && inherited?.attribution != .human,
           ThreadAutomationMessageClassifier.matchesLegacyAutomationText(text) { return (.user, .automation, nil) }
        if isAgent { return (.system, .agent, nil) }
        if text.hasPrefix("<remote_reports>") || (!isExplicitHuman && (inherited?.isNonHuman == true || isNonHumanInput(entry))) { return (.system, nil, nil) }
        return (.user, .human, nil)
    }

    static func collectCompletedAssistantTextsByRun(from rawEntries: [[String: Any]]) -> [String: [String]] {
        var byRun: [String: [String]] = [:], active: String?
        for e in rawEntries {
            let tag = ((e["type"] as? String) ?? "").lowercased()
            if tag == "run.started" { active = (e["runId"] as? String)?.helperTrimmedNonEmpty ?? active }
            else if tag == "run.finished" { let r = (e["runId"] as? String)?.helperTrimmedNonEmpty; if r == nil || active == nil || active == r { active = nil } }
            else if tag == "item.completed", let n = e["item"] as? [String: Any], ((n["type"] as? String) ?? "").lowercased() == "assistant_message",
                    let text = (n["text"] as? String)?.helperTrimmedNonEmpty,
                    let rid = (e["runId"] as? String)?.helperTrimmedNonEmpty ?? (n["runId"] as? String)?.helperTrimmedNonEmpty ?? active {
                byRun[rid, default: []].append(text)
            }
        }
        return byRun
    }

    static func resolveLatestReadUserRowID(rows: [WireFeedReadReceiptRow]) -> String? { MobileWireFeedBridge.resolveLatestReadUserRowID(rows: rows) }

    static func projectUserNotifiedEntry(
        _ entry: [String: Any], index: Int, runID: String?, createdAt: Date?, updatedAt: Date?,
        completedAssistantTextsByRun: [String: [String]]
    ) -> ThreadMessageItem? {
        let text = extractLineBody(entry), trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !MobileWireFeedBridge.isNoReplySuppressed(trimmed) else { return nil }
        let classified = MobileWireFeedBridge.classifyLogLine(entry: entry)
        guard !classified.suppressedPlaceholder else { return nil }
        let isNotice = classified.role == "system"
        if !isNotice, let runID, let replies = completedAssistantTextsByRun[runID],
           replies.contains(where: { $0 == trimmed || $0.hasPrefix(trimmed) || trimmed.hasPrefix($0) }) { return nil }
        let id = (entry["id"] as? String)?.helperTrimmedNonEmpty ?? uint64Value(entry["seq"]).map { "user-notified-\($0)" } ?? "user-notified-\(index)"
        return ThreadMessageItem(id: id, role: isNotice ? .system : .assistant, authorLabel: isNotice ? "System" : "GOAT", body: text, timestampLabel: "", isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt)
    }

    static func extractLineBody(_ entry: [String: Any]) -> String {
        for k in ["text", "body", "content", "summary", "message"] { if let s = entry[k] as? String, !s.isEmpty { return s } }
        if let p = entry["payload"] as? [String: Any] { for k in ["text", "summary", "prompt"] { if let s = p[k] as? String, !s.isEmpty { return s } } }
        return ""
    }

    /// What a request line says about answering it, read from the line and its nested `item` / `approval`.
    struct ApprovalRequestFacts {
        let options: [ThreadApprovalOption]
        /// RN `responseCapability !== "live"` means the provider process can take no answer.
        let canRespond: Bool
        let supportsFeedback: Bool
        let singleCallOnly: Bool
        let codeCell: ThreadCodeCellApproval?
    }

    static func approvalFacts(_ entry: [String: Any]) -> ApprovalRequestFacts {
        let sources = [entry["item"] as? [String: Any], entry["approval"] as? [String: Any], entry].compactMap { $0 }
        let options = sources.lazy.map { parseApprovalOptions($0["options"]) }.first { !$0.isEmpty } ?? []
        let capability = responseCapability(in: sources)
        let canRespond = !sources.contains { ($0["canRespond"] as? Bool) == false }
            && (capability == nil || capability?.type == "live")
        // A GOAT 2 pending request takes `resolve_request.text` (RN `threadProjection.ts:1942`) unless it says otherwise.
        let supportsFeedback = sources.lazy.compactMap { $0["supportsFeedback"] as? Bool }.first
            ?? capability?.supportsFeedback ?? true
        return ApprovalRequestFacts(
            options: options, canRespond: canRespond, supportsFeedback: canRespond && supportsFeedback,
            singleCallOnly: sources.contains { $0["codeCellApproval"] is [String: Any] },
            codeCell: sources.lazy.compactMap { ThreadCodeCellApproval($0["codeCellApproval"]) }.first
        )
    }

    /// A question stays answerable unless its provider process is gone (RN `responseCapability === "not_resumable"`).
    static func questionCanRespond(_ entry: [String: Any]) -> Bool {
        let sources = [entry["item"] as? [String: Any], entry["pending"] as? [String: Any], entry].compactMap { $0 }
        return !sources.contains { ($0["canRespond"] as? Bool) == false }
            && responseCapability(in: sources)?.type != "not_resumable"
    }

    /// `responseCapability` as a plain string or as RN's `{ type, supportsFeedback }` object.
    private static func responseCapability(in sources: [[String: Any]]) -> (type: String, supportsFeedback: Bool?)? {
        for source in sources {
            if let type = source["responseCapability"] as? String { return (type, nil) }
            if let object = source["responseCapability"] as? [String: Any], let type = object["type"] as? String {
                return (type, (object["supportsFeedback"] as? Bool) ?? false)
            }
        }
        return nil
    }

    /// RN `ProviderApprovalOption` (`turn_item/types.rs` `ApprovalOption`); a decision this build does not know is left out.
    private static func parseApprovalOptions(_ raw: Any?) -> [ThreadApprovalOption] {
        ((raw as? [[String: Any]]) ?? []).compactMap { option in
            guard let rawDecision = (option["decision"] as? String)?.helperTrimmedNonEmpty,
                  let decision = normalizeApprovalDecision(rawDecision),
                  let label = (option["label"] as? String)?.helperTrimmedNonEmpty else { return nil }
            return ThreadApprovalOption(decision: decision, label: label, warning: (option["warning"] as? String)?.helperTrimmedNonEmpty)
        }
    }

    private static func normalizeApprovalDecision(_ raw: String) -> ThreadApprovalDecision? {
        switch raw {
        case "accept_always": return .acceptAlways
        case "accept_for_session": return .acceptForSession
        default: return ThreadApprovalDecision(rawValue: raw)
        }
    }

    static func parseInlineApproval(_ entry: [String: Any], typeTag: String) -> ThreadInlineApprovalCard? {
        let reqKind = ((entry["kind"] as? String) ?? "").lowercased()
        let isReq = (typeTag == "request.opened" || typeTag == "request_opened") && (reqKind == "approval" || reqKind == "signin")
        guard typeTag.contains("approval") || typeTag.contains("permission") || isReq else { return nil }
        let reqID = (entry["requestId"] as? String) ?? (entry["hostRequestId"] as? String) ?? (entry["id"] as? String) ?? ""
        guard !reqID.isEmpty else { return nil }
        let item = entry["item"] as? [String: Any], appr = entry["approval"] as? [String: Any]
        let kind = (item?["requestKind"] as? String) ?? (appr?["kind"] as? String) ?? (entry["requestKind"] as? String) ?? reqKind
        let norm = kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if norm == "codex-hooks" || norm == "codex_hooks" { return nil }
        let title = approvalTitle(for: kind, fallback: (entry["summary"] as? String) ?? (entry["title"] as? String) ?? (item?["title"] as? String))
        let summary = (item?["prompt"] as? String) ?? (appr?["prompt"] as? String) ?? (entry["prompt"] as? String) ?? (entry["context"] as? String) ?? (entry["summary"] as? String) ?? extractLineBody(entry)
        let facts = approvalFacts(entry)
        var card = ThreadInlineApprovalCard(
            decisionID: reqID, title: title, summary: summary.isEmpty ? title : summary, requiresBiometricApproval: false,
            resolutionLabel: entry["resolution"] as? String, options: facts.options, canRespond: facts.canRespond,
            supportsFeedback: facts.supportsFeedback, singleCallOnly: facts.singleCallOnly
        )
        card.codeCell = facts.codeCell
        return card
    }

    /// Codex skipped hooks nobody trusted yet. They are trusted on the computer, so the phone only says so.
    static func appendHookTrustNotice(requestID: String?, createdAt: Date?, into messages: inout [ThreadMessageItem]) {
        let id = "hook-trust-\(requestID ?? "notice")"
        guard !messages.contains(where: { $0.id == id }) else { return }
        messages.append(ThreadMessageItem(
            id: id, role: .system, authorLabel: "System", body: ThreadDetailCopy.hooksUntrusted(), timestampLabel: "", isStreaming: false,
            createdAt: createdAt, updatedAt: createdAt
        ))
    }

    static func isHookTrustRequest(_ entry: [String: Any]) -> Bool {
        [entry, entry["item"] as? [String: Any], entry["approval"] as? [String: Any]].compactMap { $0 }.contains { source in
            ["requestKind", "kind"].contains { ["codex-hooks", "codex_hooks"].contains((source[$0] as? String)?.lowercased() ?? "") }
        }
    }

    static func parseAskRequest(_ entry: [String: Any], typeTag: String) -> ThreadAskRequestCard? {
        let reqKind = ((entry["kind"] as? String) ?? "").lowercased()
        let isReq = (typeTag == "request.opened" || typeTag == "request_opened") && (reqKind == "question" || reqKind == "decision")
        guard typeTag.contains("question") || typeTag.contains("user_input") || typeTag.contains("decision") || isReq else { return nil }
        let reqID = (entry["requestId"] as? String) ?? (entry["hostRequestId"] as? String) ?? (entry["id"] as? String) ?? ""
        guard !reqID.isEmpty else { return nil }
        let canRespond = questionCanRespond(entry)
        if reqKind == "decision" {
            let opts: [ThreadUserInputOption] = ((entry["options"] as? [[String: Any]]) ?? []).compactMap { o in
                let oid = (o["id"] as? String)?.helperTrimmedNonEmpty
                guard let lbl = (o["label"] as? String)?.helperTrimmedNonEmpty ?? oid else { return nil }
                return ThreadUserInputOption(label: lbl, value: oid ?? lbl, description: (o["consequence"] as? String)?.helperTrimmedNonEmpty ?? (o["description"] as? String)?.helperTrimmedNonEmpty)
            }
            let sum = (entry["summary"] as? String)?.helperTrimmedNonEmpty ?? (entry["title"] as? String)?.helperTrimmedNonEmpty, ctx = (entry["context"] as? String)?.helperTrimmedNonEmpty
            return ThreadAskRequestCard(
                decisionID: reqID,
                questions: [ThreadUserInputQuestion(id: "goat2:decision", header: (sum != nil && ctx != nil && sum != ctx) ? (sum ?? "") : "", question: ctx ?? sum ?? extractLineBody(entry).helperTrimmedNonEmpty ?? GoatL10n.sourceText("Decision required"), options: opts, multiSelect: false, allowCustomAnswer: (entry["allowCustomAnswer"] as? Bool) ?? true, required: true)],
                dismissible: (entry["dismissible"] as? Bool) ?? true, canRespond: canRespond, answeredText: entry["answeredText"] as? String
            )
        }
        let rawQs = ((entry["item"] as? [String: Any])?["questions"] as? [[String: Any]]) ?? (entry["restartQuestions"] as? [[String: Any]]) ?? ((entry["pending"] as? [String: Any])?["questions"] as? [[String: Any]]) ?? (entry["questions"] as? [[String: Any]])
        let structured = parseUserInputQuestions(rawQs)
        if !structured.isEmpty {
            return ThreadAskRequestCard(decisionID: reqID, questions: structured, dismissible: (entry["dismissible"] as? Bool) ?? true, canRespond: canRespond, answeredText: entry["answeredText"] as? String)
        }
        let q = (entry["question"] as? String) ?? extractLineBody(entry)
        let opts: [String] = (entry["options"] as? [String]) ?? ((entry["options"] as? [[String: Any]]) ?? []).compactMap { ($0["label"] as? String)?.helperTrimmedNonEmpty ?? ($0["id"] as? String)?.helperTrimmedNonEmpty }
        return ThreadAskRequestCard(
            decisionID: reqID,
            questions: [ThreadUserInputQuestion(
                id: reqID, header: "", question: q.isEmpty ? GoatL10n.sourceText("Host requested input") : q,
                options: opts.map { ThreadUserInputOption(label: $0) }, allowCustomAnswer: (entry["allowCustomAnswer"] as? Bool) ?? true
            )],
            canRespond: canRespond, answeredText: entry["answeredText"] as? String
        )
    }

    static func isRicherAskCard(incoming: ThreadAskRequestCard, existing: ThreadAskRequestCard?) -> Bool {
        guard let existing else { return true }
        if incoming.questions.count != existing.questions.count { return incoming.questions.count > existing.questions.count }
        let inOpts = incoming.questions.reduce(0) { $0 + $1.options.count }, exOpts = existing.questions.reduce(0) { $0 + $1.options.count }
        if inOpts != exOpts { return inOpts > exOpts }
        return existing.questions.count == 1 && existing.questions[0].id == existing.decisionID && existing.questions[0].options.isEmpty
            && (incoming.questions.first.map { $0.id != incoming.decisionID || !$0.options.isEmpty || !$0.header.isEmpty } ?? false)
    }
}

private extension String {
    var helperTrimmedNonEmpty: String? { let t = trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? nil : t }
}
