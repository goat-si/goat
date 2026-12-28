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
        threadID: String = "",
        runningTools: [LiveRunningToolItem] = [],
        activeRun: (id: String, startedAt: Date?)? = nil
    ) -> ThreadFeedSource? {
        let rawEntries = inheritedEntries + LiveGoatCoreClientProjections.sortedEntriesBySeqAscending(unsortedEntries)
        guard !rawEntries.isEmpty || !runningTools.isEmpty else { return nil }

        let messagesByID = Dictionary(messages.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
        let (coveredInputIDs, suppressedInputIDs) = LiveGoatCoreClientProjections.collectCoveredAndSuppressedInputIDs(from: rawEntries)
        let inputAttributionByID = LiveGoatCoreClientProjections.collectInputAttributions(from: rawEntries)
        let inputAttachmentsByID = LiveGoatCoreClientProjections.collectInputAttachments(from: rawEntries)
        let contextRecordsByInputID = LiveGoatCoreClientProjections.collectContextRecordsByInputID(from: rawEntries)
        let completedAssistantTextsByRun = LiveGoatCoreClientProjections.collectCompletedAssistantTextsByRun(from: rawEntries)
        let requestLookup = buildRequestLookup(from: rawEntries)
        let finishedRunIDs = collectFinishedRunIDs(from: rawEntries)
        let checkpointsByRunID = collectCheckpointsByRunID(from: rawEntries)
        let runFacts = runFacts(lines: rawEntries, ownLines: Array(rawEntries.dropFirst(inheritedEntries.count)))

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
                if let end = runEndActivity(entry, runID: finishedID ?? activeRunID, date: activityDate, facts: runFacts),
                   seenEntryIDs.insert(end.id).inserted {
                    entries.append(.activity(end))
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
                let resolved = LiveGoatCoreClientProjections.resolveInputAttribution(entry: entry, inherited: nil)
                let resolvedRole = resolved.role
                let authorLabel = resolved.attribution == .automation ? "Automation" : (resolvedRole == .user ? "You" : "System")
                let item = messagesByID[id] ?? ThreadMessageItem(
                    id: id, role: resolvedRole, authorLabel: authorLabel,
                    body: text, timestampLabel: "", isStreaming: false,
                    createdAt: entryCreatedAt, updatedAt: entryUpdatedAt,
                    attachments: attachments,
                    inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(
                        text: text,
                        context: entry["context"],
                        contextRecords: entry["contextRecords"]
                    ),
                    inputAttribution: resolved.attribution,
                    scheduledTaskId: resolved.scheduledTaskId
                ).sent(byThread: LiveGoatCoreClientProjections.recordedSender(entry, attribution: resolved.attribution, inherited: nil))
                    .hosted(as: GoatQuoteLog.messageID(of: entry))
                    .woken(by: entry)
                let intent = Self.projectedUserIntent(entry["mode"] as? String ?? entry["inputIntent"] as? String)
                entries.append(.message(ThreadFeedMessage(
                    item: item, runID: runID, intent: intent, createdAt: activityDate, updatedAt: entryUpdatedAt ?? activityDate
                )))

            case "user_message":
                let rawID = (entry["id"] as? String) ?? "msg-\(index)"
                let userMsgID = (entry["messageId"] as? String)?.feedTrimmedNonEmpty ?? rawID
                guard seenEntryIDs.insert(userMsgID).inserted else { continue }
                let inherited = inputAttributionByID[userMsgID] ?? inputAttributionByID[rawID]
                let resolved = LiveGoatCoreClientProjections.resolveInputAttribution(entry: entry, inherited: inherited)
                let resolvedRole = resolved.role
                let authorLabel = resolved.attribution == .automation ? "Automation" : (resolvedRole == .user ? "You" : "System")
                let decodedAtts = LiveGoatCoreClientProjections.decodeMessageAttachments(entry["attachments"])
                let effectiveAtts = decodedAtts.isEmpty
                    ? (inputAttachmentsByID[userMsgID] ?? inputAttachmentsByID[rawID] ?? [])
                    : decodedAtts
                let item = messagesByID[userMsgID] ?? ThreadMessageItem(
                    id: userMsgID, role: resolvedRole, authorLabel: authorLabel,
                    body: (entry["text"] as? String) ?? "", timestampLabel: "", isStreaming: false,
                    createdAt: entryCreatedAt, updatedAt: entryUpdatedAt,
                    attachments: effectiveAtts,
                    inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(
                        text: (entry["text"] as? String) ?? "",
                        context: entry["context"],
                        contextRecords: entry["contextRecords"] ?? contextRecordsByInputID[userMsgID] ?? contextRecordsByInputID[rawID]
                    ),
                    inputAttribution: resolved.attribution,
                    scheduledTaskId: resolved.scheduledTaskId
                ).sent(byThread: LiveGoatCoreClientProjections.recordedSender(entry, attribution: resolved.attribution, inherited: inherited))
                    .hosted(as: GoatQuoteLog.messageID(of: entry))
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
                    let item = messagesByID[projected.id]
                        ?? projected.hosted(as: LiveGoatCoreClientProjections.hostMessageID(of: entry, isInherited: index < inheritedEntries.count))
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
                    currentPreparationID: index < inheritedEntries.count ? nil : runFacts.currentPreparationID,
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
        markQuotes(in: &entries, from: rawEntries)

        // Tools the page does not hold yet: running ones, and ones that finished after the page was read.
        let pageEndSeq = unsortedEntries.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.max() ?? 0
        let liveTools = runningTools.filter { tool in
            if let rid = tool.runID, finishedRunIDs.contains(rid) { return false }
            return tool.completedSeq.map { $0 > pageEndSeq } ?? true
        }
        if activeRunID == nil, let activeRun, !finishedRunIDs.contains(activeRun.id) {
            // The page starts after this run's `run.started` line. Without a current run all of its work would fold away. The card names
            // the run also while it waits for an answer, when the thread does not count as running.
            activeRunID = activeRun.id
            latestRunID = activeRun.id
            latestRunStart = activeRun.startedAt ?? firstDate(ofRun: activeRun.id, in: rawEntries) ?? lastKnownDate
            latestRunEnd = nil
            latestRunStatus = .running
        }
        if activeRunID == nil, let rid = liveTools.first(where: { $0.completedSeq == nil && $0.runID != nil })?.runID {
            // The page starts after this run's `run.started` line.
            activeRunID = rid
            if latestRunID != rid {
                latestRunID = rid
                latestRunStart = liveTools.filter { $0.runID == rid }.compactMap(\.startedAt).min()
                latestRunEnd = nil
                latestRunStatus = .running
            }
        }
        for (index, tool) in liveTools.enumerated() {
            appendCompletedTurnItem(
                tool.item, seq: tool.completedSeq, index: rawEntries.count + index,
                createdAt: tool.startedAt, updatedAt: tool.startedAt,
                fallbackDate: tool.startedAt ?? lastKnownDate ?? Date(),
                runID: tool.runID ?? activeRunID, threadID: threadID, finishedRunIDs: finishedRunIDs,
                inputAttributionByID: inputAttributionByID, inputAttachmentsByID: inputAttachmentsByID,
                contextRecordsByInputID: contextRecordsByInputID, messagesByID: messagesByID,
                requestLookup: requestLookup, isRunning: tool.completedSeq == nil,
                seenEntryIDs: &seenEntryIDs, entries: &entries
            )
        }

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
        // The setup card waits for this. The run has no ID, so nothing can stop or steer it as one.
        let preparing = runFacts.isPreparingWorkspace && !hasActiveUnfinishedRun
            ? ThreadFeedRun(runID: "", status: .preparing, startedAt: nil, completedAt: nil, turnEnded: false) : nil
        let latestRun: ThreadFeedRun? = preparing ?? latestRunID.map { rid in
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


    static func parseOutputMetaArtifact(_ outputMeta: [String: Any]?, fallbackItemID: String) -> ThreadFeedArtifactRef? {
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

    static func compactOutputMetaSummary(_ outputMeta: [String: Any]?) -> String? {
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

    static func projectedAnswerPhase(_ raw: String?) -> ThreadFeedAnswerPhase? {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "commentary", "partial_answer", "partialanswer": return .commentary
        case "final_answer", "finalanswer": return .finalAnswer
        default: return nil
        }
    }

    static func projectedUserIntent(_ raw: String?) -> ThreadFeedInputIntent {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "steer", "promoted_queued_to_steer": return .steer
        default: return .normal
        }
    }

    static func collectFinishedRunIDs(from rawEntries: [[String: Any]]) -> Set<String> {
        var finished = Set<String>()
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "run.finished", let rid = (entry["runId"] as? String)?.feedTrimmedNonEmpty {
                finished.insert(rid)
            }
        }
        return finished
    }

    static func collectCheckpointsByRunID(from rawEntries: [[String: Any]]) -> [String: ThreadFeedCheckpoint] {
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

    static func attachCheckpoints(_ checkpointsByRunID: [String: ThreadFeedCheckpoint], to entries: inout [ThreadFeedSourceEntry]) {
        guard !checkpointsByRunID.isEmpty else { return }
        var lastAssistantIndexByRun: [String: Int] = [:]
        for (idx, entry) in entries.enumerated() {
            if case .message(let msg) = entry, msg.item.role != .user, let rid = msg.runID {
                lastAssistantIndexByRun[rid] = idx
            }
        }
        for (rid, checkpoint) in checkpointsByRunID {
            guard let idx = lastAssistantIndexByRun[rid], case .message(let msg) = entries[idx] else {
                attachToRunEnd(checkpoint, runID: rid, in: &entries)
                continue
            }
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

    /// A run that was stopped or failed before any reply keeps its changed files under the row that says how it ended
    /// (`RunEndChangedFilesRow.tsx`).
    private static func attachToRunEnd(_ checkpoint: ThreadFeedCheckpoint, runID: String, in entries: inout [ThreadFeedSourceEntry]) {
        let index = entries.lastIndex { entry in
            guard case .activity(let activity) = entry, activity.runID == runID else { return false }
            return activity.id == "run-end:\(runID)" || (activity.kind == .error && activity.lifecycle == .failed)
        }
        guard let index, case .activity(var activity) = entries[index] else { return }
        var extras = activity.extras ?? ThreadFeedActivityExtras()
        extras.checkpoint = checkpoint
        activity.extras = extras
        entries[index] = .activity(activity)
    }

    static func appendDeferredFoldMarkers(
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

    static func projectedTextValue(_ raw: Any?) -> String? {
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

    static func projectedLifecycle(statusRaw: String, isError: Bool, exitCode: Int?) -> ThreadFeedLifecycle {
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

    static func projectedToolAction(_ raw: String?) -> ThreadFeedToolAction {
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

    static func projectedSubagentStatus(_ raw: String) -> ThreadFeedSubagentStatus {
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

    static func projectedSubagentLifecycle(_ status: ThreadFeedSubagentStatus) -> ThreadFeedLifecycle {
        switch status {
        case .pending, .running, .waiting: return .inProgress
        case .failed: return .failed
        case .cancelled, .interrupted: return .stopped
        case .idle: return .idle
        case .completed: return .completed
        }
    }

    static func projectedSubagentTimes(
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

// MARK: - Running Tool Items (`item_started`)

/// One tool item the host reported as running (`HostFrame::ItemStarted`: live only, never in the log).
struct LiveRunningToolItem: @unchecked Sendable {
    let itemID: String
    let runID: String?
    let startedAt: Date?
    /// Arrival order; a resent start keeps its place.
    let order: UInt64
    /// Set once `item.completed` arrived. The item is kept until a page holds that line, so the row does not blink out.
    let completedSeq: UInt64?
    /// The wire item with its body fields at the top level. Never mutated after init.
    let item: [String: Any]
}

extension LiveThreadRuntimeStore {
    /// Item types the feed draws as work rows. Messages, plans and requests have their own live paths.
    static let runningToolTypes: Set<String> = [
        "command_execution", "file_change", "file_search", "web_search", "dynamic_tool", "tool_call", "screen_cell",
        "subagent", "todo_list", "compaction",
    ]
    static let maxCompletedToolsKept = 8

    /// Applies one log line or `item.started` to the running set (RN `applyThreadLines`, `threadProjection.ts:685-730`).
    func trackRunningToolLocked(_ line: [String: Any], lineType: String, threadKey: String) {
        if lineType == "run.finished" {
            _ = endReasoningLocked(lineType, itemID: nil, type: nil, runID: line["runId"] as? String, threadKey: threadKey)
            guard let runID = line["runId"] as? String, var tools = runningToolsByEnvThread[threadKey] else { return }
            let ended = Set(tools.values.filter { $0.runID == nil || $0.runID == runID }.map(\.itemID))
            tools = tools.filter { !ended.contains($0.key) }
            runningToolsByEnvThread[threadKey] = tools.isEmpty ? nil : tools
            toolOutputs.remove { $0.threadKey == threadKey && ended.contains($0.itemID) }
            return
        }
        guard lineType == "item.started" || lineType == "item.updated" || lineType == "item.completed",
              var item = line["item"] as? [String: Any],
              let itemID = ((item["id"] as? String) ?? (item["itemId"] as? String))?.feedTrimmedNonEmpty else { return }
        if let body = item["body"] as? [String: Any] { item.merge(body) { _, inner in inner } }
        item["id"] = itemID
        let runID = (item["runId"] as? String)?.feedTrimmedNonEmpty ?? (line["runId"] as? String)?.feedTrimmedNonEmpty
        let known = runningToolsByEnvThread[threadKey]?[itemID]
            ?? endReasoningLocked(lineType, itemID: itemID, type: item["type"] as? String, runID: runID, threadKey: threadKey)

        if lineType == "item.completed" {
            // A later run may reuse an item id, so only the item's own run completes it.
            guard let known, known.runID == nil || runID == nil || known.runID == runID else { return }
            toolOutputs.remove { $0.threadKey == threadKey && $0.itemID == itemID }
            guard let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) else {
                runningToolsByEnvThread[threadKey]?.removeValue(forKey: itemID)
                return
            }
            runningToolsByEnvThread[threadKey, default: [:]][itemID] = LiveRunningToolItem(
                itemID: itemID, runID: known.runID ?? runID, startedAt: known.startedAt, order: known.order,
                completedSeq: seq, item: item
            )
            let completed = (runningToolsByEnvThread[threadKey] ?? [:]).values
                .filter { $0.completedSeq != nil }
                .sorted { ($0.completedSeq ?? 0) > ($1.completedSeq ?? 0) }
            for stale in completed.dropFirst(Self.maxCompletedToolsKept) {
                runningToolsByEnvThread[threadKey]?.removeValue(forKey: stale.itemID)
            }
            return
        }
        let type = ((item["type"] as? String) ?? "").lowercased()
        // The host tells about a provider retry as a running error item, and about its end as a line of the log.
        guard Self.runningToolTypes.contains(type) || (type == "error" && item["retry"] is [String: Any]),
              known?.completedSeq == nil || known?.runID != runID else { return }
        runningToolOrder &+= 1
        runningToolsByEnvThread[threadKey, default: [:]][itemID] = LiveRunningToolItem(
            itemID: itemID, runID: runID,
            startedAt: LiveGoatCoreClientProjections.parseSingleDate(item, keys: ["startedAt", "updatedAt"]),
            order: known.flatMap { $0.completedSeq == nil ? $0.order : nil } ?? runningToolOrder, completedSeq: nil, item: item
        )
    }

    func dropRunningToolsLocked(where matches: (String) -> Bool) {
        runningToolsByEnvThread = runningToolsByEnvThread.filter { !matches($0.key) }
        toolOutputs.remove { matches($0.threadKey) }
        reasoning.forget { matches($0.threadKey) }
    }

    func migrateRunningToolsLocked(from nodeID: String, to transportEnv: String) {
        let prefix = "\(nodeID)::"
        func renamed(_ key: String) -> String {
            key.hasPrefix(prefix) ? Self.threadKey(environmentID: transportEnv, rawThreadID: String(key.dropFirst(prefix.count))) : key
        }
        runningToolsByEnvThread = Dictionary(runningToolsByEnvThread.map { (renamed($0.key), $0.value) }) { current, moved in
            current.merging(moved) { kept, _ in kept }
        }
        toolOutputs.rename(renamed)
        reasoning.rename(renamed)
    }

    /// The thread's running items in start order: tools, each command with the output received so far, and live reasoning.
    func runningToolItems(environmentID: String, rawThreadID: String) -> [LiveRunningToolItem] {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey
            let items = Array((runningToolsByEnvThread[key] ?? [:]).values) + reasoningItemsLocked(threadKey: key)
            return items.sorted { $0.order < $1.order }.map { tool in
                guard tool.completedSeq == nil, (tool.item["type"] as? String)?.lowercased() == "command_execution",
                      let output = toolOutputs.buffers[.init(threadKey: key, itemID: tool.itemID)]?.text, !output.isEmpty else { return tool }
                var item = tool.item
                item["output"] = output
                return LiveRunningToolItem(
                    itemID: tool.itemID, runID: tool.runID, startedAt: tool.startedAt, order: tool.order, completedSeq: nil, item: item
                )
            }
        }
    }

    func canonicalThreadKey(environmentID: String, rawThreadID: String) -> String {
        lock.withLock { canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey }
    }

    /// Keeps one output chunk. A chunk may arrive before its item's start: the host sends live text first on subscribe.
    func recordToolOutput(_ delta: LiveToolOutputDelta) -> (threadKey: String, text: String)? {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: delta.environmentID, rawThreadID: delta.threadID).threadKey
            return toolOutputs.apply(delta, key: .init(threadKey: key, itemID: delta.itemID)).map { (key, $0) }
        }
    }

    func toolOutput(environmentID: String, rawThreadID: String, itemID: String) -> String? {
        lock.withLock {
            let key = canonicalThreadTargetLocked(environmentID: environmentID, rawThreadID: rawThreadID).threadKey
            let item = LiveToolOutputTable.Key(threadKey: key, itemID: itemID)
            return toolOutputs.buffers[item]?.text ?? reasoning.texts.buffers[item]?.text
        }
    }

    /// `pullRequests` from a card or status answer: every PR once, in host order. A card carries no line counts, so the ones
    /// already known stay.
    static func parseLinkedPRs(_ list: [[String: Any]], known: [ThreadGitLinkedPullRequest] = []) -> [ThreadGitLinkedPullRequest] {
        list.compactMap(parseLinkedPR).reduce(into: []) { result, pr in
            guard !result.contains(where: { isSamePR($0, pr) }) else { return }
            result.append(known.first { isSamePR($0, pr) }.map { merging(pr, over: $0, isWatching: pr.isWatching) } ?? pr)
        }
    }

    /// One changed PR. Its summary does not say whether the thread watches it, so a known watch stays until the next card.
    static func upserting(_ pr: ThreadGitLinkedPullRequest, into list: [ThreadGitLinkedPullRequest]) -> [ThreadGitLinkedPullRequest] {
        guard let index = list.firstIndex(where: { isSamePR($0, pr) }) else { return list + [pr] }
        var next = list
        next[index] = merging(pr, over: list[index], isWatching: pr.isWatching || list[index].isWatching)
        return next
    }

    private static func merging(
        _ pr: ThreadGitLinkedPullRequest, over old: ThreadGitLinkedPullRequest, isWatching: Bool
    ) -> ThreadGitLinkedPullRequest {
        let hasCounts = pr.additions != 0 || pr.deletions != 0
        return ThreadGitLinkedPullRequest(
            repository: pr.repository, number: pr.number, url: pr.url, title: pr.title ?? old.title, state: pr.state,
            isDraft: pr.isDraft, checksState: pr.checksState ?? old.checksState,
            additions: hasCounts ? pr.additions : old.additions, deletions: hasCounts ? pr.deletions : old.deletions,
            isWatching: isWatching, hasConflicts: pr.hasConflicts, source: pr.source ?? old.source,
            stackSize: pr.stackSize ?? old.stackSize, depth: max(pr.depth, old.depth), projectId: pr.projectId ?? old.projectId
        )
    }

    private static func isSamePR(_ a: ThreadGitLinkedPullRequest, _ b: ThreadGitLinkedPullRequest) -> Bool {
        a.number == b.number && a.repository.caseInsensitiveCompare(b.repository) == .orderedSame
            && URL(string: a.url)?.host?.lowercased() == URL(string: b.url)?.host?.lowercased()
    }
}
