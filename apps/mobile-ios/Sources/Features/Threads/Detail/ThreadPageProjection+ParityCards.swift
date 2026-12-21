import Foundation

/// Build 17 S2-13, S2-14 & S2-10 page projection helpers for `secret`, `handoff`, `usage_limit`,
/// `proposed_plan`, host `queuedInputs`/`queueRevision`, and `startHold.nativeTurnId`.
extension LiveGoatCoreClientProjections {
    /// Canonical unknown-reset context sentinel (`packages/goat2-client/src/usageLimitRecovery.ts:11`).
    static let usageLimitUnknownResetSentinel =
        "The provider did not say when this limit resets; GOAT checks again at the time shown."

    static func parseSecretRequestCard(
        _ entry: [String: Any],
        typeTag: String,
        resolvedRequestID: String? = nil
    ) -> ThreadSecretRequestCard? {
        let reqKind = ((entry["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isOpenedSecret = (typeTag == "request.opened" || typeTag == "request_opened") && reqKind == "secret"
        let isItemSecret = typeTag == "secret_request"
        guard isOpenedSecret || isItemSecret else { return nil }

        // Canonical GOAT 2 `RequestOpened` puts `RequestSecret` under `entry["secret"]` (`run_events.rs:265`).
        let secretObj = entry["secret"] as? [String: Any]
        let itemObj = (entry["item"] as? [String: Any]) ?? (isItemSecret ? entry : nil)
        let requestID = resolvedRequestID?.parityTrimmedNonEmpty
            ?? (entry["requestId"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["requestId"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["id"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["id"] as? String)?.parityTrimmedNonEmpty
            ?? ""
        guard !requestID.isEmpty else { return nil }

        let rawSecretKind = ((secretObj?["kind"] as? String)
            ?? (itemObj?["requestKind"] as? String)
            ?? (entry["requestKind"] as? String)
            ?? "value").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let secretKind: InboxSecretRequestKind = switch rawSecretKind {
        case "login": .login
        case "card": .card
        default: .value
        }

        let label = (secretObj?["label"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["label"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["label"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["summary"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["title"] as? String)?.parityTrimmedNonEmpty
            ?? "Secret"
        let reason = (secretObj?["reason"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["reason"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["context"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["reason"] as? String)?.parityTrimmedNonEmpty
            ?? ""
        let placeholder = (secretObj?["placeholder"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["placeholder"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["placeholder"] as? String)?.parityTrimmedNonEmpty
        let delivery = (secretObj?["delivery"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["delivery"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["delivery"] as? String)?.parityTrimmedNonEmpty
        let siteOrigin = (secretObj?["siteOrigin"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["siteOrigin"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["siteOrigin"] as? String)?.parityTrimmedNonEmpty
        let status = ((itemObj?["secretStatus"] as? String)
            ?? (itemObj?["status"] as? String)
            ?? (entry["status"] as? String)
            ?? "").lowercased()
        let resolutionLabel: String? = switch status {
        case "saved", "completed", "approved": "Saved"
        case "declined", "denied": "Declined"
        case "cancelled", "canceled", "expired": "Cancelled"
        default: nil
        }

        return ThreadSecretRequestCard(
            decisionID: requestID,
            label: label,
            reason: reason,
            placeholder: placeholder,
            requestKind: secretKind,
            delivery: delivery,
            siteOrigin: siteOrigin,
            canRespond: (entry["canRespond"] as? Bool) ?? true,
            resolutionLabel: resolutionLabel
        )
    }

    static func parseHumanHandoffCard(
        _ entry: [String: Any],
        typeTag: String,
        resolvedRequestID: String? = nil
    ) -> ThreadHumanHandoffCard? {
        let reqKind = ((entry["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isOpenedHandoff = (typeTag == "request.opened" || typeTag == "request_opened") && reqKind == "handoff"
        let isItemHandoff = typeTag == "human_handoff"
        guard isOpenedHandoff || isItemHandoff else { return nil }

        let itemObj = entry["item"] as? [String: Any]
        let handoffObj = (entry["handoff"] as? [String: Any])
            ?? (itemObj?["handoff"] as? [String: Any])
            ?? (isItemHandoff ? entry : nil)
        let requestID = resolvedRequestID?.parityTrimmedNonEmpty
            ?? (entry["requestId"] as? String)?.parityTrimmedNonEmpty
            ?? (handoffObj?["handoffId"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["id"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["id"] as? String)?.parityTrimmedNonEmpty
            ?? ""
        guard !requestID.isEmpty else { return nil }

        let title = (handoffObj?["title"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["title"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["summary"] as? String)?.parityTrimmedNonEmpty
            ?? "Finish a step"
        let location = (handoffObj?["location"] as? String)?.parityTrimmedNonEmpty
        let reason = (entry["context"] as? String)?.parityTrimmedNonEmpty
            ?? (handoffObj?["reason"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["reason"] as? String)?.parityTrimmedNonEmpty
            ?? location
            ?? ""
        let rawTargetKind = (((handoffObj?["target"] as? [String: Any])?["kind"] as? String)
            ?? ((handoffObj?["computerUseForeground"] as? [String: Any])?["target"] as? String)
            ?? (handoffObj?["kind"] as? String)
            ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let target: ThreadHumanHandoffTarget = switch rawTargetKind {
        case "desktop": .desktop
        case "browser": .browser
        case "phone": .phone
        default: .other
        }
        let kindLabel = (handoffObj?["kind"] as? String)?.parityTrimmedNonEmpty?.capitalized ?? "Handoff"
        let rawState = ((handoffObj?["state"] as? String)
            ?? (entry["state"] as? String)
            ?? "pending").lowercased()
        let state = ThreadHumanHandoffState(rawValue: rawState) ?? .pending
        let canCancel = (handoffObj?["canCancel"] as? Bool) ?? true
        let expiresAt = (entry["expiresAt"] as? String)?.parityTrimmedNonEmpty
            ?? (handoffObj?["expiresAt"] as? String)?.parityTrimmedNonEmpty

        return ThreadHumanHandoffCard(
            decisionID: requestID,
            title: title,
            reason: reason,
            location: location,
            kindLabel: kindLabel,
            target: target,
            state: state,
            canCancel: canCancel,
            canRespond: (entry["canRespond"] as? Bool) ?? true,
            expiresAt: expiresAt
        )
    }

    /// Exact port of `usageLimitRecovery` (`packages/goat2-client/src/usageLimitRecovery.ts:15-42`):
    /// projects either the highest-priority open `usage_limit` request (reading canonical `expiresAt` and
    /// unknown-reset `context` sentinel) OR a post-failure `withdrawn` usage limit (retryable with `requestID: nil`).
    static func projectUsageLimitRecovery(
        from rawEntries: [[String: Any]]
    ) -> ThreadUsageLimitRecoveryCard? {
        struct OpenedUL {
            let seq: UInt64
            let requestID: String
            let runID: String?
            let summary: String
            let expiresAt: String?
            let context: String?
            let errorCode: String?
            let date: Date?
        }
        struct ResolvedUL {
            let seq: UInt64
            let requestID: String
            let outcome: String
        }

        var openedByID: [String: OpenedUL] = [:]
        var openedList: [OpenedUL] = []
        var resolvedByID: [String: ResolvedUL] = [:]
        var latestRunEventType: String?
        var latestRunOutcome: String?
        var latestRunID: String?
        var latestRunSeq: UInt64 = 0

        for (index, entry) in rawEntries.enumerated() {
            let seq = uint64Value(entry["seq"]) ?? UInt64(index + 1)
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "run.started" || tag == "run.finished" {
                latestRunEventType = tag
                latestRunOutcome = ((entry["outcome"] as? String) ?? "").lowercased()
                latestRunID = (entry["runId"] as? String)?.parityTrimmedNonEmpty
                latestRunSeq = seq
            } else if tag == "request.opened" || tag == "request_opened" {
                let kind = ((entry["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                guard kind == "usage_limit",
                      let reqID = (entry["requestId"] as? String)?.parityTrimmedNonEmpty else { continue }
                let expiresAt = (entry["expiresAt"] as? String)?.parityTrimmedNonEmpty
                    ?? (entry["resetAt"] as? String)?.parityTrimmedNonEmpty
                    ?? ((entry["usageLimit"] as? [String: Any])?["resetAt"] as? String)?.parityTrimmedNonEmpty
                let context = (entry["context"] as? String)?.parityTrimmedNonEmpty
                let summary = (entry["summary"] as? String)?.parityTrimmedNonEmpty
                    ?? "The provider reached a usage limit."
                let parsedRun = parseUsageLimitRequestID(reqID)?.runID
                    ?? (entry["runId"] as? String)?.parityTrimmedNonEmpty
                let errorCode = (entry["errorCode"] as? String)?.parityTrimmedNonEmpty
                    ?? ((entry["usageLimit"] as? [String: Any])?["code"] as? String)?.parityTrimmedNonEmpty
                let rec = OpenedUL(
                    seq: seq,
                    requestID: reqID,
                    runID: parsedRun,
                    summary: summary,
                    expiresAt: expiresAt,
                    context: context,
                    errorCode: errorCode,
                    date: parseDates(entry).createdAt
                )
                openedByID[reqID] = rec
                openedList.append(rec)
            } else if tag == "request.resolved" || tag == "request_resolved" {
                guard let reqID = (entry["requestId"] as? String)?.parityTrimmedNonEmpty else { continue }
                let outcome = ((entry["outcome"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                resolvedByID[reqID] = ResolvedUL(seq: seq, requestID: reqID, outcome: outcome)
            }
        }

        let failedRunID: String? = (latestRunEventType == "run.finished" && latestRunOutcome == "failed") ? latestRunID : nil
        let failedRunSeq: UInt64 = failedRunID != nil ? latestRunSeq : 0

        // 1. Pick highest-priority still-open `usage_limit` request (prefer expiresAt present, then highest generation).
        var active: OpenedUL?
        for req in openedList where resolvedByID[req.requestID] == nil {
            let gen = parseUsageLimitRequestID(req.requestID)?.generation ?? 0
            let curGen = active.flatMap { parseUsageLimitRequestID($0.requestID)?.generation } ?? 0
            let hasExp = req.expiresAt != nil ? 1 : 0
            let curExp = active?.expiresAt != nil ? 1 : 0
            if active == nil || hasExp > curExp || (hasExp == curExp && gen >= curGen) {
                active = req
            }
        }
        if let active {
            return ThreadUsageLimitRecoveryCard(
                requestID: active.requestID,
                runID: active.runID ?? failedRunID,
                summary: active.summary,
                resetAt: active.expiresAt,
                resetUnknown: active.context == usageLimitUnknownResetSentinel,
                errorCode: active.errorCode,
                resolutionLabel: nil
            )
        }

        // 2. Post-failure provider-switch withdrawal: keep retryable recovery with `requestID: nil`
        //    only when `resolved.outcome == "withdrawn"` AND `resolved.seq > failedRunSeq`.
        guard let failedRunID else { return nil }
        guard let matchedOpened = openedList.reversed().first(where: {
            parseUsageLimitRequestID($0.requestID)?.runID == failedRunID || $0.runID == failedRunID
        }) else { return nil }
        guard let resolved = resolvedByID[matchedOpened.requestID],
              resolved.outcome == "withdrawn",
              resolved.seq > failedRunSeq else { return nil }
        return ThreadUsageLimitRecoveryCard(
            requestID: nil,
            runID: failedRunID,
            summary: matchedOpened.summary,
            resetAt: matchedOpened.expiresAt,
            resetUnknown: matchedOpened.context == usageLimitUnknownResetSentinel,
            errorCode: matchedOpened.errorCode,
            resolutionLabel: nil
        )
    }

    private static func parseUsageLimitRequestID(_ requestID: String) -> (generation: Int, runID: String)? {
        let parts = requestID.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count == 3, parts[0] == "usage_limit",
              let gen = Int(parts[1]),
              let runID = String(parts[2]).parityTrimmedNonEmpty else { return nil }
        return (gen, runID)
    }

    /// Extracts canonical host queue state (`fold.queuedInputs`, `card.queueRevision`) and held turn ID
    /// (`card.startHold.nativeTurnId`) from the latest `checkpoint` log line (P0-4, P1-8).
    static func extractQueueAndHoldState(
        from rawEntries: [[String: Any]]
    ) -> (queuedInputs: [ThreadQueuedInputSummary], queueRevision: UInt64?, heldNativeTurnID: String?) {
        var queuedInputs: [ThreadQueuedInputSummary] = []
        var queueRevision: UInt64?
        var heldNativeTurnID: String?

        for entry in rawEntries.reversed() {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            guard tag == "checkpoint" else { continue }
            if let fold = entry["fold"] as? [String: Any],
               let rawQueued = fold["queuedInputs"] as? [[String: Any]] {
                queuedInputs = rawQueued.compactMap { item in
                    guard let id = (item["inputId"] as? String)?.parityTrimmedNonEmpty else { return nil }
                    return ThreadQueuedInputSummary(
                        inputID: id,
                        text: (item["text"] as? String) ?? "",
                        mode: (item["mode"] as? String) ?? "followup"
                    )
                }
            }
            if let card = entry["card"] as? [String: Any] {
                queueRevision = uint64Value(card["queueRevision"])
                if let startHold = card["startHold"] as? [String: Any] {
                    let reason = ((startHold["reason"] as? String) ?? "").lowercased()
                    if reason.isEmpty || reason == "unowned_turn" {
                        heldNativeTurnID = (startHold["nativeTurnId"] as? String)?.parityTrimmedNonEmpty
                    }
                }
            }
            break
        }
        return (queuedInputs, queueRevision, heldNativeTurnID)
    }

    static func attachSecretRequest(
        _ card: ThreadSecretRequestCard,
        createdAt: Date?,
        updatedAt: Date?,
        into messages: inout [ThreadMessageItem]
    ) {
        if let idx = messages.firstIndex(where: { $0.secretRequest?.decisionID == card.decisionID }) {
            let existing = messages[idx].secretRequest
            let merged = ThreadSecretRequestCard(
                decisionID: card.decisionID,
                label: card.label.count >= (existing?.label.count ?? 0) ? card.label : (existing?.label ?? card.label),
                reason: card.reason.isEmpty ? (existing?.reason ?? "") : card.reason,
                placeholder: card.placeholder ?? existing?.placeholder,
                requestKind: card.requestKind,
                delivery: card.delivery ?? existing?.delivery,
                siteOrigin: card.siteOrigin ?? existing?.siteOrigin,
                canRespond: card.canRespond,
                resolutionLabel: card.resolutionLabel ?? existing?.resolutionLabel
            )
            messages[idx] = messages[idx].replacing(secretRequest: merged)
            return
        }
        if let idx = messages.lastIndex(where: { $0.secretRequest == nil }) {
            messages[idx] = messages[idx].replacing(secretRequest: card)
            return
        }
        messages.append(ThreadMessageItem(
            id: "request-secret-\(card.decisionID)",
            role: .assistant, authorLabel: "Secret", body: "", timestampLabel: "",
            isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
            secretRequest: card
        ))
    }

    static func attachHumanHandoff(
        _ card: ThreadHumanHandoffCard,
        createdAt: Date?,
        updatedAt: Date?,
        into messages: inout [ThreadMessageItem]
    ) {
        if let idx = messages.firstIndex(where: { $0.humanHandoff?.decisionID == card.decisionID }) {
            let existing = messages[idx].humanHandoff
            let merged = ThreadHumanHandoffCard(
                decisionID: card.decisionID,
                title: card.title,
                reason: card.reason.isEmpty ? (existing?.reason ?? "") : card.reason,
                location: card.location ?? existing?.location,
                kindLabel: card.kindLabel,
                target: card.target == .other ? (existing?.target ?? .other) : card.target,
                state: card.state,
                canCancel: card.canCancel,
                canRespond: card.canRespond,
                expiresAt: card.expiresAt ?? existing?.expiresAt
            )
            messages[idx] = messages[idx].replacing(humanHandoff: merged)
            return
        }
        if let idx = messages.lastIndex(where: { $0.humanHandoff == nil }) {
            messages[idx] = messages[idx].replacing(humanHandoff: card)
            return
        }
        messages.append(ThreadMessageItem(
            id: "request-handoff-\(card.decisionID)",
            role: .assistant, authorLabel: "Handoff", body: "", timestampLabel: "",
            isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
            humanHandoff: card
        ))
    }

    static func attachUsageLimitRecovery(
        _ card: ThreadUsageLimitRecoveryCard,
        createdAt: Date?,
        updatedAt: Date?,
        into messages: inout [ThreadMessageItem]
    ) {
        if let idx = messages.firstIndex(where: { $0.usageLimitRecovery?.id == card.id }) {
            messages[idx] = messages[idx].replacing(usageLimitRecovery: card)
            return
        }
        if let idx = messages.lastIndex(where: { $0.usageLimitRecovery == nil }) {
            messages[idx] = messages[idx].replacing(usageLimitRecovery: card)
            return
        }
        messages.append(ThreadMessageItem(
            id: "request-usage-limit-\(card.id)",
            role: .system, authorLabel: "Usage limit", body: "", timestampLabel: "",
            isStreaming: false, createdAt: createdAt, updatedAt: updatedAt ?? createdAt,
            usageLimitRecovery: card
        ))
    }

    static func applyParityCardResolution(
        requestID: String,
        outcome: String,
        into messages: inout [ThreadMessageItem]
    ) {
        for idx in messages.indices {
            var msg = messages[idx]
            var changed = false
            if let secret = msg.secretRequest, secret.decisionID == requestID {
                let label: String = switch outcome {
                case "saved", "accept", "completed", "approved": "Saved"
                case "decline", "declined", "denied": "Declined"
                default: "Cancelled"
                }
                msg = msg.replacing(secretRequest: secret.resolved(label))
                changed = true
            }
            if let handoff = msg.humanHandoff, handoff.decisionID == requestID {
                let nextState: ThreadHumanHandoffState = switch outcome {
                case "accept", "approved", "completed": .completed
                case "decline", "declined", "denied": .declined
                case "expired": .expired
                case "failed": .failed
                default: .cancelled
                }
                msg = msg.replacing(humanHandoff: handoff.withState(nextState))
                changed = true
            }
            if changed {
                messages[idx] = msg
            }
        }
    }
}

private extension String {
    var parityTrimmedNonEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}
