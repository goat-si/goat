import Foundation

extension LiveGoatCoreClientFeedProjection {
    // MARK: - Completed Turn Items

    static func appendCompletedTurnItem(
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
            let resolved = LiveGoatCoreClientProjections.resolveInputAttribution(entry: item, inherited: inherited)
            let resolvedRole = resolved.role
            let authorLabel = resolved.attribution == .automation ? "Automation" : (resolvedRole == .user ? "You" : "System")
            let decodedAtts = LiveGoatCoreClientProjections.decodeMessageAttachments(item["attachments"])
            let effectiveAtts = decodedAtts.isEmpty
                ? (inputAttachmentsByID[userMsgID] ?? inputAttachmentsByID[id] ?? [])
                : decodedAtts
            let itemMsg = messagesByID[userMsgID] ?? ThreadMessageItem(
                id: userMsgID, role: resolvedRole, authorLabel: authorLabel,
                body: (item["text"] as? String) ?? "", timestampLabel: "", isStreaming: false,
                createdAt: createdAt, updatedAt: updatedAt,
                attachments: effectiveAtts,
                inlineAttachmentIDs: LiveGoatCoreClientProjections.inlineAttachmentIDs(
                    text: (item["text"] as? String) ?? (item["markdown"] as? String) ?? "",
                    context: item["context"],
                    contextRecords: item["contextRecords"] ?? contextRecordsByInputID[userMsgID] ?? contextRecordsByInputID[id]
                ),
                inputAttribution: resolved.attribution,
                scheduledTaskId: resolved.scheduledTaskId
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
                let planCard: ThreadProposedPlanCard? = bodyType == "proposed_plan"
                    ? ThreadProposedPlanCard(planID: id, markdown: text, status: .pending)
                    : nil
                itemMsg = ThreadMessageItem(
                    id: id, role: .assistant, authorLabel: bodyType == "proposed_plan" ? "Plan" : "GOAT",
                    body: text, timestampLabel: "", isStreaming: effectiveStreaming,
                    createdAt: createdAt, updatedAt: updatedAt,
                    proposedPlan: planCard,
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
            let inputObj = (item["input"] as? [String: Any]) ?? (item["arguments"] as? [String: Any])
            let outputOmitted = (item["outputOmitted"] as? Bool) == true
            let turnThreadCards: [ThreadFeedTurnThreadCard] = (lifecycle == .completed)
                ? TurnThreadCardsExtractor.parseDynamicToolCards(
                    toolName: name,
                    inputObj: inputObj,
                    outputRaw: item["output"] ?? item["result"],
                    outputMeta: outputMeta,
                    sourceItemID: id,
                    outputOmitted: outputOmitted
                )
                : []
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
                savedArtifact: savedArtifact,
                turnThreadCards: turnThreadCards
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
            let turnThreadCard = TurnThreadCardsExtractor.parseThreadCreatedCard(item: item, hostTitle: hostTitle)
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .threadCreated, lifecycle: .completed, action: .threadCreate,
                label: label,
                detail: targetModel,
                isProminentItem: true,
                notifiedChildThreadID: targetThreadID,
                turnThreadCards: turnThreadCard.map { [$0] } ?? []
            )))

        default:
            break
        }
    }

}
