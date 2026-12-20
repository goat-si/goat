import Foundation

/// Shared zero-allocation UTF-8 RFC3339 timestamp parser eliminating up to 3,200 per-page
/// `ISO8601DateFormatter` allocations across `ThreadHistoryPagination`, `ThreadPageProjection`,
/// and `FeedProjection`. Falls back to a single `NSLock`-guarded formatter only for exotic ISO8601 inputs.
enum ThreadRFC3339Parser {
    private final class LockedFallbackFormatters: @unchecked Sendable {
        private let lock = NSLock()
        private let fractional: ISO8601DateFormatter
        private let plain: ISO8601DateFormatter

        init() {
            let frac = ISO8601DateFormatter()
            frac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            self.fractional = frac
            let std = ISO8601DateFormatter()
            std.formatOptions = [.withInternetDateTime]
            self.plain = std
        }

        func parseMs(_ value: String) -> Int64? {
            lock.withLock {
                if let d = fractional.date(from: value) ?? plain.date(from: value) {
                    return Int64((d.timeIntervalSince1970 * 1000.0).rounded())
                }
                return nil
            }
        }
    }

    private static let fallback = LockedFallbackFormatters()
    private static let perfLock = NSLock()
    private nonisolated(unsafe) static var _perfFallbackCalls: Int = 0

    static var perfFallbackFormatterCalls: Int {
        perfLock.withLock { _perfFallbackCalls }
    }

    static func resetPerfCountersForTesting() {
        perfLock.withLock { _perfFallbackCalls = 0 }
    }

    static func parseDate(_ raw: String?) -> Date? {
        guard let ms = parseMs(raw) else { return nil }
        return Date(timeIntervalSince1970: Double(ms) / 1000.0)
    }

    static func parseMs(_ raw: String?) -> Int64? {
        guard let raw, !raw.isEmpty else { return nil }
        if let fast = parseFastUTF8(raw) {
            return fast
        }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if trimmed.utf8.count != raw.utf8.count, let fast = parseFastUTF8(trimmed) {
            return fast
        }
        perfLock.withLock { _perfFallbackCalls &+= 1 }
        return fallback.parseMs(trimmed)
    }

    /// Parses standard RFC3339 `YYYY-MM-DD[T|t| ]HH:MM:SS[.fff...](Z|z|±HH:MM|±HHMM)` directly from UTF-8 bytes.
    private static func parseFastUTF8(_ string: String) -> Int64? {
        var bytes = string
        return bytes.withUTF8 { buf -> Int64? in
            let n = buf.count
            // Minimum length: "YYYY-MM-DDTHH:MM:SSZ" = 20
            guard n >= 20 else { return nil }
            @inline(__always) func digit(_ idx: Int) -> Int? {
                let b = buf[idx]
                guard b >= 0x30 && b <= 0x39 else { return nil }
                return Int(b - 0x30)
            }
            guard buf[4] == 0x2D, buf[7] == 0x2D, // '-'
                  (buf[10] == 0x54 || buf[10] == 0x74 || buf[10] == 0x20), // 'T', 't', ' '
                  buf[13] == 0x3A, buf[16] == 0x3A // ':'
            else { return nil }

            guard let y0 = digit(0), let y1 = digit(1), let y2 = digit(2), let y3 = digit(3),
                  let m0 = digit(5), let m1 = digit(6),
                  let d0 = digit(8), let d1 = digit(9),
                  let h0 = digit(11), let h1 = digit(12),
                  let min0 = digit(14), let min1 = digit(15),
                  let s0 = digit(17), let s1 = digit(18) else { return nil }

            let year = y0 * 1000 + y1 * 100 + y2 * 10 + y3
            let month = m0 * 10 + m1
            let day = d0 * 10 + d1
            let hour = h0 * 10 + h1
            let minute = min0 * 10 + min1
            let second = s0 * 10 + s1

            guard month >= 1 && month <= 12,
                  day >= 1 && day <= daysInMonth(year: year, month: month),
                  hour <= 23, minute <= 59, second <= 60 else { return nil }

            var idx = 19
            var millis: Int64 = 0
            if idx < n, buf[idx] == 0x2E { // '.'
                idx += 1
                var fracDigits = 0
                var scale: Int64 = 100
                while idx < n, let d = digit(idx) {
                    if scale > 0 {
                        millis += Int64(d) * scale
                        scale /= 10
                    }
                    fracDigits += 1
                    idx += 1
                }
                guard fracDigits > 0 else { return nil }
            }

            guard idx < n else { return nil }
            let tzOffsetSeconds: Int64
            let tzByte = buf[idx]
            if tzByte == 0x5A || tzByte == 0x7A { // 'Z' or 'z'
                guard idx + 1 == n else { return nil }
                tzOffsetSeconds = 0
            } else if tzByte == 0x2B || tzByte == 0x2D { // '+' or '-'
                let sign: Int64 = (tzByte == 0x2B) ? 1 : -1
                idx += 1
                if idx + 5 == n, buf[idx + 2] == 0x3A,
                   let th0 = digit(idx), let th1 = digit(idx + 1),
                   let tm0 = digit(idx + 3), let tm1 = digit(idx + 4) {
                    let th = th0 * 10 + th1
                    let tm = tm0 * 10 + tm1
                    guard th <= 23, tm <= 59 else { return nil }
                    tzOffsetSeconds = sign * Int64(th * 3600 + tm * 60)
                } else if idx + 4 == n,
                          let th0 = digit(idx), let th1 = digit(idx + 1),
                          let tm0 = digit(idx + 2), let tm1 = digit(idx + 3) {
                    let th = th0 * 10 + th1
                    let tm = tm0 * 10 + tm1
                    guard th <= 23, tm <= 59 else { return nil }
                    tzOffsetSeconds = sign * Int64(th * 3600 + tm * 60)
                } else {
                    return nil
                }
            } else {
                return nil
            }

            let days = daysFromCivil(year: year, month: month, day: day)
            let clampedSecond = min(second, 59)
            let totalSeconds = days * 86_400 + Int64(hour * 3600 + minute * 60 + clampedSecond) - tzOffsetSeconds
            return totalSeconds * 1000 + millis
        }
    }

    /// Howard Hinnant's O(1) Gregorian civil-to-epoch-days algorithm (`1970-01-01` -> `0`).
    private static func daysFromCivil(year: Int, month: Int, day: Int) -> Int64 {
        let y = Int64(month <= 2 ? year - 1 : year)
        let era = (y >= 0 ? y : y - 399) / 400
        let yoe = y - era * 400
        let m = Int64(month)
        let doy = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + Int64(day) - 1
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
        return era * 146_097 + doe - 719_468
    }

    private static func daysInMonth(year: Int, month: Int) -> Int {
        switch month {
        case 1, 3, 5, 7, 8, 10, 12: return 31
        case 4, 6, 9, 11: return 30
        case 2:
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
            return leap ? 29 : 28
        default: return 0
        }
    }
}

/// Thread page (`HostFrame::Page` `lines: Vec<LogLine>`) projection for `LiveGoatCoreClient`.
/// Enforces Pass 9 (`L9-02/04/05/06/09/10`), `#6650` (`Date?` + empty `timestampLabel`), and Round-3 E2E parity.
extension LiveGoatCoreClientProjections {
    static func projectThreadPage(
        json: String?,
        activeMarkdownOverride: String?,
        includeWorkItemsAsMessages: Bool = false
    ) -> (messages: [ThreadMessageItem], maxSeq: UInt64, hasOpenRun: Bool, sawRunLifecycle: Bool) {
        let root = parseJSONObject(json)
        let pageObj = (root?["page"] as? [String: Any]) ?? root
        let inheritedEntries = extractInheritedHistoryLines(from: pageObj, root: root)
        let unsortedEntries = (pageObj?["lines"] as? [[String: Any]])
            ?? (pageObj?["items"] as? [[String: Any]])
            ?? (pageObj?["messages"] as? [[String: Any]])
            ?? []
        return projectThreadPage(
            lines: unsortedEntries,
            inheritedLines: inheritedEntries,
            activeMarkdownOverride: activeMarkdownOverride,
            includeWorkItemsAsMessages: includeWorkItemsAsMessages
        )
    }

    static func projectThreadPage(
        lines unsortedEntries: [[String: Any]],
        inheritedLines inheritedEntries: [[String: Any]] = [],
        activeMarkdownOverride: String?,
        includeWorkItemsAsMessages: Bool = false
    ) -> (messages: [ThreadMessageItem], maxSeq: UInt64, hasOpenRun: Bool, sawRunLifecycle: Bool) {
        let ownSortedEntries = sortedEntriesBySeqAscending(unsortedEntries)
        let rawEntries = inheritedEntries + ownSortedEntries

        var maxSeq: UInt64 = 0
        for entry in ownSortedEntries {
            if let seq = uint64Value(entry["seq"]), seq > maxSeq { maxSeq = seq }
        }
        var hostRequestIDByScopedItem: [String: String] = [:]
        var hostRequestIDByRunlessItem: [String: String] = [:]
        var finishedRunIDs: Set<String> = []
        let completedAssistantTextsByRun = collectCompletedAssistantTextsByRun(from: rawEntries)
        let inputAttributionByID = collectInputAttributions(from: rawEntries)
        let inputAttachmentsByID = collectInputAttachments(from: rawEntries)
        let contextRecordsByInputID = collectContextRecordsByInputID(from: rawEntries)
        for entry in rawEntries {
            let tag = (entry["type"] as? String ?? "").lowercased()
            if tag == "run.finished",
               let rid = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                finishedRunIDs.insert(rid)
            }
            if tag == "request.opened" || tag == "request_opened",
               let reqID = (entry["requestId"] as? String), !reqID.isEmpty,
               let itemID = (entry["itemId"] as? String), !itemID.isEmpty {
                let runID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                hostRequestIDByScopedItem["\(runID ?? "")\u{0000}\(itemID)"] = reqID
                if runID == nil { hostRequestIDByRunlessItem[itemID] = reqID }
            }
        }

        let (coveredInputIDs, suppressedInputIDs) = collectCoveredAndSuppressedInputIDs(from: rawEntries)

        var messages: [ThreadMessageItem] = []
        messages.reserveCapacity(rawEntries.count)
        var activeRunID: String?
        var sawRunLifecycle = false
        let inheritedCount = inheritedEntries.count

        for (index, entry) in rawEntries.enumerated() {
            // Reset run tracking at the boundary from pre-fork inherited history to the child's own log
            // so a mid-run fork window never leaves `hasOpenRun == true` on an idle child thread.
            if index == inheritedCount && inheritedCount > 0 {
                activeRunID = nil
                sawRunLifecycle = false
            }
            let typeTag = (entry["type"] as? String ?? entry["role"] as? String ?? "").lowercased()
            if typeTag == "run.started", let rid = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
                sawRunLifecycle = true
                activeRunID = rid
            } else if typeTag == "run.finished" {
                sawRunLifecycle = true
                let finishedID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                if finishedID == nil || activeRunID == nil || activeRunID == finishedID {
                    activeRunID = nil
                }
            }
            if typeTag == "request.resolved" || typeTag == "request_resolved" {
                applyRequestResolution(entry, into: &messages)
                continue
            }
            if ignoredLogLineTypes.contains(typeTag) { continue }
            if typeTag == "input.accepted" {
                let inputID = (entry["inputId"] as? String) ?? (entry["id"] as? String)
                if let inputID, coveredInputIDs.contains(inputID) || suppressedInputIDs.contains(inputID) {
                    continue
                }
            }

            let (entryCreatedAt, entryUpdatedAt) = parseDates(entry)
            if typeTag == "item.completed", let nested = entry["item"] as? [String: Any] {
                let runID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (nested["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? activeRunID
                projectCompletedTurnItem(
                    nested,
                    seq: uint64Value(entry["seq"]),
                    index: index,
                    runID: runID,
                    finishedRunIDs: finishedRunIDs,
                    inputAttributionByID: inputAttributionByID,
                    inputAttachmentsByID: inputAttachmentsByID,
                    contextRecordsByInputID: contextRecordsByInputID,
                    createdAt: parseDates(nested).createdAt ?? entryCreatedAt,
                    updatedAt: parseDates(nested).updatedAt ?? entryUpdatedAt,
                    hostRequestIDByScopedItem: hostRequestIDByScopedItem,
                    hostRequestIDByRunlessItem: hostRequestIDByRunlessItem,
                    includeWorkItemsAsMessages: includeWorkItemsAsMessages,
                    into: &messages
                )
                continue
            }

            if typeTag == "user.notified" {
                let runID = (entry["runId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                if let projectedNotification = projectUserNotifiedEntry(
                    entry,
                    index: index,
                    runID: runID,
                    createdAt: entryCreatedAt,
                    updatedAt: entryUpdatedAt,
                    completedAssistantTextsByRun: completedAssistantTextsByRun
                ) {
                    messages.append(projectedNotification)
                }
                continue
            }

            if typeTag == "request.opened" || typeTag == "request_opened" {
                if let approval = parseInlineApproval(entry, typeTag: typeTag) {
                    attachInlineApproval(approval, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                }
                if let ask = parseAskRequest(entry, typeTag: typeTag) {
                    attachAskRequest(ask, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                }
                continue
            }

            guard let mappedRole = mapKnownMessageRole(typeTag: typeTag, entry: entry, inheritedAttribution: nil) else {
                continue
            }
            let id: String
            if typeTag == "input.accepted" {
                id = (entry["inputId"] as? String)
                    ?? (entry["id"] as? String)
                    ?? uint64Value(entry["seq"]).map { "seq-\($0)" }
                    ?? "msg-\(index)"
            } else if typeTag == "user_message" {
                id = (entry["messageId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (entry["id"] as? String)
                    ?? uint64Value(entry["seq"]).map { "seq-\($0)" }
                    ?? "msg-\(index)"
            } else {
                id = (entry["id"] as? String)
                    ?? (entry["inputId"] as? String)
                    ?? (entry["itemId"] as? String)
                    ?? (entry["requestId"] as? String)
                    ?? uint64Value(entry["seq"]).map { "seq-\($0)" }
                    ?? "msg-\(index)"
            }
            let text = extractLineBody(entry)
            let role = mappedRole
            let author = (entry["author"] as? String)
                ?? (role == .user ? "You" : (role == .assistant ? "GOAT" : (role == .tool ? "Tool" : "System")))

            let inlineApproval = parseInlineApproval(entry, typeTag: typeTag)
            let askRequest = parseAskRequest(entry, typeTag: typeTag)
            let attachments = decodeMessageAttachments(entry["attachments"])
            if text.isEmpty && attachments.isEmpty && inlineApproval == nil && askRequest == nil { continue }

            if let inlineApproval, text.isEmpty, attachments.isEmpty {
                attachInlineApproval(inlineApproval, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                continue
            }
            if let askRequest, text.isEmpty, attachments.isEmpty {
                attachAskRequest(askRequest, createdAt: entryCreatedAt, updatedAt: entryUpdatedAt, into: &messages)
                continue
            }

            messages.append(ThreadMessageItem(
                id: id, role: role, authorLabel: author, body: text, timestampLabel: "",
                isStreaming: (entry["streaming"] as? Bool) ?? (entry["isStreaming"] as? Bool) ?? false,
                createdAt: entryCreatedAt, updatedAt: entryUpdatedAt ?? entryCreatedAt,
                inlineApproval: inlineApproval, askRequest: askRequest,
                attachments: attachments,
                inlineAttachmentIDs: inlineAttachmentIDs(
                    text: text,
                    context: entry["context"],
                    contextRecords: entry["contextRecords"]
                )
            ))
        }

        let hasOpenRun = activeRunID != nil
        if let activeMarkdownOverride, !activeMarkdownOverride.isEmpty, !(sawRunLifecycle && !hasOpenRun) {
            let trimmedOverride = activeMarkdownOverride.trimmingCharacters(in: .whitespacesAndNewlines)
            let coveredByCompletedAssistant = !trimmedOverride.isEmpty && messages.contains { msg in
                guard msg.role == .assistant, !msg.isStreaming else { return false }
                let bodyTrimmed = msg.body.trimmingCharacters(in: .whitespacesAndNewlines)
                return bodyTrimmed == trimmedOverride || bodyTrimmed.hasPrefix(trimmedOverride)
            }
            if let lastIdx = messages.lastIndex(where: { $0.role == .assistant && $0.isStreaming }) {
                messages[lastIdx] = messages[lastIdx].replacing(body: activeMarkdownOverride, isStreaming: true)
            } else if !coveredByCompletedAssistant, !trimmedOverride.isEmpty {
                messages.append(ThreadMessageItem(
                    id: "streaming-tail", role: .assistant, authorLabel: "GOAT",
                    body: activeMarkdownOverride, timestampLabel: "", isStreaming: true, localTime: .now
                ))
            }
        }

        return (messages, maxSeq, hasOpenRun, sawRunLifecycle)
    }

    // MARK: - Private Page Helpers

    private static let ignoredLogLineTypes: Set<String> = [
        "thread.created", "thread.changed", "run.started", "run.accepted", "run.finished",
        "input.delivered", "input.changed", "input.steering", "input.steer_read",
        "input.cancelled", "input.dropped",
        "checkpoint", "goal.updated", "provider.switched", "session.cleared",
        "branch.switched", "child.started", "child.reported",
    ]

    /// Mirrors RN `threadProjection.ts:1243-1249, 1546-1557`:
    /// `input.accepted` is suppressed whenever a matching `item.completed(user_message)` echoes it (`messageId`/`id`)
    /// or `input.cancelled`/`input.dropped` cancels it, while still rendering prompts for engines that never echo `user_message`.
    static func collectCoveredAndSuppressedInputIDs(
        from rawEntries: [[String: Any]]
    ) -> (coveredIDs: Set<String>, suppressedIDs: Set<String>) {
        var coveredIDs: Set<String> = []
        var suppressedIDs: Set<String> = []
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            let inputID = (entry["inputId"] as? String) ?? (entry["id"] as? String)
            if tag == "input.cancelled" || tag == "input.dropped"
                || (tag == "input.changed" && (entry["cancelled"] as? Bool) == true)
                || (tag == "input.delivered" && ((entry["outcome"] as? String)?.lowercased() == "refused")) {
                if let inputID, !inputID.isEmpty {
                    suppressedIDs.insert(inputID)
                }
            } else if tag == "item.completed", let nested = entry["item"] as? [String: Any],
                      ((nested["type"] as? String) ?? "").lowercased() == "user_message" {
                if let msgID = nested["messageId"] as? String, !msgID.isEmpty { coveredIDs.insert(msgID) }
                if let id = nested["id"] as? String, !id.isEmpty { coveredIDs.insert(id) }
            } else if tag == "user_message" {
                if let msgID = entry["messageId"] as? String, !msgID.isEmpty { coveredIDs.insert(msgID) }
                if let id = entry["id"] as? String, !id.isEmpty { coveredIDs.insert(id) }
            }
        }
        return (coveredIDs, suppressedIDs)
    }

    private static func projectCompletedTurnItem(
        _ item: [String: Any], seq: UInt64?, index: Int, runID: String?,
        finishedRunIDs: Set<String>,
        inputAttributionByID: [String: InputAttribution],
        inputAttachmentsByID: [String: [ThreadMessageAttachment]],
        contextRecordsByInputID: [String: [[String: Any]]],
        createdAt: Date?, updatedAt: Date?,
        hostRequestIDByScopedItem: [String: String], hostRequestIDByRunlessItem: [String: String],
        includeWorkItemsAsMessages: Bool, into messages: inout [ThreadMessageItem]
    ) {
        let id = (item["id"] as? String) ?? seq.map { "seq-\($0)" } ?? "item-\(index)"
        func resolveHostRequestID() -> String {
            if let mapped = hostRequestIDByScopedItem["\(runID ?? "")\u{0000}\(id)"] { return mapped }
            if runID == nil, let mapped = hostRequestIDByRunlessItem[id] { return mapped }
            return (item["requestId"] as? String) ?? id
        }
        let bodyType = ((item["type"] as? String) ?? "").lowercased()
        switch bodyType {
        case "user_message":
            let text = (item["text"] as? String) ?? ""
            let userMsgID = (item["messageId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? id
            let decodedAttachments = decodeMessageAttachments(item["attachments"])
            let attachments = decodedAttachments.isEmpty
                ? (inputAttachmentsByID[userMsgID] ?? inputAttachmentsByID[id] ?? [])
                : decodedAttachments
            guard !text.isEmpty || !attachments.isEmpty else { return }
            let inherited = inputAttributionByID[userMsgID] ?? inputAttributionByID[id]
            let role = resolveInputRole(entry: item, inherited: inherited)
            messages.append(ThreadMessageItem(
                id: userMsgID, role: role, authorLabel: role == .user ? "You" : "System", body: text, timestampLabel: "",
                isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
                attachments: attachments,
                inlineAttachmentIDs: inlineAttachmentIDs(
                    text: text,
                    context: item["context"],
                    contextRecords: item["contextRecords"] ?? contextRecordsByInputID[userMsgID] ?? contextRecordsByInputID[id]
                )
            ))

        case "assistant_message":
            let text = (item["text"] as? String) ?? ""
            let attachments = decodeMessageAttachments(item["attachments"])
            guard !text.isEmpty || !attachments.isEmpty else { return }
            let isRunFinished = runID.map { finishedRunIDs.contains($0) } ?? false
            let effectiveStreaming = isRunFinished ? false : ((item["streaming"] as? Bool) ?? false)
            messages.append(ThreadMessageItem(
                id: id, role: .assistant, authorLabel: "GOAT", body: text, timestampLabel: "",
                isStreaming: effectiveStreaming,
                createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
                attachments: attachments,
                inlineAttachmentIDs: inlineAttachmentIDs(
                    text: text,
                    context: item["context"],
                    contextRecords: item["contextRecords"]
                )
            ))

        case "proposed_plan":
            let md = (item["markdown"] as? String) ?? ""
            guard !md.isEmpty else { return }
            messages.append(ThreadMessageItem(
                id: id, role: .assistant, authorLabel: "Plan", body: md, timestampLabel: "",
                isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt
            ))

        case "command_execution":
            // L9-04: when `feed` is populated, command executions live only in `feed` work rows.
            guard includeWorkItemsAsMessages else { return }
            let cmd = (item["input"] as? String) ?? ""
            let out = (item["output"] as? String) ?? ""
            messages.append(ThreadMessageItem(
                id: id, role: .tool, authorLabel: "Command", body: out.isEmpty ? cmd : "\(cmd)\n\(out)",
                timestampLabel: "", isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt
            ))

        case "approval_request":
            // `codex-hooks` is a non-approvable notice (`turn_item/types.rs:210-214`, `P1-07`).
            let rawReqKind = ((item["requestKind"] as? String) ?? "").lowercased()
            guard rawReqKind != "codex-hooks" && rawReqKind != "codex_hooks" else { return }
            // L9-04 / L9-09: attach onto an existing message so `ThreadPendingRequestsView` renders one card
            // above the composer without `ThreadFeedSourceResolver.merge` appending a duplicate plain bubble.
            let reqID = resolveHostRequestID()
            let prompt = (item["prompt"] as? String) ?? (item["reason"] as? String) ?? "Approval required"
            let title = approvalTitle(for: item["requestKind"] as? String, fallback: item["title"] as? String)
            let card = ThreadInlineApprovalCard(
                decisionID: reqID,
                title: title,
                summary: prompt,
                requiresBiometricApproval: false,
                resolutionLabel: nil
            )
            attachInlineApproval(card, createdAt: createdAt, updatedAt: updatedAt, into: &messages)

        case "user_input_request":
            let reqID = resolveHostRequestID()
            let questions = parseUserInputQuestions(item["questions"] as? [[String: Any]])
            let card: ThreadAskRequestCard
            if !questions.isEmpty {
                card = ThreadAskRequestCard(
                    decisionID: reqID,
                    questions: questions,
                    dismissible: (item["dismissible"] as? Bool) ?? true,
                    canRespond: (item["canRespond"] as? Bool) ?? true,
                    answeredText: nil
                )
            } else {
                let q0 = (item["questions"] as? [[String: Any]])?.first
                let question = (q0?["question"] as? String) ?? "Input requested"
                let opts = ((q0?["options"] as? [[String: Any]]) ?? []).compactMap { ($0["label"] as? String) ?? ($0["value"] as? String) }
                card = ThreadAskRequestCard(decisionID: reqID, question: question, options: opts, allowCustomAnswer: true, answeredText: nil)
            }
            attachAskRequest(card, createdAt: createdAt, updatedAt: updatedAt, into: &messages)

        default:
            break
        }
    }

    private static func attachInlineApproval(
        _ card: ThreadInlineApprovalCard,
        createdAt: Date?,
        updatedAt: Date?,
        into messages: inout [ThreadMessageItem]
    ) {
        if let idx = messages.firstIndex(where: { $0.inlineApproval?.decisionID == card.decisionID }) {
            let existing = messages[idx].inlineApproval
            let merged = ThreadInlineApprovalCard(
                decisionID: card.decisionID,
                title: (existing?.title == "Approval required" && card.title != "Approval required")
                    ? card.title : (existing?.title ?? card.title),
                summary: (existing?.summary.count ?? 0) >= card.summary.count ? (existing?.summary ?? card.summary) : card.summary,
                requiresBiometricApproval: false,
                resolutionLabel: card.resolutionLabel ?? existing?.resolutionLabel
            )
            messages[idx] = messages[idx].replacing(inlineApproval: merged)
            return
        }
        // Attach onto the latest real message with an open `inlineApproval` slot so no synthetic bubble is added.
        if let idx = messages.lastIndex(where: { $0.inlineApproval == nil }) {
            messages[idx] = messages[idx].replacing(inlineApproval: card)
            return
        }
        messages.append(ThreadMessageItem(
            id: "request-approval-\(card.decisionID)",
            role: .assistant, authorLabel: "Approval", body: "", timestampLabel: "",
            isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
            inlineApproval: card
        ))
    }

    private static func attachAskRequest(
        _ card: ThreadAskRequestCard,
        createdAt: Date?,
        updatedAt: Date?,
        into messages: inout [ThreadMessageItem]
    ) {
        if let idx = messages.firstIndex(where: { $0.askRequest?.decisionID == card.decisionID }) {
            let existing = messages[idx].askRequest
            let preferIncoming = Self.isRicherAskCard(incoming: card, existing: existing)
            if preferIncoming || (existing?.answeredText == nil && card.answeredText != nil) {
                let merged = ThreadAskRequestCard(
                    decisionID: card.decisionID,
                    questions: preferIncoming ? card.questions : (existing?.questions ?? card.questions),
                    dismissible: preferIncoming ? card.dismissible : (existing?.dismissible ?? card.dismissible),
                    canRespond: preferIncoming ? card.canRespond : (existing?.canRespond ?? card.canRespond),
                    answeredText: card.answeredText ?? existing?.answeredText
                )
                messages[idx] = messages[idx].replacing(askRequest: merged)
            }
            return
        }
        if let idx = messages.lastIndex(where: { $0.askRequest == nil }) {
            messages[idx] = messages[idx].replacing(askRequest: card)
            return
        }
        messages.append(ThreadMessageItem(
            id: "request-ask-\(card.decisionID)",
            role: .assistant, authorLabel: "Question", body: "", timestampLabel: "",
            isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
            askRequest: card
        ))
    }

    private static func applyRequestResolution(
        _ entry: [String: Any],
        into messages: inout [ThreadMessageItem]
    ) {
        guard let reqID = (entry["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !reqID.isEmpty else { return }
        let outcome = ((entry["outcome"] as? String) ?? "").lowercased()
        let resolutionLabel: String = switch outcome {
        case "accept", "acceptforsession", "acceptalways", "approved": "Approved"
        case "decline", "denied": "Denied"
        case "cancel", "cancelled", "withdrawn", "expired": "Cancelled"
        case "answered", "decided": (entry["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? "Answered"
        default: outcome.isEmpty ? "Resolved" : outcome.capitalized
        }

        for idx in messages.indices {
            let msg = messages[idx]
            if let appr = msg.inlineApproval, appr.decisionID == reqID {
                let updated = ThreadInlineApprovalCard(
                    decisionID: appr.decisionID,
                    title: appr.title,
                    summary: appr.summary,
                    requiresBiometricApproval: false,
                    resolutionLabel: resolutionLabel
                )
                messages[idx] = msg.replacing(inlineApproval: updated)
            }
            // L9-06 + Round-3 E2E #3: settle `askRequest` with the formatted answered summary so the
            // pending question card collapses cleanly and exposes the chosen answer.
            if let ask = msg.askRequest, ask.decisionID == reqID {
                let answeredSummary = formatResolvedQuestionSummary(entry: entry, ask: ask, outcome: outcome)
                messages[idx] = messages[idx].replacing(askRequest: ask.answered(answeredSummary))
            }
        }
    }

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

    private static func formatAnswerValue(_ raw: Any?, options: [ThreadUserInputOption]) -> String? {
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

    private static func approvalTitle(for rawKind: String?, fallback: String?) -> String {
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

    private static func parseUserInputQuestions(_ rawList: [[String: Any]]?) -> [ThreadUserInputQuestion] {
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

    struct InputAttribution {
        let isNonHuman: Bool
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

    static func collectInputAttributions(from rawEntries: [[String: Any]]) -> [String: InputAttribution] {
        var map: [String: InputAttribution] = [:]
        for entry in rawEntries {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            guard tag == "input.accepted" else { continue }
            guard let inputID = ((entry["inputId"] as? String) ?? (entry["id"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty else { continue }
            map[inputID] = InputAttribution(isNonHuman: isNonHumanInput(entry))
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
        if createdBy == "system" || createdBy == "agent" || createdBy == "t3code" || createdBy == "automation" {
            return true
        }
        if let fromObj = entry["from"] as? [String: Any],
           let fromKind = (fromObj["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        {
            if fromKind == "child" || fromKind == "system" {
                return true
            }
        }
        if createdBy != "user",
           let senderThread = (entry["senderThreadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !senderThread.isEmpty
        {
            return true
        }
        return false
    }

    static func resolveInputRole(entry: [String: Any], inherited: InputAttribution?) -> ThreadMessageRole {
        if inherited?.isNonHuman == true || isNonHumanInput(entry) {
            return .system
        }
        return .user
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
        guard !trimmed.isEmpty else { return nil }
        if trimmed == "NO_REPLY" || trimmed == "No response." || trimmed == "[SILENT]" {
            return nil
        }
        let kind = ((entry["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let source = ((entry["source"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isHostNotice = kind == "notice" || source == "watchdog" || source == "routine" || entry["stall"] != nil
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

    private static func mapKnownMessageRole(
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

    private static func extractLineBody(_ entry: [String: Any]) -> String {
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

    private static func parseInlineApproval(_ entry: [String: Any], typeTag: String) -> ThreadInlineApprovalCard? {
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

    private static func parseAskRequest(_ entry: [String: Any], typeTag: String) -> ThreadAskRequestCard? {
        let reqKind = (entry["kind"] as? String ?? "").lowercased()
        let isRequestAsk = (typeTag == "request.opened" || typeTag == "request_opened")
            && (reqKind == "question" || reqKind == "decision")
        guard typeTag.contains("question") || typeTag.contains("user_input") || typeTag.contains("decision") || isRequestAsk else {
            return nil
        }
        let requestID = (entry["requestId"] as? String) ?? (entry["id"] as? String) ?? ""
        guard !requestID.isEmpty else { return nil }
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

    private static func isRicherAskCard(incoming: ThreadAskRequestCard, existing: ThreadAskRequestCard?) -> Bool {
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
