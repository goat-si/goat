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
        let inheritedEntries = LiveGoatCoreClientProjections.extractInheritedHistoryLines(from: pageObj, root: root)
        let ownUnsorted = (pageObj["lines"] as? [[String: Any]])
            ?? (pageObj["items"] as? [[String: Any]])
            ?? []
        let foldedTurns = (pageObj["foldedTurns"] as? [[String: Any]]) ?? (root["foldedTurns"] as? [[String: Any]])
        return projectFeedSource(
            lines: ownUnsorted,
            inheritedLines: inheritedEntries,
            foldedTurns: foldedTurns,
            messages: messages,
            isStreamingActive: isStreamingActive,
            threadID: (pageObj["threadId"] as? String) ?? (root["threadId"] as? String) ?? ""
        )
    }

    static func projectFeedSource(
        lines unsortedEntries: [[String: Any]],
        inheritedLines inheritedEntries: [[String: Any]] = [],
        foldedTurns: [[String: Any]]?,
        messages: [ThreadMessageItem],
        isStreamingActive: Bool,
        threadID: String = ""
    ) -> ThreadFeedSource? {
        let rawEntries = inheritedEntries + LiveGoatCoreClientProjections.sortedEntriesBySeqAscending(unsortedEntries)
        guard !rawEntries.isEmpty else { return nil }

        let messagesByID = Dictionary(messages.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
        let (coveredInputIDs, suppressedInputIDs) = LiveGoatCoreClientProjections.collectCoveredAndSuppressedInputIDs(from: rawEntries)
        let inputAttributionByID = LiveGoatCoreClientProjections.collectInputAttributions(from: rawEntries)
        let inputAttachmentsByID = LiveGoatCoreClientProjections.collectInputAttachments(from: rawEntries)
        let contextRecordsByInputID = LiveGoatCoreClientProjections.collectContextRecordsByInputID(from: rawEntries)
        let completedAssistantTextsByRun = LiveGoatCoreClientProjections.collectCompletedAssistantTextsByRun(from: rawEntries)
        let requestLookup = buildRequestLookup(from: rawEntries)
        let finishedRunIDs = collectFinishedRunIDs(from: rawEntries)
        let checkpointsByRunID = collectCheckpointsByRunID(from: rawEntries)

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
                let finishedID = (entry["runId"] as? String)?.feedTrimmedNonEmpty
                if let rid = finishedID {
                    latestRunID = rid
                }
                latestRunEnd = entryCreatedAt
                let outcome = ((entry["outcome"] as? String) ?? "completed").lowercased()
                switch outcome {
                case "failed": latestRunStatus = .failed
                case "interrupted", "cancelled": latestRunStatus = .interrupted
                default: latestRunStatus = .completed
                }
                if finishedID == nil || activeRunID == nil || activeRunID == finishedID {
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
                let resolvedRole = LiveGoatCoreClientProjections.resolveInputRole(entry: entry, inherited: nil)
                let item = messagesByID[id] ?? ThreadMessageItem(
                    id: id, role: resolvedRole, authorLabel: resolvedRole == .user ? "You" : "System",
                    body: text, timestampLabel: "", isStreaming: false,
                    createdAt: entryCreatedAt, updatedAt: entryUpdatedAt,
                    attachments: attachments,
                    inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(
                        text: text,
                        context: entry["context"],
                        contextRecords: entry["contextRecords"]
                    )
                )
                let intent = Self.projectedUserIntent(entry["mode"] as? String ?? entry["inputIntent"] as? String)
                entries.append(.message(ThreadFeedMessage(
                    item: item, runID: runID, intent: intent, createdAt: activityDate, updatedAt: entryUpdatedAt ?? activityDate
                )))

            case "user_message":
                let rawID = (entry["id"] as? String) ?? "msg-\(index)"
                let userMsgID = (entry["messageId"] as? String)?.feedTrimmedNonEmpty ?? rawID
                guard seenEntryIDs.insert(userMsgID).inserted else { continue }
                let inherited = inputAttributionByID[userMsgID] ?? inputAttributionByID[rawID]
                let resolvedRole = LiveGoatCoreClientProjections.resolveInputRole(entry: entry, inherited: inherited)
                let decodedAtts = LiveGoatCoreClientProjections.decodeMessageAttachments(entry["attachments"])
                let effectiveAtts = decodedAtts.isEmpty
                    ? (inputAttachmentsByID[userMsgID] ?? inputAttachmentsByID[rawID] ?? [])
                    : decodedAtts
                let item = messagesByID[userMsgID] ?? ThreadMessageItem(
                    id: userMsgID, role: resolvedRole, authorLabel: resolvedRole == .user ? "You" : "System",
                    body: (entry["text"] as? String) ?? "", timestampLabel: "", isStreaming: false,
                    createdAt: entryCreatedAt, updatedAt: entryUpdatedAt,
                    attachments: effectiveAtts,
                    inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(
                        text: (entry["text"] as? String) ?? "",
                        context: entry["context"],
                        contextRecords: entry["contextRecords"] ?? contextRecordsByInputID[userMsgID] ?? contextRecordsByInputID[rawID]
                    )
                )
                guard !item.body.isEmpty || !item.attachments.isEmpty else { continue }
                let intent = Self.projectedUserIntent(entry["inputIntent"] as? String ?? entry["mode"] as? String)
                entries.append(.message(ThreadFeedMessage(
                    item: item, runID: runID, intent: intent, createdAt: activityDate, updatedAt: entryUpdatedAt ?? activityDate
                )))

            case "user.notified":
                let notifyRunID = (entry["runId"] as? String)?.feedTrimmedNonEmpty
                if let projected = LiveGoatCoreClientProjections.projectUserNotifiedEntry(
                    entry,
                    index: index,
                    runID: notifyRunID,
                    createdAt: entryCreatedAt,
                    updatedAt: entryUpdatedAt,
                    completedAssistantTextsByRun: completedAssistantTextsByRun
                ), seenEntryIDs.insert(projected.id).inserted {
                    let item = messagesByID[projected.id] ?? projected
                    entries.append(.message(ThreadFeedMessage(
                        item: item,
                        runID: notifyRunID,
                        createdAt: activityDate,
                        updatedAt: entryUpdatedAt ?? activityDate
                    )))
                }

            case "item.completed":
                guard let nested = entry["item"] as? [String: Any] else { continue }
                let (itemCreated, itemUpdated) = LiveGoatCoreClientProjections.parseDates(nested)
                let resolvedCreated = itemCreated ?? entryCreatedAt
                let resolvedUpdated = itemUpdated ?? entryUpdatedAt ?? resolvedCreated
                if let d = resolvedCreated { lastKnownDate = d }
                let itemRunID = (entry["runId"] as? String)?.feedTrimmedNonEmpty
                    ?? (nested["runId"] as? String)?.feedTrimmedNonEmpty
                    ?? activeRunID
                appendCompletedTurnItem(
                    nested,
                    seq: LiveGoatCoreClientProjections.uint64Value(entry["seq"]),
                    index: index,
                    createdAt: resolvedCreated,
                    updatedAt: resolvedUpdated,
                    fallbackDate: resolvedCreated ?? lastKnownDate ?? Date(timeIntervalSince1970: 0),
                    runID: itemRunID,
                    threadID: threadID,
                    finishedRunIDs: finishedRunIDs,
                    inputAttributionByID: inputAttributionByID,
                    inputAttachmentsByID: inputAttachmentsByID,
                    contextRecordsByInputID: contextRecordsByInputID,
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

        if let foldedTurns, !foldedTurns.isEmpty {
            appendDeferredFoldMarkers(foldedTurns, fallbackDate: lastKnownDate ?? Date(timeIntervalSince1970: 0), seenEntryIDs: &seenEntryIDs, entries: &entries)
        }

        attachCheckpoints(checkpointsByRunID, to: &entries)

        if let tailMsg = messages.first(where: { $0.id == "streaming-tail" }), seenEntryIDs.insert(tailMsg.id).inserted {
            let tailDate = lastKnownDate ?? Date()
            entries.append(.message(ThreadFeedMessage(
                item: tailMsg, runID: activeRunID ?? latestRunID, createdAt: tailDate, updatedAt: tailDate
            )))
        }

        guard !entries.isEmpty else { return nil }
        let hasActiveUnfinishedRun: Bool = {
            if activeRunID != nil { return true }
            if !isStreamingActive { return false }
            if let rid = latestRunID, finishedRunIDs.contains(rid) { return false }
            return true
        }()
        let latestRun: ThreadFeedRun? = latestRunID.map { rid in
            let isRunStillActive = activeRunID == rid || (hasActiveUnfinishedRun && !finishedRunIDs.contains(rid))
            let status: ThreadFeedRunStatus = isRunStillActive ? .running : latestRunStatus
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
            activeWorkStartedAt: hasActiveUnfinishedRun ? latestRunStart : nil,
            runlessWorkActive: hasActiveUnfinishedRun && latestRun == nil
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
        threadID: String,
        finishedRunIDs: Set<String>,
        inputAttributionByID: [String: LiveGoatCoreClientProjections.InputAttribution],
        inputAttachmentsByID: [String: [ThreadMessageAttachment]],
        contextRecordsByInputID: [String: [[String: Any]]],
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
            let inherited = inputAttributionByID[userMsgID] ?? inputAttributionByID[id]
            let resolvedRole = LiveGoatCoreClientProjections.resolveInputRole(entry: item, inherited: inherited)
            let decodedAtts = LiveGoatCoreClientProjections.decodeMessageAttachments(item["attachments"])
            let effectiveAtts = decodedAtts.isEmpty
                ? (inputAttachmentsByID[userMsgID] ?? inputAttachmentsByID[id] ?? [])
                : decodedAtts
            let itemMsg = messagesByID[userMsgID] ?? ThreadMessageItem(
                id: userMsgID, role: resolvedRole, authorLabel: resolvedRole == .user ? "You" : "System",
                body: (item["text"] as? String) ?? "", timestampLabel: "", isStreaming: false,
                createdAt: createdAt, updatedAt: updatedAt,
                attachments: effectiveAtts,
                inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(
                    text: (item["text"] as? String) ?? (item["markdown"] as? String) ?? "",
                    context: item["context"],
                    contextRecords: item["contextRecords"] ?? contextRecordsByInputID[userMsgID] ?? contextRecordsByInputID[id]
                )
            )
            guard !itemMsg.body.isEmpty || !itemMsg.attachments.isEmpty else { return }
            let intent = Self.projectedUserIntent(item["inputIntent"] as? String ?? item["intent"] as? String)
            entries.append(.message(ThreadFeedMessage(
                item: itemMsg, runID: runID, intent: intent, createdAt: fallbackDate, updatedAt: updatedAt ?? fallbackDate
            )))

        case "assistant_message", "proposed_plan":
            guard seenEntryIDs.insert(id).inserted else { return }
            let text = (item["text"] as? String) ?? (item["markdown"] as? String) ?? ""
            let isRunFinished = runID.map { finishedRunIDs.contains($0) } ?? false
            let rawStreaming = (item["streaming"] as? Bool) ?? false
            let effectiveStreaming = isRunFinished ? false : rawStreaming
            let existingMsg = messagesByID[id]
            let itemMsg: ThreadMessageItem
            if let existingMsg {
                itemMsg = (isRunFinished && existingMsg.isStreaming)
                    ? existingMsg.replacing(isStreaming: false)
                    : existingMsg
            } else {
                itemMsg = ThreadMessageItem(
                    id: id, role: .assistant, authorLabel: bodyType == "proposed_plan" ? "Plan" : "GOAT",
                    body: text, timestampLabel: "", isStreaming: effectiveStreaming,
                    createdAt: createdAt, updatedAt: updatedAt,
                    attachments: LiveGoatCoreClientProjections.decodeMessageAttachments(item["attachments"]),
                    inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(text: (item["text"] as? String) ?? (item["markdown"] as? String) ?? "", context: item["context"])
                )
            }
            guard !itemMsg.body.isEmpty || !itemMsg.attachments.isEmpty else { return }
            let phase = Self.projectedAnswerPhase(item["phase"] as? String)
            entries.append(.message(ThreadFeedMessage(
                item: itemMsg, runID: runID, phase: phase, createdAt: fallbackDate, updatedAt: updatedAt ?? fallbackDate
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
            let outputMeta = item["outputMeta"] as? [String: Any]
            let toolSummary = (item["toolSummary"] as? String)?.feedTrimmedNonEmpty
            let rawOut = Self.projectedTextValue(item["output"]) ?? Self.projectedTextValue(item["result"])
            let out = rawOut ?? toolSummary ?? Self.compactOutputMetaSummary(outputMeta)
            let call = Self.projectedTextValue(item["input"]) ?? Self.projectedTextValue(item["arguments"])
            let statusRaw = ((item["status"] as? String) ?? "").lowercased()
            let exitCode = item["exitCode"] as? Int
            let metaIsError = (outputMeta?["isError"] as? Bool) == true
            let lifecycle = Self.projectedLifecycle(
                statusRaw: statusRaw,
                isError: (item["isError"] as? Bool) == true || metaIsError,
                exitCode: exitCode
            )
            let failed = lifecycle == .failed || (item["indicatesFailure"] as? Bool) == true
            let action = Self.projectedToolAction((item["toolAction"] as? String) ?? (item["action"] as? String))
            let savedArtifact = Self.parseOutputMetaArtifact(outputMeta, fallbackItemID: id)
            let delegatedChildID = (outputMeta?["threadId"] as? String)?.feedTrimmedNonEmpty
                ?? ((outputMeta?["thread"] as? [String: Any])?["threadId"] as? String)?.feedTrimmedNonEmpty
            guard seenEntryIDs.insert(id).inserted else { return }
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .dynamicTool, lifecycle: lifecycle, action: action,
                label: hostTitle.isEmpty ? name : hostTitle,
                callText: call,
                detail: out,
                exitCode: exitCode,
                indicatesFailure: failed,
                delegatedChildID: delegatedChildID,
                savedArtifact: savedArtifact
            )))
            if let htmlObj = outputMeta?["htmlRender"] as? [String: Any],
               let attID = (htmlObj["attachmentId"] as? String)?.feedTrimmedNonEmpty {
                let retainedID = "html-render:\(id)"
                if seenEntryIDs.insert(retainedID).inserted {
                    let htmlTitle = (htmlObj["title"] as? String)?.feedTrimmedNonEmpty ?? (hostTitle.isEmpty ? name : hostTitle)
                    let height = (htmlObj["height"] as? NSNumber)?.doubleValue
                    entries.append(.item(ThreadFeedRetainedItem(
                        id: retainedID,
                        createdAt: fallbackDate,
                        runID: runID,
                        content: .htmlRender(attachmentID: attID, title: htmlTitle, height: height)
                    )))
                }
            }
            if let mcpObj = (outputMeta?["goatMcpApp"] as? [String: Any])
                ?? (outputMeta?["mcpApp"] as? [String: Any]),
               let attID = (mcpObj["attachmentId"] as? String)?.feedTrimmedNonEmpty {
                let retainedID = "mcp-app:\(id)"
                if seenEntryIDs.insert(retainedID).inserted {
                    let server = (mcpObj["server"] as? String)?.feedTrimmedNonEmpty ?? ""
                    let tool = (mcpObj["tool"] as? String)?.feedTrimmedNonEmpty ?? name
                    let resourceURI = (mcpObj["resourceUri"] as? String)?.feedTrimmedNonEmpty ?? ""
                    let ref = GoatMcpAppReference(
                        attachmentID: attID,
                        server: server,
                        tool: tool,
                        resourceURI: resourceURI,
                        prefersBorder: mcpObj["prefersBorder"] as? Bool,
                        sourceThreadID: threadID,
                        itemID: id,
                        runID: runID
                    )
                    let mcpTitle = tool.isEmpty ? (hostTitle.isEmpty ? "App" : hostTitle) : tool
                    entries.append(.item(ThreadFeedRetainedItem(
                        id: retainedID,
                        createdAt: fallbackDate,
                        runID: runID,
                        content: .mcpApp(attachmentID: attID, title: mcpTitle, reference: ref)
                    )))
                }
            }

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

        case "compaction":
            guard seenEntryIDs.insert(id).inserted else { return }
            let summary = (item["summary"] as? String)?.feedTrimmedNonEmpty
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .compaction, lifecycle: .completed, action: .other,
                label: hostTitle.isEmpty ? "Compacted conversation" : hostTitle,
                detail: summary
            )))

        case "handoff":
            guard seenEntryIDs.insert(id).inserted else { return }
            let toModel = (item["toModel"] as? String)?.feedTrimmedNonEmpty
            let label = hostTitle.isEmpty ? (toModel.map { "Handed off to \($0)" } ?? "Context handoff") : hostTitle
            let handoffStatus = ((item["handoffStatus"] as? String) ?? (item["status"] as? String) ?? "ready").lowercased()
            let lifecycle: ThreadFeedLifecycle = switch handoffStatus {
            case "pending", "in_progress", "running": .inProgress
            case "failed", "error": .failed
            default: .completed
            }
            let summary = (item["summary"] as? String)?.feedTrimmedNonEmpty
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .handoff, lifecycle: lifecycle, action: .other,
                label: label,
                detail: summary,
                indicatesFailure: lifecycle == .failed
            )))

        case "error":
            guard seenEntryIDs.insert(id).inserted else { return }
            let failureObj = item["failure"] as? [String: Any]
            let failureClass = ((failureObj?["class"] as? String) ?? "").lowercased()
            let message = (failureObj?["message"] as? String)?.feedTrimmedNonEmpty
                ?? (item["message"] as? String)?.feedTrimmedNonEmpty
                ?? (item["text"] as? String)?.feedTrimmedNonEmpty
                ?? "Provider error"
            let code = (failureObj?["code"] as? String)?.feedTrimmedNonEmpty
            let logText = (failureObj?["log"] as? String)?.feedTrimmedNonEmpty
            let detailParts = [code, logText].compactMap { $0 }
            let detail = detailParts.isEmpty ? message : detailParts.joined(separator: "\n")
            let statusRaw = ((item["status"] as? String) ?? "failed").lowercased()
            let lifecycle: ThreadFeedLifecycle = statusRaw == "completed" ? .completed : .failed
            let isUsageLimit = failureClass == "usage_limit" || failureClass == "rate_limit"
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .error, lifecycle: lifecycle, action: .other,
                label: hostTitle.isEmpty ? message : hostTitle,
                detail: detail,
                indicatesFailure: lifecycle == .failed,
                isProminentItem: true,
                isUsageLimit: isUsageLimit
            )))

        case "system_notice":
            guard seenEntryIDs.insert(id).inserted else { return }
            let message = (item["message"] as? String)?.feedTrimmedNonEmpty
                ?? (item["text"] as? String)?.feedTrimmedNonEmpty
                ?? ""
            guard !message.isEmpty || !hostTitle.isEmpty else { return }
            let severity = ((item["severity"] as? String) ?? "info").lowercased()
            let isError = severity == "error"
            let isProminent = severity == "warning" || severity == "error"
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .systemNotice, lifecycle: isError ? .failed : .completed, action: .other,
                label: hostTitle.isEmpty ? message : hostTitle,
                detail: hostTitle.isEmpty ? nil : message,
                indicatesFailure: isError,
                isProminentItem: isProminent
            )))

        case "workspace_preparation":
            guard seenEntryIDs.insert(id).inserted else { return }
            let errText = (item["error"] as? String)?.feedTrimmedNonEmpty ?? "Workspace preparation failed"
            let logText = (item["log"] as? String)?.feedTrimmedNonEmpty
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .systemNotice, lifecycle: .failed, action: .other,
                label: hostTitle.isEmpty ? errText : hostTitle,
                detail: logText ?? errText,
                indicatesFailure: true,
                isProminentItem: true
            )))

        case "todo_list":
            guard seenEntryIDs.insert(id).inserted else { return }
            let steps = (item["steps"] as? [[String: Any]]) ?? []
            let completedCount = steps.filter { (($0["status"] as? String)?.lowercased()) == "completed" }.count
            let anyRunning = steps.contains { (($0["status"] as? String)?.lowercased()) == "running" }
            let formattedSteps: [String] = steps.compactMap { step in
                guard let text = (step["text"] as? String)?.feedTrimmedNonEmpty else { return nil }
                let status = ((step["status"] as? String) ?? "pending").lowercased()
                let marker = status == "completed" ? "[x]" : (status == "running" ? "[~]" : "[ ]")
                return "\(marker) \(text)"
            }
            let explanation = (item["explanation"] as? String)?.feedTrimmedNonEmpty
            let detail = formattedSteps.isEmpty ? explanation : formattedSteps.joined(separator: "\n")
            let label = hostTitle.isEmpty ? (steps.isEmpty ? "Plan" : "Plan (\(completedCount)/\(steps.count))") : hostTitle
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .proposedPlan, lifecycle: anyRunning ? .inProgress : .completed, action: .update,
                label: label,
                detail: detail
            )))

        case "screen_cell":
            guard seenEntryIDs.insert(id).inserted else { return }
            let cellStatus = ((item["cellStatus"] as? String) ?? (item["status"] as? String) ?? "completed").lowercased()
            let actionName = (item["action"] as? String)?.feedTrimmedNonEmpty ?? "screen"
            let engine = (item["engine"] as? String)?.feedTrimmedNonEmpty
            let failed = cellStatus == "failed" || cellStatus == "error" || cellStatus == "refused"
                || cellStatus == "deadline" || cellStatus == "resource_exhausted"
            let lifecycle: ThreadFeedLifecycle = failed
                ? .failed
                : ((cellStatus == "running" || cellStatus == "in_progress") ? .inProgress : .completed)
            let toolAction: ThreadFeedToolAction = engine != nil ? .browser : .device
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .dynamicTool, lifecycle: lifecycle, action: toolAction,
                label: hostTitle.isEmpty ? "Screen \(actionName)" : hostTitle,
                detail: engine,
                indicatesFailure: failed,
                isProminentItem: lifecycle == .inProgress
            )))

        case "thread_created":
            guard seenEntryIDs.insert(id).inserted else { return }
            let targetThreadID = (item["targetThreadId"] as? String)?.feedTrimmedNonEmpty
            let targetModel = (item["targetModel"] as? String)?.feedTrimmedNonEmpty
            let targetMachineName = ((item["targetMachine"] as? [String: Any])?["name"] as? String)?.feedTrimmedNonEmpty
            let label = hostTitle.isEmpty
                ? (targetMachineName.map { "Started thread on \($0)" } ?? "Started thread")
                : hostTitle
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .threadCreated, lifecycle: .completed, action: .threadCreate,
                label: label,
                detail: targetModel,
                isProminentItem: true,
                notifiedChildThreadID: targetThreadID
            )))

        default:
            break
        }
    }

    private static func parseOutputMetaArtifact(_ outputMeta: [String: Any]?, fallbackItemID: String) -> ThreadFeedArtifactRef? {
        guard let art = outputMeta?["artifact"] as? [String: Any] else { return nil }
        let artifactID = (art["artifactId"] as? String)?.feedTrimmedNonEmpty
        let title = (art["title"] as? String)?.feedTrimmedNonEmpty ?? (art["kind"] as? String)?.feedTrimmedNonEmpty ?? "Artifact"
        let version = (art["version"] as? NSNumber)?.intValue
        guard artifactID != nil || !title.isEmpty else { return nil }
        return ThreadFeedArtifactRef(
            id: artifactID ?? "artifact-\(fallbackItemID)",
            artifactID: artifactID,
            title: title,
            version: version
        )
    }

    private static func compactOutputMetaSummary(_ outputMeta: [String: Any]?) -> String? {
        guard let outputMeta else { return nil }
        if let title = ((outputMeta["artifact"] as? [String: Any])?["title"] as? String)?.feedTrimmedNonEmpty {
            return title
        }
        if let title = ((outputMeta["htmlRender"] as? [String: Any])?["title"] as? String)?.feedTrimmedNonEmpty {
            return title
        }
        let mcpObj = (outputMeta["goatMcpApp"] as? [String: Any]) ?? (outputMeta["mcpApp"] as? [String: Any])
        if let tool = (mcpObj?["tool"] as? String)?.feedTrimmedNonEmpty {
            return tool
        }
        if let title = ((outputMeta["screenRun"] as? [String: Any])?["title"] as? String)?.feedTrimmedNonEmpty {
            return title
        }
        if let reason = ((outputMeta["settle"] as? [String: Any])?["reason"] as? String)?.feedTrimmedNonEmpty {
            return reason
        }
        return projectedTextValue(outputMeta)
    }

    private static func projectedAnswerPhase(_ raw: String?) -> ThreadFeedAnswerPhase? {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "commentary", "partial_answer", "partialanswer": return .commentary
        case "final_answer", "finalanswer": return .finalAnswer
        default: return nil
        }
    }

    private static func projectedUserIntent(_ raw: String?) -> ThreadFeedInputIntent {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "steer", "promoted_queued_to_steer": return .steer
        default: return .normal
        }
    }

    private static func collectFinishedRunIDs(from rawEntries: [[String: Any]]) -> Set<String> {
        var finished = Set<String>()
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "run.finished", let rid = (entry["runId"] as? String)?.feedTrimmedNonEmpty {
                finished.insert(rid)
            }
        }
        return finished
    }

    private static func collectCheckpointsByRunID(from rawEntries: [[String: Any]]) -> [String: ThreadFeedCheckpoint] {
        var checkpoints: [String: ThreadFeedCheckpoint] = [:]
        var activeRunID: String?
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "run.started", let rid = (entry["runId"] as? String)?.feedTrimmedNonEmpty {
                activeRunID = rid
            } else if tag == "run.finished" {
                if activeRunID == (entry["runId"] as? String) { activeRunID = nil }
            } else if tag == "item.completed",
                      let item = entry["item"] as? [String: Any],
                      ((item["type"] as? String) ?? "").lowercased() == "checkpoint",
                      let rid = (entry["runId"] as? String)?.feedTrimmedNonEmpty
                        ?? (item["runId"] as? String)?.feedTrimmedNonEmpty
                        ?? activeRunID
            {
                let files = (item["files"] as? [[String: Any]]) ?? []
                let totals = item["filesTotal"] as? [String: Any]
                let fileCount = (totals?["count"] as? Int) ?? (totals?["fileCount"] as? Int) ?? files.count
                let additions = (totals?["additions"] as? Int) ?? files.reduce(0) { $0 + (($1["additions"] as? Int) ?? 0) }
                let deletions = (totals?["deletions"] as? Int) ?? files.reduce(0) { $0 + (($1["deletions"] as? Int) ?? 0) }
                guard fileCount > 0 || additions > 0 || deletions > 0 else { continue }
                let turnCount = (item["turnCount"] as? Int) ?? (totals?["turnCount"] as? Int)
                checkpoints[rid] = ThreadFeedCheckpoint(
                    runID: rid,
                    fileCount: max(1, fileCount),
                    additions: max(0, additions),
                    deletions: max(0, deletions),
                    turnCount: turnCount
                )
            }
        }
        return checkpoints
    }

    private static func attachCheckpoints(_ checkpointsByRunID: [String: ThreadFeedCheckpoint], to entries: inout [ThreadFeedSourceEntry]) {
        guard !checkpointsByRunID.isEmpty else { return }
        var lastAssistantIndexByRun: [String: Int] = [:]
        for (idx, entry) in entries.enumerated() {
            if case .message(let msg) = entry, msg.item.role != .user, let rid = msg.runID {
                lastAssistantIndexByRun[rid] = idx
            }
        }
        for (rid, checkpoint) in checkpointsByRunID {
            guard let idx = lastAssistantIndexByRun[rid], case .message(let msg) = entries[idx] else { continue }
            entries[idx] = .message(ThreadFeedMessage(
                item: msg.item,
                runID: msg.runID,
                intent: msg.intent,
                phase: msg.phase,
                createdAt: msg.createdAt,
                updatedAt: msg.updatedAt,
                checkpoint: checkpoint,
                artifacts: msg.artifacts,
                attachmentCount: msg.attachmentCount
            ))
        }
    }

    private static func appendDeferredFoldMarkers(
        _ foldedTurns: [[String: Any]],
        fallbackDate: Date,
        seenEntryIDs: inout Set<String>,
        entries: inout [ThreadFeedSourceEntry]
    ) {
        for (idx, digest) in foldedTurns.enumerated() {
            guard let rid = (digest["runId"] as? String)?.feedTrimmedNonEmpty else { continue }
            let omitted = (digest["omittedItems"] as? Int) ?? 0
            guard omitted > 0 else { continue }
            let markerID = "deferred-work:\(rid):\(idx)"
            guard seenEntryIDs.insert(markerID).inserted else { continue }
            let activity = ThreadFeedActivity(
                id: markerID,
                createdAt: fallbackDate,
                runID: rid,
                kind: .dynamicTool,
                lifecycle: .completed,
                action: .other,
                label: "Earlier work",
                deferredWork: true
            )
            // Insert before the run's first assistant message if present so the fold anchors above the reply.
            if let insertIdx = entries.firstIndex(where: { entry in
                if case .message(let msg) = entry, msg.runID == rid, msg.item.role != .user { return true }
                return false
            }) {
                entries.insert(.activity(activity), at: insertIdx)
            } else {
                entries.append(.activity(activity))
            }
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
