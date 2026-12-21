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
            let outputOmitted = (item["outputOmitted"] as? Bool) ?? (item["output_omitted"] as? Bool) ?? false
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
                indicatesFailure: failed,
                outputOmitted: outputOmitted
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
            let statusRaw = ((item["status"] as? String) ?? "").lowercased()
            let failed = statusRaw == "failed" || (item["isError"] as? Bool) == true
            let rawPatchOmitted = (item["patchOmitted"] as? Bool) ?? (item["patch_omitted"] as? Bool) ?? false
            let inlineDiff = failed
                ? nil
                : ThreadInlineFileDiffExtractor.extractInlinePatch(from: item, patchOmitted: rawPatchOmitted)
            let failureDetail = failed ? ThreadInlineFileDiffExtractor.extractFailureDetail(from: item) : nil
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
                detail: failureDetail,
                changedFiles: files,
                lineCounts: lineCounts,
                inlineDiff: inlineDiff,
                patchOmitted: !failed && rawPatchOmitted,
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
            let (parsedResults, formattedResults) = isWeb
                ? Self.parseWebSearchResults(item["results"])
                : Self.parseFileSearchResults(item["results"])
            guard seenEntryIDs.insert(id).inserted else { return }
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: isWeb ? .webSearch : .fileSearch, lifecycle: .completed,
                action: isWeb ? .search : .codeSearch,
                label: hostTitle,
                callText: query,
                detail: formattedResults,
                searchQuery: query,
                searchGlob: glob,
                searchTarget: resolvedTarget,
                searchResults: parsedResults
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
            let outputOmitted = (item["outputOmitted"] as? Bool) ?? (item["output_omitted"] as? Bool) ?? false
            let rawInput = item["input"] ?? item["arguments"]
            let inputSummarized = Self.isSummarizedValue(rawInput)
            let rawOut = outputOmitted ? nil : (Self.projectedTextValue(item["output"]) ?? Self.projectedTextValue(item["result"]))
            let out = rawOut ?? toolSummary ?? Self.compactOutputMetaSummary(outputMeta)
            let call = Self.summarizedSummaryText(rawInput) ?? Self.projectedTextValue(rawInput)
            let statusRaw = ((item["status"] as? String) ?? "").lowercased()
            let exitCode = item["exitCode"] as? Int
            let metaIsError = (outputMeta?["isError"] as? Bool) == true
            let lifecycle = Self.projectedLifecycle(
                statusRaw: statusRaw,
                isError: (item["isError"] as? Bool) == true || metaIsError,
                exitCode: exitCode
            )
            let failed = lifecycle == .failed || (item["indicatesFailure"] as? Bool) == true
            let screenCell = ThreadScreenCellParser.parseDynamicToolScreenCell(item, toolName: name, hostTitle: hostTitle, lifecycle: lifecycle)
            let action: ThreadFeedToolAction = {
                if let screenCell {
                    return (screenCell.targetKind == .phone || screenCell.targetKind == .desktop || screenCell.targetKind == .app)
                        ? .device : .browser
                }
                return Self.projectedToolAction((item["toolAction"] as? String) ?? (item["action"] as? String))
            }()
            let savedArtifact = Self.parseOutputMetaArtifact(outputMeta, fallbackItemID: id)
            let delegatedChildID = (outputMeta?["threadId"] as? String)?.feedTrimmedNonEmpty
                ?? ((outputMeta?["thread"] as? [String: Any])?["threadId"] as? String)?.feedTrimmedNonEmpty
            let turnTargets = lifecycle == .completed
                ? TurnThreadCardsProjector.targetsFromDynamicTool(
                    item: item,
                    itemID: id,
                    runID: runID,
                    toolName: name,
                    outputOmitted: outputOmitted
                )
                : []
            guard seenEntryIDs.insert(id).inserted else { return }
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .dynamicTool, lifecycle: lifecycle, action: action,
                label: hostTitle.isEmpty ? (screenCell?.inlinePrimary ?? name) : hostTitle,
                callText: call,
                detail: out,
                exitCode: exitCode,
                indicatesFailure: failed,
                isProminentItem: screenCell?.status == .running,
                delegatedChildID: delegatedChildID,
                savedArtifact: savedArtifact,
                outputOmitted: outputOmitted,
                inputSummarized: inputSummarized,
                screenCell: screenCell,
                turnThreadTargets: turnTargets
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
            let screenCell = ThreadScreenCellParser.parseScreenCellItem(item, hostTitle: hostTitle)
            let failed = screenCell.status == .failed || screenCell.status == .blocked
            let lifecycle: ThreadFeedLifecycle = switch screenCell.status {
            case .running: .inProgress
            case .failed: .failed
            case .blocked: .declined
            case .cancelled: .stopped
            case .completed: .completed
            }
            let engine = (item["engine"] as? String)?.feedTrimmedNonEmpty
            let toolAction: ThreadFeedToolAction = (engine != nil || screenCell.targetKind == .browser || screenCell.targetKind == .site)
                ? .browser
                : .device
            let outputOmitted = (item["outputOmitted"] as? Bool) ?? (item["output_omitted"] as? Bool) ?? false
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .dynamicTool, lifecycle: lifecycle, action: toolAction,
                label: hostTitle.isEmpty ? screenCell.inlinePrimary : hostTitle,
                detail: screenCell.diagnosticNote ?? engine,
                indicatesFailure: failed,
                isProminentItem: lifecycle == .inProgress,
                outputOmitted: outputOmitted,
                screenCell: screenCell
            )))

        case "thread_created":
            guard seenEntryIDs.insert(id).inserted else { return }
            let targetThreadID = (item["targetThreadId"] as? String)?.feedTrimmedNonEmpty
            let targetModel = (item["targetModel"] as? String)?.feedTrimmedNonEmpty
            let targetMachineObj = item["targetMachine"] as? [String: Any]
            let targetMachineNodeID = (targetMachineObj?["nodeId"] as? String)?.feedTrimmedNonEmpty
                ?? (item["targetPeerNodeId"] as? String)?.feedTrimmedNonEmpty
            let targetMachineName = (targetMachineObj?["name"] as? String)?.feedTrimmedNonEmpty
            let label = hostTitle.isEmpty
                ? (targetMachineName.map { "Started thread on \($0)" } ?? "Started thread")
                : hostTitle
            let turnTargets: [ThreadFeedTurnThreadTarget] = targetThreadID.map { tid in
                [ThreadFeedTurnThreadTarget(
                    threadID: tid,
                    title: hostTitle.isEmpty ? nil : hostTitle,
                    via: .launch,
                    machineNodeID: targetMachineNodeID,
                    machineName: targetMachineName,
                    modelLabel: targetModel,
                    placed: targetMachineNodeID != nil || targetMachineName != nil
                )]
            } ?? []
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .threadCreated, lifecycle: .completed, action: .threadCreate,
                label: label,
                detail: targetModel,
                isProminentItem: true,
                notifiedChildThreadID: targetThreadID,
                targetMachineNodeID: targetMachineNodeID,
                targetMachineName: targetMachineName,
                turnThreadTargets: turnTargets
            )))

        default:
            break
        }
    }

    // MARK: - Build 19 Summarized Input & Search Result Parsing (RN `itemDetail.ts:21-23, 288-339`)

    static func isSummarizedValue(_ raw: Any?) -> Bool {
        guard let dict = raw as? [String: Any] else { return false }
        return (dict["truncated"] as? Bool) == true && (dict["summary"] is String)
    }

    static func summarizedSummaryText(_ raw: Any?) -> String? {
        guard isSummarizedValue(raw), let dict = raw as? [String: Any] else { return nil }
        return (dict["summary"] as? String)?.feedTrimmedNonEmpty
    }

    static func parseFileSearchResults(_ raw: Any?) -> ([ThreadFeedSearchResult], String?) {
        guard let items = raw as? [[String: Any]], !items.isEmpty else { return ([], nil) }
        var results: [ThreadFeedSearchResult] = [], order: [String] = []
        var groups: [String: [(line: Int?, column: Int?, preview: String?)]] = [:]
        for e in items {
            guard let fileName = ((e["fileName"] as? String) ?? (e["file_name"] as? String))?.feedTrimmedNonEmpty else { continue }
            let line = (e["line"] as? NSNumber)?.intValue, col = (e["column"] as? NSNumber)?.intValue, preview = e["preview"] as? String
            results.append(.file(fileName: fileName, line: line, column: col, preview: preview))
            if groups[fileName] == nil { order.append(fileName) }
            groups[fileName, default: []].append((line, col, preview))
        }
        guard !results.isEmpty else { return ([], nil) }
        let groupLines: [[String]] = order.map { file in
            var lines = [file]
            for m in groups[file] ?? [] {
                let preview = trimTrailingWhitespace(m.preview ?? "")
                if let line = m.line {
                    let pos = m.column.map { "\(line):\($0)" } ?? "\(line)"
                    lines.append(trimTrailingWhitespace("\(pos): \(preview)"))
                } else if !preview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { lines.append(preview) }
            }
            return lines
        }
        let formatted = groupLines.allSatisfy({ $0.count == 1 })
            ? groupLines.compactMap(\.first).joined(separator: "\n")
            : groupLines.map { $0.joined(separator: "\n") }.joined(separator: "\n\n")
        return (results, formatted.feedTrimmedNonEmpty)
    }

    static func parseWebSearchResults(_ raw: Any?) -> ([ThreadFeedSearchResult], String?) {
        guard let items = raw as? [[String: Any]], !items.isEmpty else { return ([], nil) }
        var results: [ThreadFeedSearchResult] = [], blocks: [String] = []
        for e in items {
            let title = (e["title"] as? String)?.feedTrimmedNonEmpty, url = (e["url"] as? String)?.feedTrimmedNonEmpty, snippet = (e["snippet"] as? String)?.feedTrimmedNonEmpty
            guard title != nil || url != nil || snippet != nil else { continue }
            results.append(.web(title: title, url: url, snippet: snippet))
            let lines = [title ?? url, title != nil ? url : nil, snippet].compactMap { $0 }
            if !lines.isEmpty { blocks.append(lines.joined(separator: "\n")) }
        }
        return results.isEmpty ? ([], nil) : (results, blocks.isEmpty ? nil : blocks.joined(separator: "\n\n"))
    }

    private static func trimTrailingWhitespace(_ value: String) -> String {
        var r = value; while let last = r.last, last.isWhitespace { r.removeLast() }; return r
    }

}

/// Shared parser for `screen_cell` wire items and `screen_run` `dynamic_tool` calls (RN `screenCellPresentation.ts`).
public enum ThreadScreenCellParser {
    public static func parseScreenCellItem(_ item: [String: Any], hostTitle: String) -> ThreadScreenCellData {
        parseCore(
            item: item,
            inputRecord: (item["input"] as? [String: Any]) ?? item,
            outputRecord: (item["output"] as? [String: Any]) ?? item,
            hostTitle: hostTitle, fallbackLifecycle: nil
        )
    }

    public static func parseDynamicToolScreenCell(
        _ item: [String: Any], toolName: String, hostTitle: String, lifecycle: ThreadFeedLifecycle
    ) -> ThreadScreenCellData? {
        let t = toolName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard t == "screen_run" || t == "screen.run" || t == "goat_screen_run"
            || t.hasSuffix("_screen_run") || t.hasSuffix(".screen_run") || t.hasSuffix("screen.run") else { return nil }
        let rawIn = item["input"] as? [String: Any], inputRec = (rawIn?["arguments"] as? [String: Any]) ?? rawIn
        let rawOut = item["output"] as? [String: Any], outputRec = (rawOut?["structuredContent"] as? [String: Any]) ?? rawOut
        let hasPayload = t == "screen_run" || t == "goat_screen_run" || t.hasSuffix("screen_run")
            || (outputRec?["screenRun"] is [String: Any]) || (outputRec?["cellStatus"] is String)
            || (outputRec?["images"] is [Any]) || (inputRec?["action"] is String)
            || (inputRec?["kind"] as? String) == "screen_cell" || (outputRec?["kind"] as? String) == "screen_cell"
        guard hasPayload else { return nil }
        return parseCore(item: item, inputRecord: inputRec, outputRecord: outputRec, hostTitle: hostTitle, fallbackLifecycle: lifecycle)
    }

    private static func parseCore(
        item: [String: Any], inputRecord: [String: Any]?, outputRecord: [String: Any]?,
        hostTitle: String, fallbackLifecycle: ThreadFeedLifecycle?
    ) -> ThreadScreenCellData {
        let run = (outputRecord?["screenRun"] as? [String: Any]) ?? (item["screenRun"] as? [String: Any])
        let rawAction = ((inputRecord?["action"] as? String) ?? (run?["action"] as? String) ?? (item["action"] as? String) ?? "run")
            .trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let action = rawAction.isEmpty ? "run" : rawAction
        let customTitle = [hostTitle, inputRecord?["title"] as? String, run?["title"] as? String, outputRecord?["title"] as? String]
            .compactMap { sanitizeText($0, maxLen: 120) }.first
        let rawStatus = (run?["status"] as? String) ?? (outputRecord?["cellStatus"] as? String) ?? (item["cellStatus"] as? String)
        let status = normalizeStatus(rawStatus, itemStatus: item["status"] as? String, lifecycle: fallbackLifecycle)
        let (targetLabel, targetKind) = extractTarget(inputRecord, outputRecord, run, item)
        let calls = (run?["calls"] as? [[String: Any]]) ?? (outputRecord?["calls"] as? [[String: Any]]) ?? []
        let actLabel = calls.reversed().compactMap { ($0["method"] as? String).flatMap { verbLabel($0, targetKind: targetKind, running: status == .running) } }.first
            ?? verbLabel(action, targetKind: targetKind, running: status == .running)
        let durMs = ((run?["durationMs"] as? NSNumber) ?? (outputRecord?["durationMs"] as? NSNumber) ?? (item["durationMs"] as? NSNumber))?.intValue
        let posDur = durMs.flatMap { $0 > 0 ? $0 : nil }
        let rawCount = ((run?["actionCount"] as? NSNumber) ?? (outputRecord?["actionCount"] as? NSNumber))?.intValue
        let engChoice = (item["engineChoice"] as? [String: Any]) ?? (outputRecord?["engineChoice"] as? [String: Any])
        let engRaw = (engChoice?["engine"] as? String) ?? (item["engine"] as? String) ?? (outputRecord?["engine"] as? String)
        return ThreadScreenCellData(
            title: customTitle ?? fallbackTitle(action), usesActionFallbackTitle: customTitle == nil,
            targetLabel: targetLabel, targetKind: targetKind, activityLabel: actLabel,
            actionCount: (rawCount ?? 0) > 0 ? rawCount : (calls.isEmpty ? nil : calls.count),
            action: action, status: status, durationMs: posDur, durationLabel: posDur.map(formatDuration),
            images: extractImages(outputRecord?["images"] ?? item["images"]),
            receipts: extractReceipts(outputRecord, run, item),
            diagnosticNote: resolveDiagnostic(status: status, rawStatus: rawStatus, outputRecord: outputRecord, item: item),
            engineLabel: formatEngine(engRaw)?.label,
            engineReason: sanitizeText(engChoice?["reason"] as? String, maxLen: 160)
        )
    }

    private static func fallbackTitle(_ action: String) -> String {
        switch action {
        case "open": "Open page"; case "observe", "inspect": "Inspect page"; case "input": "Interact with page"
        case "launch": "Launch app"; case "click": "Click"; case "type": "Type"; case "navigate": "Navigate"
        case "capture": "Capture screen"; case "scroll": "Scroll"; default: "Run browser step"
        }
    }

    private static func normalizeStatus(_ raw: String?, itemStatus: String?, lifecycle: ThreadFeedLifecycle?) -> ThreadScreenCellStatus {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "completed", "succeeded", "ok": return .completed
        case "running", "in_progress", "pending": return .running
        case "failed", "error", "deadline", "timeout", "resource_exhausted": return .failed
        case "blocked", "denied", "refused", "permission_denied": return .blocked
        case "stopped", "cancelled", "canceled", "aborted": return .cancelled
        default: break
        }
        if let lifecycle {
            switch lifecycle {
            case .inProgress: return .running; case .failed: return .failed
            case .declined: return .blocked; case .stopped: return .cancelled; case .completed, .idle: return .completed
            }
        }
        switch itemStatus?.lowercased() {
        case "pending", "running", "waiting": return .running; case "failed": return .failed
        case "cancelled", "interrupted": return .cancelled; default: return .completed
        }
    }

    private static func formatEngine(_ raw: String?) -> (label: String, kind: ThreadScreenCellTargetKind)? {
        switch raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "aside", "ego", "builtin", "browser", "chromium": return ("Browser", .browser)
        case "desktop", "native", "os": return ("Desktop", .desktop)
        case "safari": return ("Safari", .app); case "chrome": return ("Chrome", .app)
        case "firefox": return ("Firefox", .app); case "arc": return ("Arc", .app)
        default: return nil
        }
    }

    private static func extractTarget(
        _ inputRec: [String: Any]?, _ outputRec: [String: Any]?, _ run: [String: Any]?, _ item: [String: Any]
    ) -> (String?, ThreadScreenCellTargetKind?) {
        if let targets = run?["targets"] as? [[String: Any]] {
            for entry in targets.reversed() {
                if let label = sanitizeText(entry["label"] as? String, maxLen: 60) {
                    let k = (entry["kind"] as? String)?.lowercased() ?? ""
                    return (label, k == "phone" ? .phone : (k == "app" ? .app : .site))
                }
            }
        }
        for c in [outputRec?["url"], inputRec?["url"], outputRec?["siteOrigin"], inputRec?["siteOrigin"]] {
            if let str = c as? String, let host = URL(string: str)?.host?.feedTrimmedNonEmpty { return (host, .site) }
        }
        for c in [outputRec?["appName"], inputRec?["appName"], outputRec?["app"], inputRec?["app"], outputRec?["targetLabel"], inputRec?["targetLabel"]] {
            if let label = sanitizeText(c as? String, maxLen: 60) { return (label, .app) }
        }
        for c in [item["engine"], inputRec?["engine"], outputRec?["engine"]] {
            if let eng = formatEngine(c as? String) { return (eng.label, eng.kind) }
        }
        return (nil, nil)
    }

    private static func verbLabel(_ token: String, targetKind: ThreadScreenCellTargetKind?, running: Bool) -> String? {
        let isBrowser = targetKind == .site || targetKind == .browser
        switch token.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "open_tab", "navigate_tab", "navigate", "open": return running ? "Navigating" : "Navigated"
        case "read_page", "tab_status": return running ? "Reading" : "Read"
        case "click", "right_click", "hover", "drag": return running ? "Clicking" : "Clicked"
        case "type_text", "type", "phone_type": return running ? "Typing" : "Typed"
        case "scroll": return running ? "Scrolling" : "Scrolled"
        case "launch_app", "launch", "phone_open_app": return running ? "Opening app" : "Opened app"
        case "phone_tap", "tap": return running ? "Tapping" : "Tapped"
        case "phone_swipe", "swipe": return running ? "Swiping" : "Swiped"
        case "observe", "screenshot", "phone_observe", "phone_describe": return running ? (isBrowser ? "Reading" : "Observing") : (isBrowser ? "Read" : "Observed")
        default: return nil
        }
    }

    private static func formatDuration(_ ms: Int) -> String {
        if ms < 1000 { return "\(ms) ms" }
        if ms < 60_000 { return String(format: "%.1f s", Double(ms) / 1000.0) }
        let mins = ms / 60_000, secs = Int((Double(ms % 60_000) / 1000.0).rounded())
        return secs > 0 ? "\(mins)m \(secs)s" : "\(mins)m"
    }

    public static func extractImages(_ raw: Any?) -> [ThreadScreenCellImage] {
        guard let list = raw as? [[String: Any]] else { return [] }
        var seen: Set<String> = [], images: [ThreadScreenCellImage] = []
        for e in list where images.count < 4 {
            guard let id = (e["attachmentId"] as? String)?.feedTrimmedNonEmpty, id.count <= 128,
                  id.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "_" || $0 == "-") }),
                  seen.insert(id).inserted else { continue }
            let m = ((e["mimeType"] as? String) ?? "image/png").lowercased()
            images.append(ThreadScreenCellImage(
                attachmentID: id, mimeType: (m == "image/jpeg" || m == "image/jpg") ? "image/jpeg" : "image/png",
                width: max(1, (e["width"] as? NSNumber)?.intValue ?? 1280), height: max(1, (e["height"] as? NSNumber)?.intValue ?? 800),
                byteLen: (e["byteLen"] as? NSNumber)?.intValue
            ))
        }
        return images
    }

    private static func extractReceipts(_ outputRec: [String: Any]?, _ run: [String: Any]?, _ item: [String: Any]) -> [ThreadScreenCellReceipt] {
        let raw = (outputRec?["receipts"] as? [[String: Any]]) ?? (run?["receipts"] as? [[String: Any]]) ?? (item["receipts"] as? [[String: Any]])
            ?? (run?["calls"] as? [[String: Any]]) ?? (outputRec?["calls"] as? [[String: Any]]) ?? []
        return raw.prefix(16).compactMap { e in
            let act = sanitizeText((e["method"] as? String) ?? (e["action"] as? String) ?? (e["op"] as? String), maxLen: 64)
            let target = sanitizeText(((e["subject"] as? [String: Any])?["label"] as? String) ?? (e["target"] as? String) ?? (e["surface"] as? String), maxLen: 80)
            guard let resolved = act ?? target else { return nil }
            return ThreadScreenCellReceipt(
                action: resolved, target: target,
                status: sanitizeText((e["verdict"] as? String) ?? (e["status"] as? String) ?? (e["outcome"] as? String), maxLen: 32),
                detail: sanitizeText((e["summary"] as? String) ?? (e["error"] as? String) ?? (e["message"] as? String), maxLen: 120)
            )
        }
    }

    private static func resolveDiagnostic(status: ThreadScreenCellStatus, rawStatus: String?, outputRecord: [String: Any]?, item: [String: Any]) -> String? {
        let low = rawStatus?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        let fallback: String? = (low == "deadline" || low == "timeout") ? "Step timed out before finishing."
            : (low == "resource_exhausted" ? "Step reached its resource limit." : (status == .blocked ? "Step was blocked by permissions or focus."
                : (status == .failed ? "Step could not be completed." : (status == .cancelled ? "Step was cancelled." : nil))))
        guard let fallback else { return nil }
        let errObj = (outputRecord?["error"] as? [String: Any]) ?? (item["error"] as? [String: Any])
        for c in [outputRecord?["error"] as? String, errObj?["message"] as? String, item["error"] as? String, outputRecord?["reason"] as? String, outputRecord?["diagnostic"] as? String, outputRecord?["failureMessage"] as? String, outputRecord?["message"] as? String] {
            if let safe = sanitizeText(c, maxLen: 160) { return safe }
        }
        return fallback
    }

    private static let metaTokens = ["screen_run", "goat_screen_run", "mcp__goat__goat_screen_run", "screen_cell", "dynamic_tool", "cua-driver", "cua_driver", "turn_item", "structuredcontent"]
    private static let secretHints = ["password:", "password=", "secret:", "secret=", "token:", "token=", "api_key:", "authorization:", "bearer "]

    private static func sanitizeText(_ raw: String?, maxLen: Int) -> String? {
        guard let raw else { return nil }
        let first = raw.components(separatedBy: .newlines).first ?? raw
        let cleaned = first.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }.map(String.init).joined()
            .replacingOccurrences(of: "\u{2014}", with: " - ").components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty, !(cleaned.hasPrefix("{") && cleaned.hasSuffix("}")), !(cleaned.hasPrefix("[") && cleaned.hasSuffix("]")) else { return nil }
        let lower = cleaned.lowercased()
        guard !metaTokens.contains(where: { lower.contains($0) }), !secretHints.contains(where: { lower.contains($0) }) else { return nil }
        return cleaned.count <= maxLen ? cleaned : "\(String(cleaned.prefix(maxLen - 1)).trimmingCharacters(in: .whitespaces))…"
    }
}
