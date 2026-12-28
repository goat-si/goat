import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Thread page (`HostFrame::Page` `lines: Vec<LogLine>`) projection for `LiveGoatCoreClient`.
/// Delegates canonical line classification, ordering, suppression, run lifecycle, and request
/// reconciliation to Rust `R-17C` `wire_project_thread_page_json` on iOS (`canImport(GoatClientCore)`),
/// with logged fallback on unexpected FFI errors so a thread is never silently blanked.
extension LiveGoatCoreClientProjections {
    static func projectThreadPage(
        json: String?,
        activeMarkdownOverride: String?,
        includeWorkItemsAsMessages: Bool = false
    ) -> (messages: [ThreadMessageItem], maxSeq: UInt64, hasOpenRun: Bool, sawRunLifecycle: Bool) {
        let root = parseJSONObject(json)
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let inheritedEntries = extractInheritedHistoryLines(from: pageObj, root: root)
        let unsortedEntries = (pageObj?["lines"] as? [[String: Any]]) ?? (pageObj?["items"] as? [[String: Any]]) ?? (pageObj?["messages"] as? [[String: Any]]) ?? []
        #if canImport(GoatClientCore)
        if let json, root != nil {
            let ownSorted = sortedEntriesBySeqAscending(unsortedEntries)
            if let projected = projectThreadPageViaRust(
                rawPageJSON: json, ownSortedEntries: ownSorted, inheritedEntries: inheritedEntries,
                activeMarkdownOverride: activeMarkdownOverride, includeWorkItemsAsMessages: includeWorkItemsAsMessages
            ) {
                return projected
            }
            return projectThreadPageLocal(
                ownSortedEntries: ownSorted, inheritedEntries: inheritedEntries,
                activeMarkdownOverride: activeMarkdownOverride, includeWorkItemsAsMessages: includeWorkItemsAsMessages
            )
        }
        return ([], 0, false, false)
        #else
        return projectThreadPage(lines: unsortedEntries, inheritedLines: inheritedEntries, activeMarkdownOverride: activeMarkdownOverride, includeWorkItemsAsMessages: includeWorkItemsAsMessages)
        #endif
    }

    static func projectThreadPage(
        lines unsortedEntries: [[String: Any]],
        inheritedLines inheritedEntries: [[String: Any]] = [],
        activeMarkdownOverride: String?,
        includeWorkItemsAsMessages: Bool = false
    ) -> (messages: [ThreadMessageItem], maxSeq: UInt64, hasOpenRun: Bool, sawRunLifecycle: Bool) {
        let ownSortedEntries = sortedEntriesBySeqAscending(unsortedEntries)
        #if canImport(GoatClientCore)
        var synthPage: [String: Any] = ["lines": ownSortedEntries]
        if !inheritedEntries.isEmpty { synthPage["inheritedHistory"] = ["status": "resolved", "segments": [["lines": inheritedEntries]]] }
        if JSONSerialization.isValidJSONObject(synthPage),
           let data = try? JSONSerialization.data(withJSONObject: synthPage),
           let rawJSON = String(data: data, encoding: .utf8),
           let projected = projectThreadPageViaRust(
               rawPageJSON: rawJSON, ownSortedEntries: ownSortedEntries, inheritedEntries: inheritedEntries,
               activeMarkdownOverride: activeMarkdownOverride, includeWorkItemsAsMessages: includeWorkItemsAsMessages
           ) {
            return projected
        }
        #endif
        return projectThreadPageLocal(
            ownSortedEntries: ownSortedEntries, inheritedEntries: inheritedEntries,
            activeMarkdownOverride: activeMarkdownOverride, includeWorkItemsAsMessages: includeWorkItemsAsMessages
        )
    }

    #if canImport(GoatClientCore)
    private struct ScopedSeqKey: Hashable { let fromInherited: Bool; let seq: UInt64 }

    private static func projectThreadPageViaRust(
        rawPageJSON: String, ownSortedEntries: [[String: Any]], inheritedEntries: [[String: Any]],
        activeMarkdownOverride: String?, includeWorkItemsAsMessages: Bool
    ) -> (messages: [ThreadMessageItem], maxSeq: UInt64, hasOpenRun: Bool, sawRunLifecycle: Bool)? {
        let projectedJSON: String?
        do {
            projectedJSON = try MobileWireFeedBridge.projectThreadPageJSON(
                rawPageJSON: rawPageJSON, activeMarkdownOverride: activeMarkdownOverride, includeWorkItems: includeWorkItemsAsMessages
            )
        } catch {
            GoatCoreLog.warning("wireProjectThreadPageJson failed; falling back to local projector: \(error)")
            return nil
        }
        guard let projectedJSON, let root = parseJSONObject(projectedJSON), let rustItems = root["items"] as? [[String: Any]] else {
            return nil
        }

        let rawEntries = inheritedEntries + ownSortedEntries
        let inheritedCount = inheritedEntries.count
        let inputAttributionByID = collectInputAttributions(from: rawEntries)
        let contextRecordsByInputID = collectContextRecordsByInputID(from: rawEntries)
        let (scopedReq, runlessReq) = buildHostRequestItemMaps(rawEntries: rawEntries, inheritedCount: inheritedCount)

        // Key raw entries by (fromInherited, seq), by entry/item IDs, and by resolved host requestId
        // so inherited/own seq=1 collisions, unsequenced lines, and merged request cards never drop.
        var rawByScopedSeq: [ScopedSeqKey: [String: Any]] = [:]
        var rawByID: [String: [String: Any]] = [:]
        var rawRequestsByID: [String: [(entry: [String: Any], typeTag: String)]] = [:]
        for (idx, entry) in rawEntries.enumerated() {
            let fromInherited = idx < inheritedCount
            if let seq = uint64Value(entry["seq"]) { rawByScopedSeq[ScopedSeqKey(fromInherited: fromInherited, seq: seq)] = entry }
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            let nested = entry["item"] as? [String: Any]
            for key in [entry["id"], entry["inputId"], entry["messageId"], entry["requestId"], nested?["id"], nested?["messageId"], nested?["requestId"]] {
                if let k = (key as? String)?.pageTrimmedNonEmpty { rawByID[k] = entry }
            }
            if tag == "request.opened" || tag == "request_opened", let rid = (entry["requestId"] as? String)?.pageTrimmedNonEmpty ?? (entry["id"] as? String)?.pageTrimmedNonEmpty {
                rawRequestsByID[rid, default: []].append((entry, "request.opened"))
            } else if tag == "item.completed", let nested {
                let body = ((nested["type"] as? String) ?? "").lowercased()
                if body == "approval_request" || body == "user_input_request" {
                    let itemID = (nested["id"] as? String) ?? uint64Value(entry["seq"]).map { "seq-\($0)" } ?? "item-\(idx)"
                    let runID = (entry["runId"] as? String)?.pageTrimmedNonEmpty ?? (nested["runId"] as? String)?.pageTrimmedNonEmpty
                    let reqID = scopedReq["\(runID ?? "")\u{0000}\(itemID)"] ?? (runID == nil ? runlessReq[itemID] : nil) ?? (nested["requestId"] as? String) ?? itemID
                    var enriched = nested
                    enriched["requestId"] = reqID
                    rawRequestsByID[reqID, default: []].append((enriched, body))
                }
            }
        }

        var messages: [ThreadMessageItem] = []
        messages.reserveCapacity(rustItems.count)
        var deferredStreamingTail: ThreadMessageItem?

        for item in rustItems {
            let id = (item["id"] as? String) ?? "", kind = (item["eventKind"] as? String) ?? ""
            let roleStr = ((item["role"] as? String) ?? "").lowercased(), text = (item["text"] as? String) ?? ""
            let fromInherited = (item["fromInheritedHistory"] as? Bool) ?? false
            let tsDate = uint64Value(item["timestampMs"]).map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
            let rawEntry = uint64Value(item["seq"]).flatMap { rawByScopedSeq[ScopedSeqKey(fromInherited: fromInherited, seq: $0)] } ?? rawByID[id]
            let itemSource = (rawEntry?["item"] as? [String: Any]) ?? rawEntry

            if kind == "streaming_tail" {
                deferredStreamingTail = ThreadMessageItem(id: id.isEmpty ? "streaming-tail" : id, role: .assistant, authorLabel: "GOAT", body: text, timestampLabel: "", isStreaming: true, localTime: .now)
                continue
            }
            if kind == "request_opened" || kind == "item_completed:approval_request" || kind == "item_completed:user_input_request" {
                if (item["isNoticeOnly"] as? Bool) == true {
                    if !fromInherited, (item["resolved"] as? Bool) != true {
                        appendHookTrustNotice(requestID: (item["hostRequestId"] as? String)?.pageTrimmedNonEmpty, createdAt: tsDate, into: &messages)
                    }
                    continue
                }
                // The parent thread's open request (`withoutOpenRequests`).
                if fromInherited, (item["resolved"] as? Bool) != true { continue }
                let hostReqID = (item["hostRequestId"] as? String)?.pageTrimmedNonEmpty
                let candidates = hostReqID.flatMap { rawRequestsByID[$0] } ?? []
                if !candidates.isEmpty {
                    for cand in candidates {
                        if let a = parseInlineApproval(cand.entry, typeTag: cand.typeTag) { attachInlineApproval(a, createdAt: tsDate, updatedAt: tsDate, into: &messages) }
                        if let q = parseAskRequest(cand.entry, typeTag: cand.typeTag) { attachAskRequest(q, createdAt: tsDate, updatedAt: tsDate, into: &messages) }
                    }
                } else if let hostReqID {
                    var synthetic = itemSource ?? item
                    if synthetic["requestId"] == nil { synthetic["requestId"] = hostReqID }
                    let tag = kind == "request_opened" ? "request.opened" : kind
                    if let a = parseInlineApproval(synthetic, typeTag: tag) { attachInlineApproval(a, createdAt: tsDate, updatedAt: tsDate, into: &messages) }
                    if let q = parseAskRequest(synthetic, typeTag: tag) { attachAskRequest(q, createdAt: tsDate, updatedAt: tsDate, into: &messages) }
                }
                if let res = item["resolution"] as? [String: Any], (item["resolved"] as? Bool) == true { applyRequestResolution(res, into: &messages) }
                continue
            }
            if kind == "item_completed:proposed_plan" {
                if !text.isEmpty { messages.append(ThreadMessageItem(id: id, role: .assistant, authorLabel: "Plan", body: text, timestampLabel: "", isStreaming: false, createdAt: tsDate, updatedAt: tsDate, proposedPlan: ThreadProposedPlanCard(planID: id, markdown: text, status: .pending)).hosted(as: hostMessageID(of: rawEntry, isInherited: fromInherited))) }
                continue
            }
            if kind == "item_completed:command_execution" {
                guard includeWorkItemsAsMessages else { continue }
                let cmd = (itemSource?["input"] as? String) ?? text, out = (itemSource?["output"] as? String) ?? ""
                messages.append(ThreadMessageItem(id: id, role: .tool, authorLabel: "Command", body: out.isEmpty ? cmd : "\(cmd)\n\(out)", timestampLabel: "", isStreaming: false, createdAt: tsDate, updatedAt: tsDate))
                continue
            }
            if kind.hasPrefix("item_completed:") && kind != "item_completed:user_message" && kind != "item_completed:assistant_message" { continue }

            var role: ThreadMessageRole = roleStr == "human" ? .user : (roleStr == "assistant" ? .assistant : (roleStr == "tool" ? .tool : .system))
            var attr: ThreadInputAttribution? = role == .user ? .human : (roleStr == "agent" ? .agent : nil)
            var taskID: String?, sender: String?
            if ["input_accepted", "item_completed:user_message", "legacy:user", "legacy:user_message", "legacy:human"].contains(kind), let src = itemSource {
                let res = resolveInputAttribution(entry: src, inherited: inputAttributionByID[id])
                role = res.role; attr = res.attribution; taskID = res.scheduledTaskId
                sender = recordedSender(src, attribution: attr, inherited: inputAttributionByID[id])
            }
            let defaultAuthor: String = attr == .automation ? "Automation"
                : (role == .user ? "You" : (role == .assistant ? "GOAT" : (role == .tool ? "Tool" : "System")))
            let author = (rawEntry?["author"] as? String) ?? defaultAuthor
            let inlineIDs = inlineAttachmentIDs(
                text: text,
                context: itemSource?["context"] ?? rawEntry?["context"],
                contextRecords: itemSource?["contextRecords"] ?? rawEntry?["contextRecords"] ?? contextRecordsByInputID[id]
            )
            let resolvedID = (kind == "user_notified" && (rawEntry?["id"] as? String)?.pageTrimmedNonEmpty == nil)
                ? (uint64Value(item["seq"]).map { "user-notified-\($0)" } ?? id)
                : id
            messages.append(ThreadMessageItem(
                id: resolvedID, role: role, authorLabel: author, body: text, timestampLabel: "",
                isStreaming: (item["streaming"] as? Bool) ?? false, createdAt: tsDate, updatedAt: tsDate,
                attachments: decodeMessageAttachments(item["attachments"]), inlineAttachmentIDs: inlineIDs,
                inputAttribution: attr, scheduledTaskId: taskID
            ).sent(byThread: sender).hosted(as: hostMessageID(of: rawEntry, isInherited: fromInherited)).woken(by: rawEntry))
        }

        // Hydrate iOS-specific parity cards BEFORE appending `streaming-tail` so cards attach to real messages.
        let lastOwnCP = ownSortedEntries.lastIndex(where: { (($0["type"] as? String) ?? "").lowercased() == "checkpoint" }).map { inheritedCount + $0 }
        for (idx, entry) in rawEntries.enumerated() {
            let tag = ((entry["type"] as? String) ?? "").lowercased(), (cDate, uDate) = parseDates(entry)
            if tag == "checkpoint", idx >= inheritedCount, idx == lastOwnCP { hydrateCheckpointOpenRequests(entry, into: &messages) }
            else if tag == "request.opened" || tag == "request_opened" {
                if let s = parseSecretRequestCard(entry, typeTag: tag) { attachSecretRequest(s, createdAt: cDate, updatedAt: uDate, into: &messages) }
                if let h = parseHumanHandoffCard(entry, typeTag: tag) { attachHumanHandoff(h, createdAt: cDate, updatedAt: uDate, into: &messages) }
            } else if tag == "item.completed", let nested = entry["item"] as? [String: Any] {
                let body = ((nested["type"] as? String) ?? "").lowercased()
                let itemID = (nested["id"] as? String) ?? uint64Value(entry["seq"]).map { "seq-\($0)" } ?? "item-\(idx)"
                let rid = (entry["runId"] as? String)?.pageTrimmedNonEmpty ?? (nested["runId"] as? String)?.pageTrimmedNonEmpty
                let reqID = scopedReq["\(rid ?? "")\u{0000}\(itemID)"] ?? (rid == nil ? runlessReq[itemID] : nil) ?? (nested["requestId"] as? String) ?? itemID
                let nd = parseDates(nested)
                if body == "secret_request", let c = parseSecretRequestCard(nested, typeTag: body, resolvedRequestID: reqID) { attachSecretRequest(c, createdAt: nd.createdAt ?? cDate, updatedAt: nd.updatedAt ?? uDate, into: &messages) }
                else if body == "human_handoff", let c = parseHumanHandoffCard(nested, typeTag: body, resolvedRequestID: reqID) { attachHumanHandoff(c, createdAt: nd.createdAt ?? cDate, updatedAt: nd.updatedAt ?? uDate, into: &messages) }
            } else if tag == "request.resolved" || tag == "request_resolved" {
                applyRequestResolution(entry, into: &messages)
            }
        }
        if let usageLimit = projectUsageLimitRecovery(from: ownSortedEntries) { attachUsageLimitRecovery(usageLimit, createdAt: nil, updatedAt: nil, into: &messages) }
        if let tail = deferredStreamingTail { messages.append(tail) }

        let cursors = root["cursors"] as? [String: Any], meta = root["metadata"] as? [String: Any]
        if let projectedTodo = meta?["todoList"] as? [String: Any] {
            ThreadProjectedTodoListCache.shared.record(projectedTodoJSON: projectedTodo)
        }
        return (
            messages.markingSteers(from: rawEntries).markingRequests(from: rawEntries).markingQuotes(from: rawEntries),
            uint64Value(cursors?["maxSeq"]) ?? ownSortedEntries.compactMap { uint64Value($0["seq"]) }.max() ?? 0,
            (meta?["hasOpenRun"] as? Bool) ?? false,
            (meta?["sawRunLifecycle"] as? Bool) ?? false
        )
    }
    #endif

    // MARK: - Local / SwiftPM Fallback Projector

    private static func projectThreadPageLocal(
        ownSortedEntries: [[String: Any]], inheritedEntries: [[String: Any]],
        activeMarkdownOverride: String?, includeWorkItemsAsMessages: Bool
    ) -> (messages: [ThreadMessageItem], maxSeq: UInt64, hasOpenRun: Bool, sawRunLifecycle: Bool) {
        let rawEntries = inheritedEntries + ownSortedEntries
        let maxSeq = ownSortedEntries.compactMap { uint64Value($0["seq"]) }.max() ?? 0
        let inheritedCount = inheritedEntries.count
        let (scopedReq, runlessReq) = buildHostRequestItemMaps(rawEntries: rawEntries, inheritedCount: inheritedCount)
        let finishedRuns = Set(rawEntries.compactMap { (($0["type"] as? String) ?? "").lowercased() == "run.finished" ? ($0["runId"] as? String)?.pageTrimmedNonEmpty : nil })
        let completedByRun = collectCompletedAssistantTextsByRun(from: rawEntries)
        let inputAttrByID = collectInputAttributions(from: rawEntries)
        let inputAttsByID = collectInputAttachments(from: rawEntries)
        let ctxByInputID = collectContextRecordsByInputID(from: rawEntries)
        let (coveredIDs, suppressedIDs) = collectCoveredAndSuppressedInputIDs(from: rawEntries)
        let lastOwnCP = ownSortedEntries.lastIndex(where: { (($0["type"] as? String) ?? "").lowercased() == "checkpoint" }).map { inheritedCount + $0 }

        var messages: [ThreadMessageItem] = []
        messages.reserveCapacity(rawEntries.count)
        var activeRunID: String?, sawRunLifecycle = false

        for (index, entry) in rawEntries.enumerated() {
            if index == inheritedCount && inheritedCount > 0 { activeRunID = nil; sawRunLifecycle = false }
            let tag = ((entry["type"] as? String) ?? (entry["role"] as? String) ?? "").lowercased()
            if tag == "run.started", let rid = (entry["runId"] as? String)?.pageTrimmedNonEmpty { sawRunLifecycle = true; activeRunID = rid; continue }
            if tag == "run.finished" {
                sawRunLifecycle = true
                let fid = (entry["runId"] as? String)?.pageTrimmedNonEmpty
                if fid == nil || activeRunID == nil || activeRunID == fid { activeRunID = nil }
                continue
            }
            if tag == "checkpoint" { if index >= inheritedCount, index == lastOwnCP { hydrateCheckpointOpenRequests(entry, into: &messages) }; continue }
            if tag == "request.resolved" || tag == "request_resolved" { applyRequestResolution(entry, into: &messages); continue }
            if ignoredLogLineTypes.contains(tag) { continue }
            if tag == "input.accepted", let iid = (entry["inputId"] as? String) ?? (entry["id"] as? String), coveredIDs.contains(iid) || suppressedIDs.contains(iid) { continue }

            let (cDate, uDate) = parseDates(entry)
            if tag == "item.completed", let nested = entry["item"] as? [String: Any] {
                let rid = (entry["runId"] as? String)?.pageTrimmedNonEmpty ?? (nested["runId"] as? String)?.pageTrimmedNonEmpty ?? activeRunID
                let nd = parseDates(nested)
                appendCompletedItemLocal(
                    nested, seq: uint64Value(entry["seq"]), index: index, runID: rid, finishedRuns: finishedRuns,
                    inputAttrByID: inputAttrByID, inputAttsByID: inputAttsByID, ctxByInputID: ctxByInputID,
                    createdAt: nd.createdAt ?? cDate, updatedAt: nd.updatedAt ?? uDate,
                    scopedReq: scopedReq, runlessReq: runlessReq, includeWork: includeWorkItemsAsMessages, into: &messages
                )
                continue
            }
            if tag == "user.notified" {
                if let msg = projectUserNotifiedEntry(entry, index: index, runID: (entry["runId"] as? String)?.pageTrimmedNonEmpty, createdAt: cDate, updatedAt: uDate, completedAssistantTextsByRun: completedByRun) { messages.append(msg.hosted(as: hostMessageID(of: entry, isInherited: index < inheritedCount))) }
                continue
            }
            if tag == "request.opened" || tag == "request_opened" {
                if isHookTrustRequest(entry) {
                    let requestID = entry["requestId"] as? String
                    if index >= inheritedCount, !rawEntries.contains(where: { ($0["type"] as? String) == "request.resolved" && ($0["requestId"] as? String) == requestID }) {
                        appendHookTrustNotice(requestID: requestID, createdAt: cDate, into: &messages)
                    }
                    continue
                }
                if let a = parseInlineApproval(entry, typeTag: tag) { attachInlineApproval(a, createdAt: cDate, updatedAt: uDate, into: &messages) }
                if let q = parseAskRequest(entry, typeTag: tag) { attachAskRequest(q, createdAt: cDate, updatedAt: uDate, into: &messages) }
                if let s = parseSecretRequestCard(entry, typeTag: tag) { attachSecretRequest(s, createdAt: cDate, updatedAt: uDate, into: &messages) }
                if let h = parseHumanHandoffCard(entry, typeTag: tag) { attachHumanHandoff(h, createdAt: cDate, updatedAt: uDate, into: &messages) }
                continue
            }

            let isInput = tag == "input.accepted" || tag == "user_message" || tag == "user"
            let seqFallback = uint64Value(entry["seq"]).map { "seq-\($0)" } ?? "msg-\(index)"
            let id: String
            if tag == "input.accepted" { id = (entry["inputId"] as? String) ?? (entry["id"] as? String) ?? seqFallback }
            else if tag == "user_message" { id = (entry["messageId"] as? String)?.pageTrimmedNonEmpty ?? (entry["id"] as? String) ?? seqFallback }
            else { id = (entry["id"] as? String) ?? (entry["inputId"] as? String) ?? (entry["itemId"] as? String) ?? (entry["requestId"] as? String) ?? seqFallback }
            let inherited = isInput ? (inputAttrByID[id] ?? (entry["id"] as? String)?.pageTrimmedNonEmpty.flatMap { inputAttrByID[$0] }) : nil
            let resInput = isInput ? resolveInputAttribution(entry: entry, inherited: inherited) : nil
            let fallbackRole: ThreadMessageRole? = switch tag {
            case "assistant_message", "assistant", "proposed_plan": .assistant
            case "tool", "tool_call", "command_execution", "dynamic_tool": .tool
            case "system", "system_notice", "status", "error": .system
            default: (tag.contains("approval") || tag.contains("permission") || tag.contains("question") || tag.contains("decision")) ? .assistant : nil
            }
            guard let role = resInput?.role ?? fallbackRole else { continue }
            let text = extractLineBody(entry), approval = parseInlineApproval(entry, typeTag: tag), ask = parseAskRequest(entry, typeTag: tag)
            let atts = decodeMessageAttachments(entry["attachments"])
            if text.isEmpty && atts.isEmpty {
                if let approval { attachInlineApproval(approval, createdAt: cDate, updatedAt: uDate, into: &messages) }
                else if let ask { attachAskRequest(ask, createdAt: cDate, updatedAt: uDate, into: &messages) }
                continue
            }
            let defaultAuthor: String = resInput?.attribution == .automation ? "Automation"
                : (role == .user ? "You" : (role == .assistant ? "GOAT" : (role == .tool ? "Tool" : "System")))
            messages.append(ThreadMessageItem(
                id: id, role: role, authorLabel: (entry["author"] as? String) ?? defaultAuthor, body: text, timestampLabel: "",
                isStreaming: (entry["streaming"] as? Bool) ?? (entry["isStreaming"] as? Bool) ?? false,
                createdAt: cDate, updatedAt: uDate ?? cDate, inlineApproval: approval, askRequest: ask, attachments: atts,
                inlineAttachmentIDs: inlineAttachmentIDs(text: text, context: entry["context"], contextRecords: entry["contextRecords"]),
                inputAttribution: resInput?.attribution, scheduledTaskId: resInput?.scheduledTaskId
            ).sent(byThread: recordedSender(entry, attribution: resInput?.attribution, inherited: inherited)).hosted(as: GoatQuoteLog.messageID(of: entry)).woken(by: entry))
        }

        if let usageLimit = projectUsageLimitRecovery(from: ownSortedEntries) { attachUsageLimitRecovery(usageLimit, createdAt: nil, updatedAt: nil, into: &messages) }
        let hasOpenRun = activeRunID != nil
        if let override = activeMarkdownOverride, !override.isEmpty, !(sawRunLifecycle && !hasOpenRun) {
            let trimmed = override.trimmingCharacters(in: .whitespacesAndNewlines)
            let covered = !trimmed.isEmpty && messages.contains { $0.role == .assistant && !$0.isStreaming && ($0.body.trimmingCharacters(in: .whitespacesAndNewlines) == trimmed || $0.body.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix(trimmed)) }
            if let idx = messages.lastIndex(where: { $0.role == .assistant && $0.isStreaming }) { messages[idx] = messages[idx].replacing(body: override, isStreaming: true) }
            else if !covered, !trimmed.isEmpty { messages.append(ThreadMessageItem(id: "streaming-tail", role: .assistant, authorLabel: "GOAT", body: override, timestampLabel: "", isStreaming: true, localTime: .now)) }
        }
        return (
            messages.markingSteers(from: rawEntries).markingRequests(from: rawEntries).markingQuotes(from: rawEntries),
            maxSeq, hasOpenRun, sawRunLifecycle
        )
    }

    private static let ignoredLogLineTypes: Set<String> = [
        "thread.created", "thread.changed", "run.started", "run.accepted", "run.finished",
        "input.delivered", "input.changed", "input.steering", "input.steer_read",
        "input.cancelled", "input.dropped", "checkpoint", "goal.updated",
        "provider.switched", "session.cleared", "branch.switched", "child.started", "child.reported",
    ]

    private static func appendCompletedItemLocal(
        _ item: [String: Any], seq: UInt64?, index: Int, runID: String?, finishedRuns: Set<String>,
        inputAttrByID: [String: InputAttribution], inputAttsByID: [String: [ThreadMessageAttachment]],
        ctxByInputID: [String: [[String: Any]]], createdAt: Date?, updatedAt: Date?,
        scopedReq: [String: String], runlessReq: [String: String], includeWork: Bool, into messages: inout [ThreadMessageItem]
    ) {
        let id = (item["id"] as? String) ?? seq.map { "seq-\($0)" } ?? "item-\(index)"
        let reqID = scopedReq["\(runID ?? "")\u{0000}\(id)"] ?? (runID == nil ? runlessReq[id] : nil) ?? (item["requestId"] as? String) ?? id
        let body = ((item["type"] as? String) ?? "").lowercased()
        switch body {
        case "user_message":
            let text = (item["text"] as? String) ?? "", msgID = (item["messageId"] as? String)?.pageTrimmedNonEmpty ?? id
            let decoded = decodeMessageAttachments(item["attachments"])
            let atts = decoded.isEmpty ? (inputAttsByID[msgID] ?? inputAttsByID[id] ?? []) : decoded
            guard !text.isEmpty || !atts.isEmpty else { return }
            let res = resolveInputAttribution(entry: item, inherited: inputAttrByID[msgID] ?? inputAttrByID[id])
            messages.append(ThreadMessageItem(
                id: msgID, role: res.role, authorLabel: res.attribution == .automation ? "Automation" : (res.role == .user ? "You" : "System"),
                body: text, timestampLabel: "", isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt, attachments: atts,
                inlineAttachmentIDs: inlineAttachmentIDs(text: text, context: item["context"], contextRecords: item["contextRecords"] ?? ctxByInputID[msgID] ?? ctxByInputID[id]),
                inputAttribution: res.attribution, scheduledTaskId: res.scheduledTaskId
            ).sent(byThread: recordedSender(item, attribution: res.attribution, inherited: inputAttrByID[msgID] ?? inputAttrByID[id])).hosted(as: GoatQuoteLog.itemID(item)))
        case "assistant_message":
            let text = (item["text"] as? String) ?? "", atts = decodeMessageAttachments(item["attachments"])
            guard !text.isEmpty || !atts.isEmpty else { return }
            let streaming = (runID.map { finishedRuns.contains($0) } ?? false) ? false : ((item["streaming"] as? Bool) ?? false)
            messages.append(ThreadMessageItem(id: id, role: .assistant, authorLabel: "GOAT", body: text, timestampLabel: "", isStreaming: streaming, createdAt: createdAt, updatedAt: updatedAt ?? createdAt, attachments: atts, inlineAttachmentIDs: inlineAttachmentIDs(text: text, context: item["context"], contextRecords: item["contextRecords"])).hosted(as: GoatQuoteLog.itemID(item)))
        case "proposed_plan":
            let md = (item["markdown"] as? String) ?? ""
            if !md.isEmpty { messages.append(ThreadMessageItem(id: id, role: .assistant, authorLabel: "Plan", body: md, timestampLabel: "", isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt, proposedPlan: ThreadProposedPlanCard(planID: id, markdown: md, status: .pending)).hosted(as: GoatQuoteLog.itemID(item))) }
        case "secret_request":
            if let c = parseSecretRequestCard(item, typeTag: body, resolvedRequestID: reqID) { attachSecretRequest(c, createdAt: createdAt, updatedAt: updatedAt, into: &messages) }
        case "human_handoff":
            if let c = parseHumanHandoffCard(item, typeTag: body, resolvedRequestID: reqID) { attachHumanHandoff(c, createdAt: createdAt, updatedAt: updatedAt, into: &messages) }
        case "command_execution":
            guard includeWork else { return }
            let cmd = (item["input"] as? String) ?? "", out = (item["output"] as? String) ?? ""
            messages.append(ThreadMessageItem(id: id, role: .tool, authorLabel: "Command", body: out.isEmpty ? cmd : "\(cmd)\n\(out)", timestampLabel: "", isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt))
        case "approval_request":
            let k = ((item["requestKind"] as? String) ?? "").lowercased()
            guard k != "codex-hooks" && k != "codex_hooks" else { return }
            let facts = approvalFacts(item)
            var card = ThreadInlineApprovalCard(decisionID: reqID, title: approvalTitle(for: item["requestKind"] as? String, fallback: item["title"] as? String), summary: (item["prompt"] as? String) ?? (item["reason"] as? String) ?? "Approval required", requiresBiometricApproval: false, resolutionLabel: nil, options: facts.options, canRespond: facts.canRespond, supportsFeedback: facts.supportsFeedback, singleCallOnly: facts.singleCallOnly)
            card.codeCell = facts.codeCell
            attachInlineApproval(card, createdAt: createdAt, updatedAt: updatedAt, into: &messages)
        case "user_input_request":
            let qs = parseUserInputQuestions(item["questions"] as? [[String: Any]])
            let canRespond = questionCanRespond(item)
            let card: ThreadAskRequestCard = !qs.isEmpty
                ? ThreadAskRequestCard(decisionID: reqID, questions: qs, dismissible: (item["dismissible"] as? Bool) ?? true, canRespond: canRespond, answeredText: nil)
                : ThreadAskRequestCard(decisionID: reqID, questions: [ThreadUserInputQuestion(id: reqID, header: "", question: ((item["questions"] as? [[String: Any]])?.first?["question"] as? String) ?? GoatL10n.sourceText("Input requested"), options: (((item["questions"] as? [[String: Any]])?.first?["options"] as? [[String: Any]]) ?? []).compactMap { ($0["label"] as? String) ?? ($0["value"] as? String) }.map { ThreadUserInputOption(label: $0) })], canRespond: canRespond)
            attachAskRequest(card, createdAt: createdAt, updatedAt: updatedAt, into: &messages)
        default: break
        }
    }

    // MARK: - Shared Request Attachment, Resolution & Input Coverage Helpers

    private static func buildHostRequestItemMaps(rawEntries: [[String: Any]], inheritedCount: Int) -> ([String: String], [String: String]) {
        var scoped: [String: String] = [:], runless: [String: String] = [:]
        func record(_ req: [String: Any]) {
            guard let reqID = req["requestId"] as? String, !reqID.isEmpty,
                  let itemID = (req["itemId"] as? String)?.pageTrimmedNonEmpty ?? ((req["item"] as? [String: Any])?["id"] as? String)?.pageTrimmedNonEmpty else { return }
            let rid = (req["runId"] as? String)?.pageTrimmedNonEmpty
            scoped["\(rid ?? "")\u{0000}\(itemID)"] = reqID
            if rid == nil { runless[itemID] = reqID }
        }
        for (idx, entry) in rawEntries.enumerated() {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "request.opened" || tag == "request_opened" { record(entry) }
            else if idx >= inheritedCount, tag == "checkpoint", let reqs = (entry["fold"] as? [String: Any])?["openRequests"] as? [[String: Any]] { reqs.forEach(record) }
        }
        return (scoped, runless)
    }

    static func collectCoveredAndSuppressedInputIDs(from rawEntries: [[String: Any]]) -> (coveredIDs: Set<String>, suppressedIDs: Set<String>) {
        var covered: Set<String> = [], suppressed: Set<String> = []
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "input.cancelled" || tag == "input.dropped"
                || (tag == "input.changed" && (entry["cancelled"] as? Bool) == true)
                || (tag == "input.delivered" && ((entry["outcome"] as? String)?.lowercased() == "refused")) {
                if let iid = (entry["inputId"] as? String) ?? (entry["id"] as? String), !iid.isEmpty { suppressed.insert(iid) }
            } else if tag == "item.completed", let nested = entry["item"] as? [String: Any], ((nested["type"] as? String) ?? "").lowercased() == "user_message" {
                if let mid = nested["messageId"] as? String, !mid.isEmpty { covered.insert(mid) }
                if let id = nested["id"] as? String, !id.isEmpty { covered.insert(id) }
            } else if tag == "user_message" {
                if let mid = entry["messageId"] as? String, !mid.isEmpty { covered.insert(mid) }
                if let id = entry["id"] as? String, !id.isEmpty { covered.insert(id) }
            }
        }
        return (covered, suppressed)
    }

    static func attachInlineApproval(_ card: ThreadInlineApprovalCard, createdAt: Date?, updatedAt: Date?, into messages: inout [ThreadMessageItem]) {
        if let idx = messages.firstIndex(where: { $0.inlineApproval?.decisionID == card.decisionID }) {
            let ex = messages[idx].inlineApproval
            var merged = ThreadInlineApprovalCard(
                decisionID: card.decisionID,
                title: (ex?.title == "Approval required" && card.title != "Approval required") ? card.title : (ex?.title ?? card.title),
                summary: (ex?.summary.count ?? 0) >= card.summary.count ? (ex?.summary ?? card.summary) : card.summary,
                requiresBiometricApproval: false, resolutionLabel: card.resolutionLabel ?? ex?.resolutionLabel,
                options: card.options.isEmpty ? (ex?.options ?? []) : card.options,
                // A dead request stays dead: a second copy that says nothing about it does not revive it.
                canRespond: (ex?.canRespond ?? true) && card.canRespond,
                supportsFeedback: (ex?.supportsFeedback ?? true) && card.supportsFeedback,
                singleCallOnly: (ex?.singleCallOnly ?? false) || card.singleCallOnly
            )
            merged.codeCell = card.codeCell ?? ex?.codeCell
            messages[idx] = messages[idx].replacing(inlineApproval: merged)
            return
        }
        if let idx = messages.lastIndex(where: { $0.inlineApproval == nil }) { messages[idx] = messages[idx].replacing(inlineApproval: card); return }
        messages.append(ThreadMessageItem(id: "request-approval-\(card.decisionID)", role: .assistant, authorLabel: "Approval", body: "", timestampLabel: "", isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt, inlineApproval: card))
    }

    static func attachAskRequest(_ card: ThreadAskRequestCard, createdAt: Date?, updatedAt: Date?, into messages: inout [ThreadMessageItem]) {
        if let idx = messages.firstIndex(where: { $0.askRequest?.decisionID == card.decisionID }) {
            let ex = messages[idx].askRequest, richer = isRicherAskCard(incoming: card, existing: ex)
            let canRespond = (ex?.canRespond ?? true) && card.canRespond
            if richer || (ex?.answeredText == nil && card.answeredText != nil) || canRespond != ex?.canRespond {
                messages[idx] = messages[idx].replacing(askRequest: ThreadAskRequestCard(
                    decisionID: card.decisionID, questions: richer ? card.questions : (ex?.questions ?? card.questions),
                    dismissible: richer ? card.dismissible : (ex?.dismissible ?? card.dismissible),
                    canRespond: canRespond,
                    answeredText: card.answeredText ?? ex?.answeredText
                ))
            }
            return
        }
        if let idx = messages.lastIndex(where: { $0.askRequest == nil }) { messages[idx] = messages[idx].replacing(askRequest: card); return }
        messages.append(ThreadMessageItem(id: "request-ask-\(card.decisionID)", role: .assistant, authorLabel: "Question", body: "", timestampLabel: "", isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt, askRequest: card))
    }

    private static func applyRequestResolution(_ entry: [String: Any], into messages: inout [ThreadMessageItem]) {
        guard let reqID = (entry["requestId"] as? String)?.pageTrimmedNonEmpty else { return }
        let outcome = ((entry["outcome"] as? String) ?? (entry["rawOutcome"] as? String) ?? "").lowercased()
        let label: String = switch outcome {
        case "accept", "acceptforsession", "acceptalways", "approved": "Approved"
        case "decline", "denied": "Denied"
        case "cancel", "cancelled", "withdrawn", "expired": "Cancelled"
        case "answered", "decided": (entry["text"] as? String)?.pageTrimmedNonEmpty ?? (entry["resolvedAnswerSummary"] as? String)?.pageTrimmedNonEmpty ?? "Answered"
        default: outcome.isEmpty ? "Resolved" : outcome.capitalized
        }
        for idx in messages.indices {
            if let a = messages[idx].inlineApproval, a.decisionID == reqID {
                messages[idx] = messages[idx].replacing(inlineApproval: a.resolved(label))
            }
            if let q = messages[idx].askRequest, q.decisionID == reqID {
                messages[idx] = messages[idx].replacing(askRequest: q.answered(formatResolvedQuestionSummary(entry: entry, ask: q, outcome: outcome)))
            }
        }
        applyParityCardResolution(requestID: reqID, outcome: outcome, into: &messages)
    }
}

private extension String {
    var pageTrimmedNonEmpty: String? { let t = trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? nil : t }
}
