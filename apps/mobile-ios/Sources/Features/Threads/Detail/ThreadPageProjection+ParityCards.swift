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
            ?? GoatL10n.sourceText("Secret")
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
            ?? (secretObj?["origin"] as? String)?.parityTrimmedNonEmpty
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
            resolutionLabel: resolutionLabel,
            vault: SecretVaultDetails.parse(secretObj ?? itemObj)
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
            ?? GoatL10n.sourceText("Finish a step")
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
        let targetPath = ((handoffObj?["target"] as? [String: Any])?["path"] as? String)?.parityTrimmedNonEmpty
        let requestExpiry = (entry["expiresAt"] as? String)?.parityTrimmedNonEmpty
        let handoffExpiry = (handoffObj?["expiresAt"] as? String)?.parityTrimmedNonEmpty
        // A computer use grant ends at the handoff's own expiry, whatever the request line carried.
        let expiresAt = targetPath == ThreadHumanHandoffCard.computerUseGrantPath
            ? (handoffExpiry ?? requestExpiry)
            : (requestExpiry ?? handoffExpiry)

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
            expiresAt: expiresAt,
            targetPath: targetPath,
            need: (handoffObj?["need"] as? String)?.parityTrimmedNonEmpty,
            tabID: ((handoffObj?["target"] as? [String: Any])?["tabId"] as? String)?.parityTrimmedNonEmpty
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

        func recordUsageLimitOpened(_ req: [String: Any], seq: UInt64) {
            let kind = ((req["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard kind == "usage_limit",
                  let reqID = (req["requestId"] as? String)?.parityTrimmedNonEmpty else { return }
            let expiresAt = (req["expiresAt"] as? String)?.parityTrimmedNonEmpty
                ?? (req["resetAt"] as? String)?.parityTrimmedNonEmpty
                ?? ((req["usageLimit"] as? [String: Any])?["resetAt"] as? String)?.parityTrimmedNonEmpty
            let context = (req["context"] as? String)?.parityTrimmedNonEmpty
            let summary = (req["summary"] as? String)?.parityTrimmedNonEmpty
                ?? GoatL10n.sourceText("The provider reached a usage limit.")
            let parsedRun = parseUsageLimitRequestID(reqID)?.runID
                ?? (req["runId"] as? String)?.parityTrimmedNonEmpty
            let errorCode = (req["errorCode"] as? String)?.parityTrimmedNonEmpty
                ?? ((req["usageLimit"] as? [String: Any])?["code"] as? String)?.parityTrimmedNonEmpty
            let rec = OpenedUL(
                seq: seq,
                requestID: reqID,
                runID: parsedRun,
                summary: summary,
                expiresAt: expiresAt,
                context: context,
                errorCode: errorCode,
                date: parseDates(req).createdAt
            )
            openedByID[reqID] = rec
            if let existingIdx = openedList.firstIndex(where: { $0.requestID == reqID }) {
                openedList[existingIdx] = rec
            } else {
                openedList.append(rec)
            }
        }

        for (index, entry) in rawEntries.enumerated() {
            let seq = uint64Value(entry["seq"]) ?? UInt64(index + 1)
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            if tag == "checkpoint", let fold = entry["fold"] as? [String: Any] {
                // Each checkpoint fold is the authoritative open-request snapshot at that seq;
                // reset prior open usage_limit entries so closed pre-checkpoint limits never resurrect.
                openedByID = [:]
                openedList = []
                resolvedByID = [:]
                if let openReqs = fold["openRequests"] as? [[String: Any]] {
                    for req in openReqs {
                        recordUsageLimitOpened(req, seq: seq)
                    }
                }
            } else if tag == "run.started" || tag == "run.finished" {
                latestRunEventType = tag
                latestRunOutcome = ((entry["outcome"] as? String) ?? "").lowercased()
                latestRunID = (entry["runId"] as? String)?.parityTrimmedNonEmpty
                latestRunSeq = seq
            } else if tag == "request.opened" || tag == "request_opened" {
                recordUsageLimitOpened(entry, seq: seq)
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

    /// Hydrates open requests carried inside `checkpoint.fold.openRequests` (approvals, sign-in, questions,
    /// decisions, secrets, handoffs — including runless requests opened before the checkpoint) into `messages`.
    static func hydrateCheckpointOpenRequests(
        _ checkpointEntry: [String: Any],
        into messages: inout [ThreadMessageItem]
    ) {
        guard let fold = checkpointEntry["fold"] as? [String: Any],
              let openReqs = fold["openRequests"] as? [[String: Any]], !openReqs.isEmpty else {
            return
        }
        let checkpointDates = parseDates(checkpointEntry)
        for req in openReqs {
            let openedAt = parseSingleDate(req, keys: ["openedAt", "at", "createdAt", "createdAtMs", "created_at_ms"])
                ?? checkpointDates.createdAt
            if let approval = parseInlineApproval(req, typeTag: "request.opened") {
                attachInlineApproval(approval, createdAt: openedAt, updatedAt: openedAt, into: &messages)
            }
            if let ask = parseAskRequest(req, typeTag: "request.opened") {
                attachAskRequest(ask, createdAt: openedAt, updatedAt: openedAt, into: &messages)
            }
            if let secret = parseSecretRequestCard(req, typeTag: "request.opened") {
                attachSecretRequest(secret, createdAt: openedAt, updatedAt: openedAt, into: &messages)
            }
            if let handoff = parseHumanHandoffCard(req, typeTag: "request.opened") {
                attachHumanHandoff(handoff, createdAt: openedAt, updatedAt: openedAt, into: &messages)
            }
        }
    }

    /// Replays canonical host queue state (`checkpoint.fold` + post-checkpoint `input.*`/`run.*`/`request.*`
    /// events, matching `packages/goat2-client/src/queueFold.ts` & `crates/goat2-thread-store/src/fold.rs`),
    /// hydrates open resend/held-input holds, and extracts `queueRevision` / `startHold.nativeTurnId`.
    static func extractQueueAndHoldState(
        from rawEntries: [[String: Any]]
    ) -> (
        queuedInputs: [ThreadQueuedInputSummary],
        queueRevision: UInt64?,
        heldNativeTurnID: String?,
        openResendRequests: [ThreadResendRequestCard]
    ) {
        struct ResendMeta {
            var runID: String?
            var summary: String?
            var canRespond: Bool
        }

        var activeRunID: String?
        var activeRunInputIDs: [String] = []
        var activeRunReachedEngine = false
        var queuedInputs: [ThreadQueuedInputSummary] = []
        var steeredInputs: [ThreadQueuedInputSummary] = []
        var pendingSteers: [ThreadQueuedInputSummary] = []
        var startingInputIDs: [String] = []
        var heldInputsByRequestID: [String: [ThreadQueuedInputSummary]] = [:]
        var openResendRequestIDs: Set<String> = []
        var resendOrder: [String] = []
        var resendMetaByID: [String: ResendMeta] = [:]
        var queueRevision: UInt64?
        var heldNativeTurnID: String?

        func recordResendOpen(reqID: String, runID: String?, summary: String?, canRespond: Bool? = nil) {
            if openResendRequestIDs.insert(reqID).inserted {
                resendOrder.append(reqID)
            }
            var meta = resendMetaByID[reqID] ?? ResendMeta(runID: nil, summary: nil, canRespond: true)
            if let runID = runID?.parityTrimmedNonEmpty { meta.runID = runID }
            if let summary = summary?.parityTrimmedNonEmpty { meta.summary = summary }
            if let canRespond { meta.canRespond = canRespond }
            resendMetaByID[reqID] = meta
        }

        func parseQueuedItem(_ item: [String: Any]) -> ThreadQueuedInputSummary? {
            ThreadQueuedInputSummary.parse(item)
        }

        func take(from list: inout [ThreadQueuedInputSummary], inputID: String) -> ThreadQueuedInputSummary? {
            guard let idx = list.firstIndex(where: { $0.inputID == inputID }) else { return nil }
            return list.remove(at: idx)
        }

        func isActive(_ runID: String?) -> Bool {
            guard let runID, let activeRunID else { return false }
            return runID == activeRunID
        }

        func holdInputs(_ items: [ThreadQueuedInputSummary], forRunID runID: String) {
            let reqID = "resend:\(runID)"
            recordResendOpen(reqID: reqID, runID: runID, summary: nil)
            var existing = heldInputsByRequestID[reqID] ?? []
            for item in items where !existing.contains(where: { $0.inputID == item.inputID }) {
                existing.append(item)
            }
            heldInputsByRequestID[reqID] = existing
        }

        for entry in sortedEntriesBySeqAscending(rawEntries) {
            let tag = ((entry["type"] as? String) ?? "").lowercased()
            switch tag {
            case "checkpoint":
                if let fold = entry["fold"] as? [String: Any] {
                    activeRunID = (fold["activeRunId"] as? String)?.parityTrimmedNonEmpty
                    activeRunInputIDs = (fold["activeRunInputIds"] as? [String]) ?? []
                    activeRunReachedEngine = (fold["activeRunReachedEngine"] as? Bool) ?? false
                    queuedInputs = ((fold["queuedInputs"] as? [[String: Any]]) ?? []).compactMap(parseQueuedItem)
                    steeredInputs = ((fold["steeredInputs"] as? [[String: Any]]) ?? []).compactMap(parseQueuedItem)
                    pendingSteers = ((fold["pendingSteers"] as? [[String: Any]]) ?? []).compactMap(parseQueuedItem)
                    startingInputIDs = (fold["startingInputIds"] as? [String]) ?? []
                    heldInputsByRequestID = [:]
                    openResendRequestIDs = []
                    resendOrder = []
                    resendMetaByID = [:]
                    if let openReqs = fold["openRequests"] as? [[String: Any]] {
                        for req in openReqs {
                            if ((req["kind"] as? String) ?? "").lowercased() == "resend",
                               let reqID = (req["requestId"] as? String)?.parityTrimmedNonEmpty {
                                recordResendOpen(
                                    reqID: reqID,
                                    runID: req["runId"] as? String,
                                    summary: (req["summary"] as? String)?.parityTrimmedNonEmpty
                                        ?? (req["context"] as? String)?.parityTrimmedNonEmpty,
                                    canRespond: req["canRespond"] as? Bool
                                )
                            }
                        }
                    }
                    if let rawHeld = fold["heldInputs"] as? [[String: Any]] {
                        for hold in rawHeld {
                            guard let reqID = (hold["requestId"] as? String)?.parityTrimmedNonEmpty else { continue }
                            let items = ((hold["inputs"] as? [[String: Any]]) ?? []).compactMap(parseQueuedItem)
                            heldInputsByRequestID[reqID] = items
                            if !items.isEmpty || openResendRequestIDs.contains(reqID) {
                                recordResendOpen(reqID: reqID, runID: hold["runId"] as? String, summary: nil)
                            }
                        }
                    }
                }
                if let card = entry["card"] as? [String: Any] {
                    queueRevision = uint64Value(card["queueRevision"])
                    if let startHold = card["startHold"] as? [String: Any] {
                        let reason = ((startHold["reason"] as? String) ?? "").lowercased()
                        if reason.isEmpty || reason == "unowned_turn" {
                            heldNativeTurnID = (startHold["nativeTurnId"] as? String)?.parityTrimmedNonEmpty
                        } else {
                            heldNativeTurnID = nil
                        }
                    } else {
                        heldNativeTurnID = nil
                    }
                }
                continue

            case "input.steering":
                guard let id = (entry["inputId"] as? String)?.parityTrimmedNonEmpty else { break }
                if let taken = take(from: &queuedInputs, inputID: id) {
                    pendingSteers.append(taken)
                }

            case "input.steer_read":
                guard let id = (entry["inputId"] as? String)?.parityTrimmedNonEmpty else { break }
                steeredInputs.removeAll { $0.inputID == id }

            case "input.accepted":
                guard let id = (entry["inputId"] as? String)?.parityTrimmedNonEmpty else { break }
                let known = queuedInputs.contains { $0.inputID == id }
                    || steeredInputs.contains { $0.inputID == id }
                    || pendingSteers.contains { $0.inputID == id }
                    || heldInputsByRequestID.values.contains { list in list.contains { $0.inputID == id } }
                if !known, let accepted = ThreadQueuedInputSummary.parse(entry) {
                    queuedInputs.append(accepted)
                    if (entry["startsRun"] as? Bool) == true {
                        startingInputIDs.append(id)
                    }
                }

            case "input.changed":
                guard let id = (entry["inputId"] as? String)?.parityTrimmedNonEmpty else { break }
                if (entry["startsRun"] as? Bool) == false {
                    startingInputIDs.removeAll { $0 == id }
                }
                if (entry["cancelled"] as? Bool) == true {
                    _ = take(from: &queuedInputs, inputID: id)
                    break
                }
                guard let idx = queuedInputs.firstIndex(where: { $0.inputID == id }) else { break }
                let existing = queuedInputs[idx]
                let updated = existing.replacing(text: entry["text"] as? String, mode: entry["mode"] as? String)
                queuedInputs[idx] = updated
                if let posU64 = uint64Value(entry["position"]) {
                    let posNum = Int(min(posU64, UInt64(Int.max)))
                    queuedInputs.remove(at: idx)
                    let targetIdx = min(posNum, queuedInputs.count)
                    queuedInputs.insert(updated, at: targetIdx)
                }

            case "input.delivered":
                guard let id = (entry["inputId"] as? String)?.parityTrimmedNonEmpty else { break }
                startingInputIDs.removeAll { $0 == id }
                let isSteer = ((entry["as"] as? String) ?? "").lowercased() == "steer"
                let outcome = ((entry["outcome"] as? String) ?? "").lowercased()
                let runID = (entry["runId"] as? String)?.parityTrimmedNonEmpty
                switch outcome {
                case "accepted":
                    let taken = isSteer
                        ? (take(from: &pendingSteers, inputID: id) ?? take(from: &queuedInputs, inputID: id))
                        : take(from: &queuedInputs, inputID: id)
                    if isSteer, let taken {
                        steeredInputs.append(taken)
                    }
                    if !isSteer && isActive(runID) {
                        activeRunReachedEngine = true
                    }
                case "declined":
                    activeRunInputIDs.removeAll { $0 == id }
                    if isSteer, let pending = take(from: &pendingSteers, inputID: id) {
                        queuedInputs.insert(pending, at: 0)
                    }
                    if isSteer && !queuedInputs.contains(where: { $0.inputID == id }),
                       let steered = take(from: &steeredInputs, inputID: id) {
                        queuedInputs.append(steered.replacing(mode: "followup"))
                    }
                case "refused":
                    activeRunInputIDs.removeAll { $0 == id }
                    _ = take(from: &queuedInputs, inputID: id)
                    if isSteer {
                        _ = take(from: &pendingSteers, inputID: id)
                    }
                default:
                    activeRunInputIDs.removeAll { $0 == id }
                    let taken = isSteer
                        ? (take(from: &pendingSteers, inputID: id)
                            ?? take(from: &queuedInputs, inputID: id)
                            ?? take(from: &steeredInputs, inputID: id))
                        : take(from: &queuedInputs, inputID: id)
                    if let taken, let runID {
                        holdInputs([taken], forRunID: runID)
                    }
                }

            case "run.started":
                activeRunID = (entry["runId"] as? String)?.parityTrimmedNonEmpty
                activeRunInputIDs = (entry["inputIds"] as? [String]) ?? []
                activeRunReachedEngine = false
                steeredInputs = []

            case "run.accepted", "item.completed":
                let runID = (entry["runId"] as? String)?.parityTrimmedNonEmpty
                if isActive(runID) {
                    activeRunReachedEngine = true
                }

            case "request.opened", "request_opened":
                let kind = ((entry["kind"] as? String) ?? "").lowercased()
                let runID = (entry["runId"] as? String)?.parityTrimmedNonEmpty
                if kind != "resend" && isActive(runID) {
                    activeRunReachedEngine = true
                }
                if kind == "resend", let reqID = (entry["requestId"] as? String)?.parityTrimmedNonEmpty {
                    recordResendOpen(
                        reqID: reqID,
                        runID: runID,
                        summary: (entry["summary"] as? String)?.parityTrimmedNonEmpty
                            ?? (entry["context"] as? String)?.parityTrimmedNonEmpty,
                        canRespond: entry["canRespond"] as? Bool
                    )
                }

            case "request.resolved", "request_resolved":
                guard let reqID = (entry["requestId"] as? String)?.parityTrimmedNonEmpty else { break }
                openResendRequestIDs.remove(reqID)
                resendMetaByID.removeValue(forKey: reqID)
                if let held = heldInputsByRequestID.removeValue(forKey: reqID),
                   ((entry["outcome"] as? String) ?? "").lowercased() == "resend" {
                    queuedInputs = held + queuedInputs
                }

            case "run.finished":
                let runID = (entry["runId"] as? String)?.parityTrimmedNonEmpty
                guard isActive(runID), let finishedRunID = runID else { break }
                let runInputs = activeRunInputIDs
                activeRunInputIDs = []
                let outcome = ((entry["outcome"] as? String) ?? "").lowercased()
                let unknownOutcome = outcome != "completed" && outcome != "failed" && outcome != "interrupted"
                let resendOpen = openResendRequestIDs.contains("resend:\(finishedRunID)")
                if activeRunReachedEngine {
                    for id in runInputs {
                        _ = take(from: &queuedInputs, inputID: id)
                    }
                } else if unknownOutcome || resendOpen {
                    var held: [ThreadQueuedInputSummary] = []
                    for id in runInputs {
                        if let taken = take(from: &queuedInputs, inputID: id) {
                            held.append(taken)
                        }
                    }
                    holdInputs(held, forRunID: finishedRunID)
                }
                if !pendingSteers.isEmpty {
                    let pending = pendingSteers
                    pendingSteers = []
                    holdInputs(pending, forRunID: finishedRunID)
                }
                activeRunID = nil
                activeRunReachedEngine = false

            default:
                break
            }

            if !startingInputIDs.isEmpty {
                let activeSet = Set(activeRunInputIDs)
                let queuedSet = Set(queuedInputs.map(\.inputID))
                startingInputIDs.removeAll { !queuedSet.contains($0) || activeSet.contains($0) }
            }
        }

        let activeSet = Set(activeRunInputIDs)
        let startingSet = Set(startingInputIDs)
        let visibleQueued = queuedInputs.filter { !activeSet.contains($0.inputID) && !startingSet.contains($0.inputID) }
        let openResendRequests: [ThreadResendRequestCard] = resendOrder.compactMap { reqID in
            guard openResendRequestIDs.contains(reqID) else { return nil }
            let meta = resendMetaByID[reqID]
            let held = heldInputsByRequestID[reqID] ?? []
            let inferredRunID = meta?.runID ?? (reqID.hasPrefix("resend:") ? String(reqID.dropFirst("resend:".count)).parityTrimmedNonEmpty : nil)
            let summary = meta?.summary ?? ""
            return ThreadResendRequestCard(
                requestID: reqID,
                runID: inferredRunID,
                summary: summary,
                heldInputs: held,
                canRespond: meta?.canRespond ?? true
            )
        }
        return (visibleQueued, queueRevision, heldNativeTurnID, openResendRequests)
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
                requestKind: card.requestKind == .value ? existing?.requestKind ?? .value : card.requestKind,
                delivery: card.delivery ?? existing?.delivery,
                siteOrigin: card.siteOrigin ?? existing?.siteOrigin,
                canRespond: card.canRespond,
                resolutionLabel: card.resolutionLabel ?? existing?.resolutionLabel,
                vault: card.vault?.merged(over: existing?.vault) ?? existing?.vault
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
                expiresAt: card.expiresAt ?? existing?.expiresAt,
                targetPath: card.targetPath ?? existing?.targetPath,
                need: card.need ?? existing?.need,
                tabID: card.tabID ?? existing?.tabID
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
