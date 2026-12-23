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
        isRunning: Bool = false,
        currentPreparationID: String? = nil,
        seenEntryIDs: inout Set<String>,
        entries: inout [ThreadFeedSourceEntry]
    ) {
        let id = (item["id"] as? String) ?? seq.map { "seq-\($0)" } ?? "item-\(index)"
        let bodyType = ((item["type"] as? String) ?? "").lowercased()
        let hostTitle = (item["title"] as? String)?.feedTrimmedNonEmpty ?? ""
        /// How a command, an edit or a search ended. `item_started` items have no outcome yet, and a line of the log is an
        /// item that ended, so only a failure, a refusal or a stop overrides those two.
        func workLifecycle(isError: Bool, exitCode: Int? = nil) -> ThreadFeedLifecycle {
            let reported = Self.projectedLifecycle(
                statusRaw: ((item["status"] as? String) ?? "").lowercased(), isError: isError, exitCode: exitCode
            )
            switch reported {
            case .failed, .declined, .stopped: return reported
            case .inProgress, .idle, .completed: return isRunning ? .inProgress : .completed
            }
        }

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
            let lifecycle = workLifecycle(
                isError: (item["isError"] as? Bool) == true || (item["outputIndicatesFailure"] as? Bool) == true, exitCode: exitCode
            )
            guard seenEntryIDs.insert(id).inserted else { return }
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .commandExecution, lifecycle: lifecycle, action: .command,
                label: hostTitle,
                callText: cmd.isEmpty ? nil : cmd,
                detail: out.isEmpty ? nil : out,
                exitCode: exitCode,
                indicatesFailure: lifecycle == .failed,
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
            let lifecycle = workLifecycle(isError: (item["isError"] as? Bool) == true)
            let failed = lifecycle == .failed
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
                kind: .fileChange, lifecycle: lifecycle, action: .edit,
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
            let lifecycle = workLifecycle(isError: (item["isError"] as? Bool) == true)
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: isWeb ? .webSearch : .fileSearch, lifecycle: lifecycle,
                action: isWeb ? .search : .codeSearch,
                label: hostTitle,
                callText: query,
                detail: formattedResults,
                searchQuery: query,
                searchGlob: glob,
                searchTarget: resolvedTarget,
                indicatesFailure: lifecycle == .failed,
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
            // The calls of a Code Mode cell have a list of their own.
            let otherMeta = outputMeta?.filter { $0.key != "innerCalls" && $0.key != "innerCallsTotal" }
            let out = rawOut ?? toolSummary ?? (otherMeta?.isEmpty == false ? Self.compactOutputMetaSummary(otherMeta) : nil)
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
                    // A step that names no target yet opens the desktop, so its glyph says so.
                    if screenCell.targetKind == nil, screenCell.status == .running { return .device }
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
            let inputObj = (item["input"] as? [String: Any]) ?? (item["arguments"] as? [String: Any])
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
            let goatLabel = screenCell == nil ? GoatToolLabels.label(toolName: name, input: rawInput) : nil
            var activity = ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .dynamicTool, lifecycle: lifecycle, action: action,
                label: goatLabel ?? (hostTitle.isEmpty ? (screenCell?.inlinePrimary ?? name) : hostTitle),
                callText: call,
                detail: ThreadToolImageParser.projectedDetail(item: item, detail: out),
                exitCode: exitCode,
                indicatesFailure: failed,
                isProminentItem: screenCell?.status == .running,
                delegatedChildID: delegatedChildID,
                savedArtifact: savedArtifact,
                outputOmitted: outputOmitted,
                inputSummarized: inputSummarized,
                screenCell: screenCell,
                turnThreadTargets: turnTargets,
                turnThreadCards: turnThreadCards
            )
            if let calls = ThreadCodeModeCalls(outputMeta: outputMeta) { activity.extras = ThreadFeedActivityExtras(codeCalls: calls) }
            entries.append(.activity(activity))
            if let htmlObj = outputMeta?["htmlRender"] as? [String: Any],
               let attID = (htmlObj["attachmentId"] as? String)?.feedTrimmedNonEmpty {
                let retainedID = "html-render:\(id)"
                if seenEntryIDs.insert(retainedID).inserted {
                    let htmlTitle = (htmlObj["title"] as? String)?.feedTrimmedNonEmpty ?? goatLabel ?? (hostTitle.isEmpty ? name : hostTitle)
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
            if let media = ThreadMediaGenCardModel(item: item, itemID: id, toolName: name),
               seenEntryIDs.insert("media-gen:\(id)").inserted {
                // A retained item, so the card stays when its turn folds (RN `viewed-images`, `threadActivity.ts:900-905`).
                entries.append(.item(ThreadFeedRetainedItem(
                    id: "media-gen:\(id)", createdAt: fallbackDate, runID: runID, content: .mediaGen(media)
                )))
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
                kind: .compaction, lifecycle: isRunning ? .inProgress : .completed, action: .other,
                label: isRunning ? "Compacting context" : hostTitle.isEmpty ? "Compacted conversation" : hostTitle,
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
            let retry = ThreadProviderRetry(item["retry"])
            // Every state of a retry has the same id, and the last line tells how it ended.
            let isNew = seenEntryIDs.insert(id).inserted
            guard isNew || (retry != nil && !isRunning) else { return }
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
            let lifecycle: ThreadFeedLifecycle = switch statusRaw {
            case "completed": .completed
            case "running" where retry != nil: runID.map(finishedRunIDs.contains) == true ? .stopped : .inProgress
            case "cancelled", "interrupted": retry == nil ? .failed : .stopped
            default: .failed
            }
            let isUsageLimit = failureClass == "usage_limit" || failureClass == "rate_limit"
            let locale = GoatL10n.activeLocale
            let activity = ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .error, lifecycle: lifecycle, action: .other,
                label: retry?.label(lifecycle, isUsageLimit: isUsageLimit, locale: locale) ?? (hostTitle.isEmpty ? message : hostTitle),
                detail: retry?.detail(message, lifecycle: lifecycle, locale: locale) ?? detail,
                indicatesFailure: lifecycle == .failed,
                isProminentItem: true,
                isUsageLimit: isUsageLimit
            )
            if !isNew, let index = entries.lastIndex(where: { $0.id == id }) {
                entries[index] = .activity(activity)
            } else {
                entries.append(.activity(activity))
            }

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
            var activity = ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .systemNotice, lifecycle: .failed, action: .other,
                label: hostTitle.isEmpty ? errText : hostTitle,
                detail: logText ?? errText,
                indicatesFailure: true,
                isProminentItem: true
            )
            activity.extras = ThreadFeedActivityExtras(
                preparation: ThreadPreparationFailure(item: item, runID: runID, isCurrent: id == currentPreparationID)
            )
            entries.append(.activity(activity))

        case "todo_list":
            // Codex sends each update of a turn's plan as a new line with the same id, so the last one wins.
            let isUpdate = !seenEntryIDs.insert(id).inserted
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
            func list(createdAt: Date) -> ThreadFeedSourceEntry {
                .activity(ThreadFeedActivity(
                    id: id, createdAt: createdAt, runID: runID,
                    kind: .proposedPlan, lifecycle: anyRunning ? .inProgress : .completed, action: .update,
                    label: label,
                    detail: detail,
                    taskList: ThreadFeedTaskList(item: item)
                ))
            }
            guard isUpdate else {
                entries.append(list(createdAt: fallbackDate))
                return
            }
            // A line of the log is newer than the start of the same item.
            guard !isRunning, let index = entries.lastIndex(where: { $0.id == id }),
                  case .activity(let earlier) = entries[index], earlier.kind == .proposedPlan else { return }
            if earlier.runID == runID {
                entries[index] = list(createdAt: earlier.createdAt)
            } else {
                entries.remove(at: index)
                entries.append(list(createdAt: fallbackDate))
            }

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
                detail: screenCell.diagnosticNote,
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
            let turnThreadCard = TurnThreadCardsExtractor.parseThreadCreatedCard(item: item, hostTitle: hostTitle)
            entries.append(.activity(ThreadFeedActivity(
                id: id, createdAt: fallbackDate, runID: runID,
                kind: .threadCreated, lifecycle: .completed, action: .threadCreate,
                label: label,
                detail: targetModel,
                isProminentItem: true,
                notifiedChildThreadID: targetThreadID,
                targetMachineNodeID: targetMachineNodeID,
                targetMachineName: targetMachineName,
                turnThreadTargets: turnTargets,
                turnThreadCards: turnThreadCard.map { [$0] } ?? []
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
