import Foundation

/// Pure inbox `HostFrame::Inbox` (`DecisionItem`) parser for `LiveGoatCoreClientFrames`.
///
/// Aligns with `crates/goat2-contracts/src/decision.rs` (`DecisionItem`, `DecisionPending`,
/// `DecisionEscalation`) and RN `decisionInbox.ts:856-960`:
/// - Drops `usage_limit` items (shown only on the bot's needs-you strip, never in Inbox).
/// - Always sets `requiresBiometricApproval: false` (L9-02, no-Face-ID ruling).
/// - Reads `recommended`, `machine`, `routedTo`, `escalation`, `handoff`, `secret`, `approval`, and `questions` (L9-07).
extension LiveGoatCoreClientFrames {
    func parseDecisionItem(
        _ obj: [String: Any],
        environmentID: String,
        envName: String,
        nowMs: Int64
    ) -> (InboxDecisionItem, InboxResolutionMeta)? {
        guard let itemID = (obj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !itemID.isEmpty else {
            return nil
        }
        // Only open items belong in the active Priority Inbox (`crates/goat2-contracts/src/decision.rs` DecisionStatus::Open).
        if let rawStatus = (obj["status"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
           !rawStatus.isEmpty,
           rawStatus != "open" {
            return nil
        }
        let source = ((obj["source"] as? String) ?? "pending_request").lowercased()
        let rawKind = ((obj["kind"] as? String) ?? "").lowercased()
        // RN `decisionInbox.ts:856-960` & #6664: `usage_limit` is never an Inbox item.
        if rawKind == "usage_limit" {
            return nil
        }
        // Wire-truncated items (`DecisionItem.truncated == true`, `crates/goat2-contracts/src/decision.rs:195`)
        // stay visible in Inbox but must be answered from their full thread dock because options or questions
        // may have been omitted on the wire. Accept `"clamped"` as a legacy alias as well.
        let isClamped = ((obj["truncated"] as? Bool) == true) || ((obj["clamped"] as? Bool) == true)
        let externalSendWarning = (obj["externalSendWarning"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty

        let remoteMachine = obj["machine"] as? [String: Any]
        let remoteMachineNodeID = (remoteMachine?["nodeId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let remoteMachineName = (remoteMachine?["name"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let canonicalPairedEnv = remoteMachineNodeID.flatMap { catalog.transportEnvironmentID(forLocalNodeID: $0) }
        let resolvedMachineID = canonicalPairedEnv ?? remoteMachineNodeID ?? environmentID
        let isDirectPairedHost = (resolvedMachineID == environmentID)
        let resolvedMachineName = remoteMachineName ?? envName

        let fromObj = obj["from"] as? [String: Any]
        let dockObj = obj["dock"] as? [String: Any]
        let pendingObj = obj["pending"] as? [String: Any]
        let rawThreadID = (pendingObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (dockObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (fromObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? ""
        // Hub-synthesized remote items (`pending == nil && dock == nil` or `:remote-` IDs) cannot be
        // directly answered from Inbox and must route to Open thread (`P1-11`).
        let isSynthesizedRemote = (pendingObj == nil && dockObj == nil && source != "decision")
            || itemID.contains(":remote-")
        let requestID: String
        if isSynthesizedRemote {
            requestID = ""
        } else {
            requestID = (pendingObj?["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? (dockObj?["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? itemID
        }

        let rawQuestions = (pendingObj?["questions"] as? [[String: Any]]) ?? []
        let firstQuestion = rawQuestions.first
        let firstQuestionID = (firstQuestion?["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let approvalObj = pendingObj?["approval"] as? [String: Any]
        let handoffObj = (pendingObj?["handoff"] as? [String: Any]) ?? (obj["handoff"] as? [String: Any])
        let secretObj = (pendingObj?["secret"] as? [String: Any]) ?? (obj["secret"] as? [String: Any])

        let kind: InboxDecisionKind
        if source == "decision" || rawKind == "decision" {
            kind = .decision
        } else if rawKind == "handoff" || handoffObj != nil {
            kind = .handoff
        } else if rawKind == "secret" || secretObj != nil {
            kind = .secret
        } else if rawKind == "question" || rawKind == "user_input" || rawKind == "resend" || !rawQuestions.isEmpty {
            kind = .userInput
        } else if rawKind == "approval" || rawKind == "signin" || approvalObj != nil {
            kind = .approval
        } else {
            // Drop unrecognized non-RN kinds (e.g. runFailure/runningUpdate/completedResult).
            return nil
        }

        var options: [(id: String, label: String)] = []
        var decisionOptions: [InboxDecisionOption] = []
        if let topOpts = obj["options"] as? [[String: Any]] {
            for opt in topOpts {
                let id = (opt["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? id
                let consequence = (opt["consequence"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                if !label.isEmpty {
                    let resolvedID = id.isEmpty ? label : id
                    options.append((resolvedID, label))
                    decisionOptions.append(InboxDecisionOption(id: resolvedID, label: label, consequence: consequence))
                }
            }
        }
        let projectedQuestions: [InboxQuestion] = rawQuestions.enumerated().compactMap { index, qObj in
            let qID = (qObj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "q-\(index)"
            let qText = (qObj["question"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? (qObj["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? ""
            guard !qText.isEmpty else { return nil }
            let qHeader = (qObj["header"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            let qOpts: [InboxQuestionOption] = ((qObj["options"] as? [[String: Any]]) ?? []).compactMap { opt in
                let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                    ?? (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                    ?? ""
                guard !label.isEmpty else { return nil }
                let desc = (opt["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                let val = (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                return InboxQuestionOption(label: label, description: desc, value: val)
            }
            let multi = (qObj["multiSelect"] as? Bool) ?? false
            // Rust `UserInputQuestion` uses `allowCustomAnswer` (not `allowsCustomAnswer`) (`P1-11`).
            let allowsCustom = (qObj["allowCustomAnswer"] as? Bool) ?? (qObj["allowsCustomAnswer"] as? Bool) ?? true
            return InboxQuestion(
                id: qID, header: qHeader, question: qText, options: qOpts,
                multiSelect: multi, allowsCustomAnswer: allowsCustom
            )
        }
        if options.isEmpty, let qOpts = firstQuestion?["options"] as? [[String: Any]] {
            for opt in qOpts {
                let val = (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? val
                if !label.isEmpty { options.append((val.isEmpty ? label : val, label)) }
            }
        }

        let threadTitle = (fromObj?["threadTitle"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let parentTitle = (fromObj?["parentThreadTitle"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let routedToParent = ((obj["routedTo"] as? String)?.lowercased() == "parent")
        let escalation: InboxEscalation? = (obj["escalation"] as? [String: Any]).flatMap { esc in
            let by = (esc["by"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "Agent"
            let reason = (esc["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? ""
            guard !reason.isEmpty else { return nil }
            return InboxEscalation(by: by, reason: reason)
        }

        let title = (obj["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? threadTitle
            ?? "Attention needed"
        let summary = (obj["context"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (approvalObj?["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (firstQuestion?["question"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (handoffObj?["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (secretObj?["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? "Action required on \(resolvedMachineName)"
        let createdRaw = (obj["createdAt"] as? String)?.nilIfEmpty ?? (obj["updatedAt"] as? String)
        let createdAt = Self.parseRFC3339Ms(createdRaw).map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let scopedThreadID = HostScopedThreadID.format(
            environmentID: resolvedMachineID,
            threadID: rawThreadID.isEmpty ? itemID : rawThreadID
        )

        let approvalRequest: InboxApprovalRequest? = kind == .approval
            ? Self.parseInboxApprovalRequest(
                approvalObj: approvalObj,
                topOptions: options,
                isSignin: rawKind == "signin",
                isLive: !isSynthesizedRemote,
                fallbackSummary: summary,
                externalSendWarning: externalSendWarning
            )
            : nil
        let effectiveQuestions: [InboxQuestion] = {
            if !projectedQuestions.isEmpty { return projectedQuestions }
            guard rawKind == "resend" else { return [] }
            let resendOptions: [InboxQuestionOption] = options.isEmpty
                ? [
                    InboxQuestionOption(label: "Resend", value: "resend"),
                    InboxQuestionOption(label: "Drop", value: "dropped"),
                ]
                : options.map { InboxQuestionOption(label: $0.label, value: $0.id) }
            return [
                InboxQuestion(
                    id: "goat2:resend",
                    header: "Delivery uncertain",
                    question: summary,
                    options: resendOptions,
                    multiSelect: false,
                    allowsCustomAnswer: false
                ),
            ]
        }()
        // L9-07: `DecisionItem.recommended` is the contract key (`crates/goat2-contracts/src/decision.rs:151`).
        let recommendedID = (obj["recommended"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (obj["recommendedOptionId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let durableDecision: InboxDurableDecision? = kind == .decision
            ? InboxDurableDecision(title: title, context: summary, options: decisionOptions, recommendedOptionID: recommendedID)
            : nil
        let handoffRequest: InboxHandoffRequest? = kind == .handoff
            ? Self.parseInboxHandoffRequest(handoffObj, fallbackTitle: title, fallbackReason: summary)
            : nil
        let secretRequest: InboxSecretRequest? = kind == .secret
            ? Self.parseInboxSecretRequest(secretObj, fallbackLabel: title, fallbackReason: summary)
            : nil

        let item = InboxDecisionItem(
            id: itemID,
            threadID: scopedThreadID,
            kind: kind,
            title: title,
            summary: summary,
            requiresBiometricApproval: false,
            machineID: resolvedMachineID,
            threadTitle: threadTitle,
            routedToParent: routedToParent,
            parentTitle: parentTitle,
            escalation: escalation,
            approval: approvalRequest,
            questions: effectiveQuestions,
            decision: durableDecision,
            handoff: handoffRequest,
            secret: secretRequest,
            canOperate: !isClamped && !isSynthesizedRemote,
            createdAt: createdAt
        )
        let meta = InboxResolutionMeta(
            itemID: itemID,
            environmentID: environmentID,
            threadID: rawThreadID,
            requestID: requestID,
            source: source,
            requestKind: rawKind,
            firstQuestionID: firstQuestionID ?? (rawKind == "resend" ? "goat2:resend" : nil),
            options: options,
            remoteMachineNodeID: isDirectPairedHost ? nil : remoteMachineNodeID,
            remoteMachineName: isDirectPairedHost ? nil : remoteMachineName,
            secretRequestKind: secretRequest?.requestKind
        )
        return (item, meta)
    }

    private static func parseInboxApprovalRequest(
        approvalObj: [String: Any]?,
        topOptions: [(id: String, label: String)],
        isSignin: Bool,
        isLive: Bool,
        fallbackSummary: String,
        externalSendWarning: String? = nil
    ) -> InboxApprovalRequest {
        func mapDecision(_ raw: String) -> InboxApprovalDecision? {
            switch raw.lowercased() {
            case "accept": return .accept
            case "acceptforsession", "accept_for_session": return .acceptForSession
            case "acceptalways", "accept_always": return .acceptAlways
            case "decline": return .decline
            case "cancel": return .cancel
            default: return nil
            }
        }
        func defaultLabel(for raw: String, decision: InboxApprovalDecision) -> String {
            let lower = raw.lowercased()
            if lower == "acceptalways" || lower == "accept_always" {
                return "Allow always"
            }
            switch decision {
            case .accept: return isSignin ? "Continue" : "Allow once"
            case .acceptForSession: return "Allow session"
            case .acceptAlways: return "Always allow"
            case .decline: return "Decline"
            case .cancel: return "Cancel"
            }
        }
        var parsedOptions: [InboxApprovalOption] = ((approvalObj?["options"] as? [[String: Any]]) ?? []).compactMap { opt in
            let rawDec = (opt["decision"] as? String) ?? ""
            guard let decision = mapDecision(rawDec) else { return nil }
            let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? defaultLabel(for: rawDec, decision: decision)
            return InboxApprovalOption(decision: decision, label: label)
        }
        if parsedOptions.isEmpty {
            parsedOptions = topOptions.compactMap { opt in
                guard let decision = mapDecision(opt.id) else { return nil }
                let label = opt.label.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                    ?? defaultLabel(for: opt.id, decision: decision)
                return InboxApprovalOption(decision: decision, label: label)
            }
        }
        let fallbackOptions: [InboxApprovalOption] = isSignin
            ? [
                InboxApprovalOption(decision: .accept, label: "Continue"),
                InboxApprovalOption(decision: .cancel, label: "Cancel"),
            ]
            : InboxApprovalRequest.defaultOptions
        let resolvedAppName = (approvalObj?["appName"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (isSignin ? "Sign in" : nil)
        return InboxApprovalRequest(
            detail: (approvalObj?["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? fallbackSummary,
            reason: (approvalObj?["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
            options: parsedOptions.isEmpty ? fallbackOptions : parsedOptions,
            isLive: isLive,
            appName: resolvedAppName,
            externalSendWarning: externalSendWarning
        )
    }

    private static func parseInboxHandoffRequest(
        _ obj: [String: Any]?,
        fallbackTitle: String,
        fallbackReason: String
    ) -> InboxHandoffRequest {
        // Rust `HandoffTargetKnown` serializes as a tagged object `{"kind": "browser"|"desktop"|"phone", ...}` (`P1-11`).
        let rawTarget = (
            ((obj?["target"] as? [String: Any])?["kind"] as? String)
                ?? (obj?["target"] as? String)
                ?? (obj?["surface"] as? String)
                ?? ""
        ).lowercased()
        let target: InboxHandoffTarget = switch rawTarget {
        case "desktop", "app": .desktop
        case "browser", "web": .browser
        default: .other
        }
        let rawKind = (obj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "handoff"
        let rawState = (obj?["state"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "waiting"
        return InboxHandoffRequest(
            title: (obj?["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? (obj?["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? fallbackTitle,
            reason: (obj?["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? fallbackReason,
            target: target,
            kindLabel: rawKind,
            stateLabel: rawState,
            canCancel: (obj?["canCancel"] as? Bool) ?? true
        )
    }

    private static func parseInboxSecretRequest(
        _ obj: [String: Any]?,
        fallbackLabel: String,
        fallbackReason: String
    ) -> InboxSecretRequest {
        let rawKind = ((obj?["kind"] as? String) ?? (obj?["requestKind"] as? String) ?? "value").lowercased()
        let requestKind: InboxSecretRequestKind = switch rawKind {
        case "login": .login
        case "card": .card
        default: .value
        }
        return InboxSecretRequest(
            label: (obj?["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? fallbackLabel,
            reason: (obj?["reason"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? fallbackReason,
            requestKind: requestKind,
            placeholder: (obj?["placeholder"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
            privacyNote: (obj?["privacyNote"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        )
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
