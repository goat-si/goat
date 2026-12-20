import Foundation

/// Projects `HostFrame::Page` (`lines: Vec<LogLine>`) into a typed `ThreadFeedSource`
/// so the SwiftUI thread feed renders folded "Worked for …" work-log groups (`L8-05`)
/// with real host timestamps (`L8-01` / `L9-10`), structured fields (`L9-08`), and
/// standalone resolved question / approval rows (Round-4 P5 step 5) without
/// duplicating user prompts (`L9-05`) or work rows (`L9-04`).
enum LiveGoatCoreClientFeedProjection {
    static func projectFeedSource(
        json: String?,
        messages: [ThreadMessageItem],
        isStreamingActive: Bool
    ) -> ThreadFeedSource? {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(json) else { return nil }
        let pageObj = (root["page"] as? [String: Any]) ?? root
        guard let rawEntries = (pageObj["lines"] as? [[String: Any]])
            ?? (pageObj["items"] as? [[String: Any]]),
              !rawEntries.isEmpty else {
            return nil
        }

        let messagesByID = Dictionary(messages.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let (coveredInputIDs, suppressedInputIDs) = LiveGoatCoreClientProjections.collectCoveredAndSuppressedInputIDs(from: rawEntries)
        let requestLookup = buildRequestLookup(from: rawEntries)

        var entries: [ThreadFeedSourceEntry] = []
        entries.reserveCapacity(rawEntries.count)
        var seenEntryIDs: Set<String> = []
        var activeRunID: String?
        var latestRunID: String?
        var latestRunStart: Date?
        var latestRunEnd: Date?
        var latestRunStatus: ThreadFeedRunStatus = .completed
        var lastKnownDate: Date?

        for (index, entry) in rawEntries.enumerated() {
            let typeTag = ((entry["type"] as? String) ?? (entry["role"] as? String) ?? "").lowercased()
            let (entryCreatedAt, entryUpdatedAt) = LiveGoatCoreClientProjections.parseDates(entry)
            if let d = entryCreatedAt { lastKnownDate = d }
            let activityDate = entryCreatedAt ?? lastKnownDate ?? Date(timeIntervalSince1970: 0)
            let runID = (entry["runId"] as? String)?.feedTrimmedNonEmpty ?? activeRunID

            switch typeTag {
            case "run.started":
                if let rid = (entry["runId"] as? String)?.feedTrimmedNonEmpty {
                    activeRunID = rid
                    latestRunID = rid
                    latestRunStart = entryCreatedAt
                    latestRunEnd = nil
                    latestRunStatus = .running
                }

            case "run.finished":
                if let rid = (entry["runId"] as? String)?.feedTrimmedNonEmpty {
                    latestRunID = rid
                }
                latestRunEnd = entryCreatedAt
                let outcome = ((entry["outcome"] as? String) ?? "completed").lowercased()
                switch outcome {
                case "failed": latestRunStatus = .failed
                case "interrupted", "cancelled": latestRunStatus = .interrupted
                default: latestRunStatus = .completed
                }
                if activeRunID == (entry["runId"] as? String) {
                    activeRunID = nil
                }

            case "input.accepted":
                // L9-05: mirrors RN `threadProjection.ts:1243-1249, 1546-1557` — skip when echoed by `user_message`
                // (`coveredInputIDs`) or cancelled/dropped, otherwise emit once for engines that do not echo `user_message`.
                let inputID = (entry["inputId"] as? String) ?? (entry["id"] as? String)
                if let inputID, coveredInputIDs.contains(inputID) || suppressedInputIDs.contains(inputID) {
                    break
                }
                let id = inputID
                    ?? LiveGoatCoreClientProjections.uint64Value(entry["seq"]).map { "seq-\($0)" }
                    ?? "msg-\(index)"
                guard seenEntryIDs.insert(id).inserted else { continue }
                let text = (entry["text"] as? String) ?? ""
                let attachments = LiveGoatCoreClientProjections.decodeMessageAttachments(entry["attachments"])
                guard !text.isEmpty || !attachments.isEmpty else { continue }
                let item = messagesByID[id] ?? ThreadMessageItem(
                    id: id, role: .user, authorLabel: "You",
                    body: text, timestampLabel: "", isStreaming: false,
                    createdAt: entryCreatedAt, updatedAt: entryUpdatedAt,
                    attachments: attachments, inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(text: text, context: entry["context"])
                )
                entries.append(.message(ThreadFeedMessage(
                    item: item, runID: runID, createdAt: activityDate, updatedAt: entryUpdatedAt ?? activityDate
                )))

            case "user_message":
                let id = (entry["id"] as? String) ?? "msg-\(index)"
                guard seenEntryIDs.insert(id).inserted else { continue }
                let item = messagesByID[id] ?? ThreadMessageItem(
                    id: id, role: .user, authorLabel: "You",
                    body: (entry["text"] as? String) ?? "", timestampLabel: "", isStreaming: false,
                    createdAt: entryCreatedAt, updatedAt: entryUpdatedAt,
                    attachments: LiveGoatCoreClientProjections.decodeMessageAttachments(entry["attachments"]),
                    inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(text: (entry["text"] as? String) ?? "", context: entry["context"])
                )
                guard !item.body.isEmpty || !item.attachments.isEmpty else { continue }
                entries.append(.message(ThreadFeedMessage(
                    item: item, runID: runID, createdAt: activityDate, updatedAt: entryUpdatedAt ?? activityDate
                )))

            case "item.completed":
                guard let nested = entry["item"] as? [String: Any] else { continue }
                let (itemCreated, itemUpdated) = LiveGoatCoreClientProjections.parseDates(nested)
                let resolvedCreated = itemCreated ?? entryCreatedAt
                let resolvedUpdated = itemUpdated ?? entryUpdatedAt ?? resolvedCreated
                if let d = resolvedCreated { lastKnownDate = d }
                appendCompletedTurnItem(
                    nested,
                    seq: LiveGoatCoreClientProjections.uint64Value(entry["seq"]),
                    index: index,
                    createdAt: resolvedCreated,
                    updatedAt: resolvedUpdated,
                    fallbackDate: resolvedCreated ?? lastKnownDate ?? Date(timeIntervalSince1970: 0),
                    runID: runID,
                    messagesByID: messagesByID,
                    requestLookup: requestLookup,
                    seenEntryIDs: &seenEntryIDs,
                    entries: &entries
                )

            case "request.resolved", "request_resolved":
                appendResolvedRequestFallback(
                    entry,
                    fallbackDate: activityDate,
                    runID: runID,
                    requestLookup: requestLookup,
                    seenEntryIDs: &seenEntryIDs,
                    entries: &entries
                )

            default:
                break
            }
        }

        if let tailMsg = messages.first(where: { $0.id == "streaming-tail" }), seenEntryIDs.insert(tailMsg.id).inserted {
            let tailDate = lastKnownDate ?? Date()
            entries.append(.message(ThreadFeedMessage(
                item: tailMsg, runID: activeRunID ?? latestRunID, createdAt: tailDate, updatedAt: tailDate
            )))
        }

        guard !entries.isEmpty else { return nil }
        let latestRun: ThreadFeedRun? = latestRunID.map { rid in
            let status: ThreadFeedRunStatus = isStreamingActive ? .running : latestRunStatus
            return ThreadFeedRun(
                runID: rid,
                status: status,
                startedAt: latestRunStart,
                completedAt: status == .running ? nil : latestRunEnd,
                turnEnded: status != .running
            )
        }
        return ThreadFeedSource(
            entries: entries,
            latestRun: latestRun,
            activeWorkStartedAt: isStreamingActive ? latestRunStart : nil,
            runlessWorkActive: isStreamingActive && latestRun == nil
        )
    }

    // MARK: - Completed Turn Items

    private static func appendCompletedTurnItem(
        _ item: [String: Any],
        seq: UInt64?,
        index: Int,
        createdAt: Date?,
        updatedAt: Date?,
        fallbackDate: Date,
        runID: String?,
        messagesByID: [String: ThreadMessageItem],
        requestLookup: RequestLookup,
        seenEntryIDs: inout Set<String>,
        entries: inout [ThreadFeedSourceEntry]
    ) {
        let id = (item["id"] as? String) ?? seq.map { "seq-\($0)" } ?? "item-\(index)"
        let bodyType = ((item["type"] as? String) ?? "").lowercased()
        let hostTitle = (item["title"] as? String)?.feedTrimmedNonEmpty ?? ""

        switch bodyType {
        case "user_message":
            let userMsgID = (item["messageId"] as? String)?.feedTrimmedNonEmpty ?? id
            guard seenEntryIDs.insert(userMsgID).inserted else { return }
            let itemMsg = messagesByID[userMsgID] ?? ThreadMessageItem(
                id: userMsgID, role: .user, authorLabel: "You",
                body: (item["text"] as? String) ?? "", timestampLabel: "", isStreaming: false,
                createdAt: createdAt, updatedAt: updatedAt,
                attachments: LiveGoatCoreClientProjections.decodeMessageAttachments(item["attachments"]),
                inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(text: (item["text"] as? String) ?? (item["markdown"] as? String) ?? "", context: item["context"])
            )
            guard !itemMsg.body.isEmpty || !itemMsg.attachments.isEmpty else { return }
            entries.append(.message(ThreadFeedMessage(
                item: itemMsg, runID: runID, createdAt: fallbackDate, updatedAt: updatedAt ?? fallbackDate
            )))

        case "assistant_message", "proposed_plan":
            guard seenEntryIDs.insert(id).inserted else { return }
            let text = (item["text"] as? String) ?? (item["markdown"] as? String) ?? ""
            let itemMsg = messagesByID[id] ?? ThreadMessageItem(
                id: id, role: .assistant, authorLabel: bodyType == "proposed_plan" ? "Plan" : "GOAT",
                body: text, timestampLabel: "", isStreaming: (item["streaming"] as? Bool) ?? false,
                createdAt: createdAt, updatedAt: updatedAt,
                attachments: LiveGoatCoreClientProjections.decodeMessageAttachments(item["attachments"]),
                inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(text: (item["text"] as? String) ?? (item["markdown"] as? String) ?? "", context: item["context"])
            )
            guard !itemMsg.body.isEmpty || !itemMsg.attachments.isEmpty else { return }
            entries.append(.message(ThreadFeedMessage(
                item: itemMsg, runID: runID, createdAt: fallbackDate, updatedAt: updatedAt ?? fallbackDate
            )))

        case "reasoning":
            let text = ((item["text"] as? String) ?? (item["summary"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty, seenEntryIDs.insert(id).inserted else { return }
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .reasoning, lifecycle: .completed, action: .other,
                label: hostTitle, detail: text
            )))

        case "command_execution":
            let cmd = ((item["input"] as? String) ?? (item["command"] as? String) ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let out = (item["output"] as? String) ?? ""
            let exitCode = item["exitCode"] as? Int
            let failed = (exitCode ?? 0) != 0
                || ((item["status"] as? String)?.lowercased() == "failed")
                || (item["outputIndicatesFailure"] as? Bool) == true
            guard seenEntryIDs.insert(id).inserted else { return }
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .commandExecution, lifecycle: failed ? .failed : .completed, action: .command,
                label: hostTitle,
                callText: cmd.isEmpty ? nil : cmd,
                detail: out.isEmpty ? nil : out,
                exitCode: exitCode,
                indicatesFailure: failed
            )))

        case "file_change":
            var files: [String] = []
            if let fileName = (item["fileName"] as? String)?.feedTrimmedNonEmpty {
                files.append(fileName)
            }
            if let list = item["files"] as? [String] {
                for f in list where !f.isEmpty && !files.contains(f) { files.append(f) }
            }
            if let changes = item["changes"] as? [[String: Any]] {
                for path in changes.compactMap({ $0["path"] as? String }) where !path.isEmpty && !files.contains(path) {
                    files.append(path)
                }
            }
            guard seenEntryIDs.insert(id).inserted else { return }
            let diff = (item["diffStr"] as? String) ?? (item["diff"] as? String) ?? (item["patch"] as? String)
            let statusRaw = ((item["status"] as? String) ?? "").lowercased()
            let failed = statusRaw == "failed" || (item["isError"] as? Bool) == true
            let additions = item["additions"] as? Int
            let deletions = item["deletions"] as? Int
            let lineCounts: ThreadFeedLineCounts? = {
                guard additions != nil || deletions != nil else { return nil }
                let add = max(0, additions ?? 0)
                let del = max(0, deletions ?? 0)
                return add + del > 0 ? ThreadFeedLineCounts(additions: add, deletions: del) : nil
            }()
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .fileChange, lifecycle: failed ? .failed : .completed, action: .edit,
                label: hostTitle,
                changedFiles: files,
                lineCounts: lineCounts,
                inlineDiff: diff,
                indicatesFailure: failed
            )))

        case "file_search", "web_search":
            let isWeb = bodyType == "web_search"
            let patterns = (item["patterns"] as? [String])?.filter { !$0.isEmpty } ?? []
            let query = (item["query"] as? String)?.feedTrimmedNonEmpty
                ?? (item["pattern"] as? String)?.feedTrimmedNonEmpty
                ?? (patterns.isEmpty ? nil : patterns.joined(separator: ", "))
            let glob = (item["glob"] as? String)?.feedTrimmedNonEmpty
            let resolvedTarget = ((item["target"] as? String) ?? (item["path"] as? String))?.feedTrimmedNonEmpty
            guard seenEntryIDs.insert(id).inserted else { return }
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: isWeb ? .webSearch : .fileSearch, lifecycle: .completed,
                action: isWeb ? .search : .codeSearch,
                label: hostTitle,
                callText: query,
                searchQuery: query,
                searchGlob: glob,
                searchTarget: resolvedTarget
            )))

        case "user_input_request":
            let reqID = requestLookup.requestID(for: item, itemID: id, runID: runID)
            let actID = "activity-question-\(reqID)"
            let opened = requestLookup.openedByID[reqID]
            let resolved = requestLookup.resolvedByID[reqID]
            guard let activity = buildResolvedQuestionActivity(
                activityID: actID,
                createdAt: resolved?.resolvedAt ?? fallbackDate,
                runID: runID ?? opened?.runID,
                item: item,
                opened: opened,
                resolved: resolved
            ), seenEntryIDs.insert(actID).inserted else { return }
            entries.append(.activity(activity))

        case "approval_request":
            let reqID = requestLookup.requestID(for: item, itemID: id, runID: runID)
            let actID = "activity-approval-\(reqID)"
            let opened = requestLookup.openedByID[reqID]
            let resolved = requestLookup.resolvedByID[reqID]
            guard let activity = buildResolvedApprovalActivity(
                activityID: actID,
                createdAt: resolved?.resolvedAt ?? fallbackDate,
                runID: runID ?? opened?.runID,
                hostTitle: hostTitle,
                item: item,
                opened: opened,
                resolved: resolved
            ), seenEntryIDs.insert(actID).inserted else { return }
            entries.append(.activity(activity))

        case "dynamic_tool", "tool_call":
            let name = (item["toolName"] as? String) ?? (item["name"] as? String) ?? ""
            let out = Self.projectedTextValue(item["output"]) ?? Self.projectedTextValue(item["result"])
            let call = Self.projectedTextValue(item["input"]) ?? Self.projectedTextValue(item["arguments"])
            let statusRaw = ((item["status"] as? String) ?? "").lowercased()
            let exitCode = item["exitCode"] as? Int
            let lifecycle = Self.projectedLifecycle(statusRaw: statusRaw, isError: (item["isError"] as? Bool) == true, exitCode: exitCode)
            let failed = lifecycle == .failed || (item["indicatesFailure"] as? Bool) == true
            let action = Self.projectedToolAction((item["toolAction"] as? String) ?? (item["action"] as? String))
            guard seenEntryIDs.insert(id).inserted else { return }
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .dynamicTool, lifecycle: lifecycle, action: action,
                label: hostTitle.isEmpty ? name : hostTitle,
                callText: call,
                detail: out,
                exitCode: exitCode,
                indicatesFailure: failed
            )))

        case "subagent":
            guard seenEntryIDs.insert(id).inserted else { return }
            let subagentID = (item["subagentId"] as? String)?.feedTrimmedNonEmpty ?? id
            let rawTitle = (item["title"] as? String)?.feedTrimmedNonEmpty
                ?? (item["prompt"] as? String)?.feedTrimmedNonEmpty
                ?? "Subagent"
            let statusRaw = ((item["status"] as? String) ?? "completed").lowercased()
            let status = Self.projectedSubagentStatus(statusRaw)
            let lifecycle = Self.projectedSubagentLifecycle(status)
            let providerID = (item["driver"] as? String)?.feedTrimmedNonEmpty
                ?? (item["provider"] as? String)?.feedTrimmedNonEmpty
            let modelSelection = item["modelSelection"] as? [String: Any]
            let modelName = (item["model"] as? String)?.feedTrimmedNonEmpty
                ?? (modelSelection?["model"] as? String)?.feedTrimmedNonEmpty
            let progressText = (item["progress"] as? String)?.feedTrimmedNonEmpty
            let resultText = (item["result"] as? String)?.feedTrimmedNonEmpty
            let detail = status.isActive ? (progressText ?? resultText) : (resultText ?? progressText)
            let (startedAt, completedAt) = Self.projectedSubagentTimes(
                item,
                isActive: status.isActive,
                fallbackCreated: createdAt,
                fallbackUpdated: updatedAt
            )
            let subagent = ThreadFeedSubagent(
                id: subagentID,
                title: rawTitle,
                status: status,
                providerTurnID: (item["providerTurnId"] as? String)?.feedTrimmedNonEmpty,
                childThreadID: (item["childThreadId"] as? String)?.feedTrimmedNonEmpty,
                providerID: providerID,
                modelLabel: modelName,
                detail: detail,
                startedAt: startedAt,
                completedAt: completedAt
            )
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .subagent, lifecycle: lifecycle, action: .other,
                label: rawTitle,
                detail: detail,
                indicatesFailure: status == .failed,
                subagent: subagent
            )))

        default:
            break
        }
    }

    private static func projectedTextValue(_ raw: Any?) -> String? {
        if let str = raw as? String {
            return str.feedTrimmedNonEmpty
        }
        guard let raw, JSONSerialization.isValidJSONObject(raw),
              let data = try? JSONSerialization.data(withJSONObject: raw, options: [.sortedKeys]),
              let encoded = String(data: data, encoding: .utf8) else {
            return nil
        }
        return encoded.feedTrimmedNonEmpty
    }

    private static func projectedLifecycle(statusRaw: String, isError: Bool, exitCode: Int?) -> ThreadFeedLifecycle {
        if isError || (exitCode ?? 0) != 0 || statusRaw == "failed" || statusRaw == "error" {
            return .failed
        }
        switch statusRaw {
        case "in_progress", "inprogress", "running", "pending", "waiting":
            return .inProgress
        case "declined":
            return .declined
        case "stopped", "cancelled", "interrupted":
            return .stopped
        case "idle":
            return .idle
        default:
            return .completed
        }
    }

    private static func projectedToolAction(_ raw: String?) -> ThreadFeedToolAction {
        switch raw?.lowercased() {
        case "read": return .read
        case "list": return .list
        case "edit": return .edit
        case "command": return .command
        case "thread-create", "thread_create": return .threadCreate
        case "browser": return .browser
        case "device": return .device
        case "code-search", "code_search": return .codeSearch
        case "search": return .search
        case "update": return .update
        default: return .other
        }
    }

    private static func projectedSubagentStatus(_ raw: String) -> ThreadFeedSubagentStatus {
        switch raw {
        case "pending": return .pending
        case "running", "in_progress", "inprogress": return .running
        case "waiting": return .waiting
        case "failed", "error": return .failed
        case "idle": return .idle
        case "cancelled": return .cancelled
        case "interrupted": return .interrupted
        default: return .completed
        }
    }

    private static func projectedSubagentLifecycle(_ status: ThreadFeedSubagentStatus) -> ThreadFeedLifecycle {
        switch status {
        case .pending, .running, .waiting: return .inProgress
        case .failed: return .failed
        case .cancelled, .interrupted: return .stopped
        case .idle: return .idle
        case .completed: return .completed
        }
    }

    private static func projectedSubagentTimes(
        _ item: [String: Any],
        isActive: Bool,
        fallbackCreated: Date?,
        fallbackUpdated: Date?
    ) -> (startedAt: Date?, completedAt: Date?) {
        let started = LiveGoatCoreClientProjections.parseSingleDate(
            item, keys: ["startedAtMs", "started_at_ms", "startedAt"]
        ) ?? fallbackCreated
        var completed: Date? = isActive ? nil : (
            LiveGoatCoreClientProjections.parseSingleDate(
                item, keys: ["completedAtMs", "completed_at_ms", "completedAt"]
            ) ?? fallbackUpdated
        )
        if !isActive, let started {
            let durationMs: Double? = LiveGoatCoreClientProjections.uint64Value(item["durationMs"]).map { Double($0) }
                ?? (item["durationMs"] as? Double)
            if let durationMs, durationMs > 0, completed == nil || completed == started {
                completed = started.addingTimeInterval(durationMs / 1000.0)
            }
        }
        return (started, completed)
    }
}

extension String {
    var feedTrimmedNonEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}
