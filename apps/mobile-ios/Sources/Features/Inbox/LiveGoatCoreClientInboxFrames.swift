import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Strongly-typed mirror of Rust `FfiWireInboxItem` (`crates/goat2-client-ffi/src/mobile_wire_ffi.rs:373`),
/// produced directly by `GoatClientCore.wireProjectInboxItem` when `GoatClientCore` is linked.
struct WireInboxItemProjection: Equatable, Sendable {
    let id: String
    let threadID: String?
    let requestID: String?
    let kind: String
    let isLiveAnswerable: Bool
    let shouldOpenThreadInstead: Bool
    let supportsAcceptAlways: Bool
    let allowCustomAnswer: Bool
    let handoffTargetKind: String?
    let summary: String

    static func project(_ obj: [String: Any]) -> WireInboxItemProjection? {
        #if canImport(GoatClientCore)
        guard JSONSerialization.isValidJSONObject(obj),
              let data = try? JSONSerialization.data(withJSONObject: obj),
              let json = String(data: data, encoding: .utf8),
              let ffi = try? GoatClientCore.wireProjectInboxItem(itemJson: json) else {
            return nil
        }
        return WireInboxItemProjection(
            id: ffi.id,
            threadID: ffi.threadId,
            requestID: ffi.requestId,
            kind: ffi.kind,
            isLiveAnswerable: ffi.isLiveAnswerable,
            shouldOpenThreadInstead: ffi.shouldOpenThreadInstead,
            supportsAcceptAlways: ffi.supportsAcceptAlways,
            allowCustomAnswer: ffi.allowCustomAnswer,
            handoffTargetKind: ffi.handoffTargetKind,
            summary: ffi.summary
        )
        #else
        return projectFallback(obj)
        #endif
    }

    #if !canImport(GoatClientCore)
    /// Faithful SPM headless mirror of Rust `project_inbox_item` (`crates/goat2-client-core/src/feed_projection/requests.rs:606`).
    private static func projectFallback(_ obj: [String: Any]) -> WireInboxItemProjection {
        let id = (obj["id"] as? String) ?? ""
        let source = obj["source"] as? String
        let pending = obj["pending"] as? [String: Any]
        let dock = obj["dock"] as? [String: Any]
        let from = obj["from"] as? [String: Any]

        let threadID = (pending?["threadId"] as? String)?.nilIfEmpty
            ?? (dock?["threadId"] as? String)?.nilIfEmpty
            ?? (from?["threadId"] as? String)?.nilIfEmpty
            ?? (obj["threadId"] as? String)?.nilIfEmpty

        let isSynthesizedRemote = pending == nil && dock == nil && (source != "decision" || id.contains(":remote-"))
        let hasLiveSurface = !isSynthesizedRemote && (pending != nil || dock != nil || source == "decision")

        let requestID: String? = hasLiveSurface
            ? ((pending?["requestId"] as? String)?.nilIfEmpty
                ?? (dock?["requestId"] as? String)?.nilIfEmpty
                ?? (obj["requestId"] as? String)?.nilIfEmpty
                ?? ((source == "decision" && !id.isEmpty) ? id : nil))
            : nil

        let rawKind = (obj["kind"] as? String)
            ?? (pending?["kind"] as? String)
            ?? (dock?["kind"] as? String)
            ?? (source == "decision" ? "decision" : "unknown")

        let approvalObj = pending?["approval"] as? [String: Any]
        let isCodexHooks = (approvalObj?["kind"] as? String) == "codex-hooks"

        let itemObj = (pending?["item"] as? [String: Any]) ?? (dock?["item"] as? [String: Any])
        let approvalOptions = (approvalObj?["options"] as? [[String: Any]])
            ?? (itemObj?["options"] as? [[String: Any]])
            ?? (obj["approvalOptions"] as? [[String: Any]])
            ?? []
        let supportsAcceptAlways = approvalOptions.contains { opt in
            (opt["decision"] as? String) == "acceptAlways" && (opt["label"] is String)
        }

        let questions = (pending?["questions"] as? [[String: Any]])
            ?? (itemObj?["questions"] as? [[String: Any]])
            ?? (obj["questions"] as? [[String: Any]])
            ?? []
        let allowCustomAnswer = (obj["allowCustomAnswer"] as? Bool)
            ?? questions.contains { q in
                (q["id"] as? String)?.nilIfEmpty != nil && (q["allowCustomAnswer"] as? Bool) == true
            }

        let handoffObj = (pending?["handoff"] as? [String: Any])
            ?? (dock?["handoff"] as? [String: Any])
            ?? (obj["handoff"] as? [String: Any])
        // Match Rust `parse_handoff` (`requests.rs:380`): tagged object `target.kind` only.
        let handoffTargetKind = ((handoffObj?["target"] as? [String: Any])?["kind"] as? String)

        let summary = (obj["title"] as? String)?.nilIfEmpty
            ?? (obj["summary"] as? String)?.nilIfEmpty
            ?? (pending?["summary"] as? String)
            ?? (dock?["summary"] as? String)
            ?? (obj["context"] as? String)
            ?? ""

        let isTruncated = (obj["truncated"] as? Bool) == true
        let isOpen = (obj["status"] as? String).map { $0 == "open" } ?? true
        let isLiveAnswerable = hasLiveSurface
            && isOpen
            && !isTruncated
            && !isCodexHooks
            && requestID != nil
            && rawKind != "usage_limit"

        return WireInboxItemProjection(
            id: id,
            threadID: threadID,
            requestID: requestID,
            kind: rawKind,
            isLiveAnswerable: isLiveAnswerable,
            shouldOpenThreadInstead: !isLiveAnswerable,
            supportsAcceptAlways: supportsAcceptAlways,
            allowCustomAnswer: allowCustomAnswer,
            handoffTargetKind: handoffTargetKind,
            summary: summary
        )
    }
    #endif
}

/// Delegated `HostFrame::Inbox` (`DecisionItem`) projector for `LiveGoatCoreClientFrames`.
///
/// Delegates core wire classification, `requestId`/`threadId` resolution, `truncated`/`codex-hooks`/
/// `:remote-` operability, `acceptAlways`, `allowCustomAnswer`, and tagged `handoff.target.kind`
/// to Rust `GoatClientCore.wireProjectInboxItem` (`crates/goat2-client-ffi/src/mobile_wire_ffi.rs:577`),
/// while extracting UI card presentation fields (`routedToParent`, `escalation`, `machine`, options).
extension LiveGoatCoreClientFrames {
    func parseDecisionItem(
        _ obj: [String: Any],
        environmentID: String,
        envName: String,
        nowMs: Int64,
        preProjected: WireInboxItemProjection? = nil
    ) -> (InboxDecisionItem, InboxResolutionMeta)? {
        // Only open items belong in the active Priority Inbox (`DecisionStatus::Open`).
        if let rawStatus = (obj["status"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
           !rawStatus.isEmpty,
           rawStatus != "open" {
            return nil
        }

        guard let projected = preProjected ?? WireInboxItemProjection.project(obj) else {
            return nil
        }
        let itemID = projected.id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !itemID.isEmpty else { return nil }

        let source = ((obj["source"] as? String) ?? "pending_request").lowercased()
        let wireKind = projected.kind.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        // RN `decisionInbox.ts:856-960` & #6664: `usage_limit` is never an Inbox item.
        if wireKind == "usage_limit" { return nil }

        let pendingObj = obj["pending"] as? [String: Any]
        let fromObj = obj["from"] as? [String: Any]
        let approvalObj = pendingObj?["approval"] as? [String: Any]
        let handoffObj = (pendingObj?["handoff"] as? [String: Any]) ?? (obj["handoff"] as? [String: Any])
        let secretObj = (pendingObj?["secret"] as? [String: Any]) ?? (obj["secret"] as? [String: Any])
        let rawQuestions = (pendingObj?["questions"] as? [[String: Any]]) ?? []

        guard let kind = Self.resolveInboxKind(
            wireKind: wireKind,
            source: source,
            hasHandoff: handoffObj != nil,
            hasSecret: secretObj != nil,
            hasQuestions: !rawQuestions.isEmpty,
            hasApproval: approvalObj != nil
        ) else {
            return nil
        }

        let isLegacyClamped = (obj["clamped"] as? Bool) == true
        let isTruncated = (obj["truncated"] as? Bool) == true
        let rawThreadID = projected.threadID?.trimmedNonEmpty ?? ""
        let requestID = projected.requestID?.trimmedNonEmpty ?? ""
        let isSynthesizedRemote = itemID.contains(":remote-")
            || (pendingObj == nil && obj["dock"] == nil && source != "decision")
            || (isTruncated && requestID.isEmpty)
        let canOperate = projected.isLiveAnswerable && !isLegacyClamped && !isSynthesizedRemote
        let externalSendWarning = (obj["externalSendWarning"] as? String)?.trimmedNonEmpty

        let remoteMachine = obj["machine"] as? [String: Any]
        let extractedRemote = inboxExtractRemoteHost(
            fromObj: fromObj,
            machineObj: remoteMachine,
            environmentID: environmentID
        )
        let remoteMachineNodeID = extractedRemote.remoteHost
        let remoteMachineName = extractedRemote.remoteName
        let canonicalPairedEnv = remoteMachineNodeID.flatMap { catalog.transportEnvironmentID(forLocalNodeID: $0) }
        let resolvedMachineID = canonicalPairedEnv ?? remoteMachineNodeID ?? environmentID
        let isDirectPairedHost = (resolvedMachineID == environmentID)
        let resolvedMachineName = isDirectPairedHost
            ? (remoteMachineName ?? envName)
            : (remoteMachineName ?? remoteMachineNodeID ?? envName)

        let firstQuestion = rawQuestions.first
        let firstQuestionID = (firstQuestion?["id"] as? String)?.trimmedNonEmpty

        let (options, decisionOptions) = Self.extractTopOptions(obj: obj, firstQuestion: firstQuestion)
        let threadTitle = (fromObj?["threadTitle"] as? String)?.trimmedNonEmpty
        let parentTitle = (fromObj?["parentThreadTitle"] as? String)?.trimmedNonEmpty
        let routedToParent = ((obj["routedTo"] as? String)?.lowercased() == "parent")
        let escalation: InboxEscalation? = (obj["escalation"] as? [String: Any]).flatMap { esc in
            guard let reason = (esc["reason"] as? String)?.trimmedNonEmpty else { return nil }
            let by = (esc["by"] as? String)?.trimmedNonEmpty ?? "Agent"
            return InboxEscalation(by: by, reason: reason)
        }

        let title = (obj["title"] as? String)?.trimmedNonEmpty
            ?? projected.summary.trimmedNonEmpty
            ?? threadTitle
            ?? "Attention needed"
        let summary = (obj["context"] as? String)?.trimmedNonEmpty
            ?? (approvalObj?["prompt"] as? String)?.trimmedNonEmpty
            ?? (firstQuestion?["question"] as? String)?.trimmedNonEmpty
            ?? (handoffObj?["reason"] as? String)?.trimmedNonEmpty
            ?? (secretObj?["reason"] as? String)?.trimmedNonEmpty
            ?? projected.summary.trimmedNonEmpty
            ?? "Action required on \(resolvedMachineName)"
        let createdRaw = (obj["createdAt"] as? String)?.nilIfEmpty ?? (obj["updatedAt"] as? String)
        let createdAt = Self.parseRFC3339Ms(createdRaw).map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let effectiveRawThreadID = rawThreadID.isEmpty ? itemID : rawThreadID
        // P1-3: For non-directly-paired remote items relayed by a Hub, encode a hub-scoped
        // `goat2-remote:<encodedNode>:<rawThreadId>` thread ID so `openThread` routes cleanly
        // through the relaying Hub even if the peer is absent from `fleetPeer` catalog.
        let scopedThreadID: String = {
            if !isDirectPairedHost,
               canonicalPairedEnv == nil,
               let remoteNode = remoteMachineNodeID,
               !remoteNode.isEmpty {
                let encodedThread = inboxEncodeRemoteMachineThreadID(nodeID: remoteNode, rawThreadID: effectiveRawThreadID)
                return HostScopedThreadID.format(environmentID: environmentID, threadID: encodedThread)
            }
            return HostScopedThreadID.format(environmentID: resolvedMachineID, threadID: effectiveRawThreadID)
        }()

        let approvalRequest: InboxApprovalRequest? = kind == .approval
            ? Self.parseInboxApprovalRequest(
                approvalObj: approvalObj,
                topOptions: options,
                isSignin: wireKind == "signin",
                isLive: canOperate,
                fallbackSummary: summary,
                externalSendWarning: externalSendWarning
            )
            : nil
        let effectiveQuestions = Self.buildQuestions(
            rawQuestions: rawQuestions,
            wireKind: wireKind,
            topOptions: options,
            summary: summary
        )
        let recommendedID = (obj["recommended"] as? String)?.trimmedNonEmpty
            ?? (obj["recommendedOptionId"] as? String)?.trimmedNonEmpty
        let durableDecision: InboxDurableDecision? = kind == .decision
            ? InboxDurableDecision(title: title, context: summary, options: decisionOptions, recommendedOptionID: recommendedID)
            : nil
        let handoffRequest: InboxHandoffRequest? = kind == .handoff
            ? Self.parseInboxHandoffRequest(
                handoffObj,
                projectedTargetKind: projected.handoffTargetKind,
                fallbackTitle: title,
                fallbackReason: summary
            )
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
            canOperate: canOperate,
            createdAt: createdAt
        )
        let meta = InboxResolutionMeta(
            itemID: itemID,
            environmentID: environmentID,
            threadID: rawThreadID,
            requestID: requestID,
            source: source,
            requestKind: wireKind,
            firstQuestionID: firstQuestionID ?? (wireKind == "resend" ? "goat2:resend" : nil),
            options: options,
            remoteMachineNodeID: isDirectPairedHost ? nil : remoteMachineNodeID,
            remoteMachineName: isDirectPairedHost ? nil : remoteMachineName,
            secretRequestKind: secretRequest?.requestKind
        )
        InboxRelayOriginRegistry.record(InboxRelayOriginRecord(
            itemID: itemID,
            transportEnvironmentID: environmentID,
            canonicalOwnerID: resolvedMachineID,
            fromHost: isDirectPairedHost ? nil : remoteMachineNodeID,
            remoteMachineName: isDirectPairedHost ? nil : resolvedMachineName,
            rawThreadID: effectiveRawThreadID,
            requestID: requestID,
            isDirectToOwner: isDirectPairedHost,
            isSynthesizedRemote: isSynthesizedRemote,
            canOperate: canOperate,
            isOwnerOnly: InboxRequestMatcher.isOwnerOnly(requestID)
                || ["codex-hooks", "codex_hooks"].contains((approvalObj?["kind"] as? String)?.lowercased())
        ), on: self)
        return (item, meta)
    }

    private static func resolveInboxKind(
        wireKind: String,
        source: String,
        hasHandoff: Bool,
        hasSecret: Bool,
        hasQuestions: Bool,
        hasApproval: Bool
    ) -> InboxDecisionKind? {
        switch wireKind {
        case "decision": return .decision
        case "handoff": return .handoff
        case "secret": return .secret
        case "question", "user_input", "resend": return .userInput
        case "approval", "signin": return .approval
        case "usage_limit": return nil
        case "", "unknown":
            if source == "decision" { return .decision }
            if hasHandoff { return .handoff }
            if hasSecret { return .secret }
            if hasQuestions { return .userInput }
            if hasApproval { return .approval }
            return nil
        default:
            return nil
        }
    }

    private static func extractTopOptions(
        obj: [String: Any],
        firstQuestion: [String: Any]?
    ) -> (options: [(id: String, label: String)], decisionOptions: [InboxDecisionOption]) {
        var options: [(id: String, label: String)] = []
        var decisionOptions: [InboxDecisionOption] = []
        if let topOpts = obj["options"] as? [[String: Any]] {
            for opt in topOpts {
                let id = (opt["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let label = (opt["label"] as? String)?.trimmedNonEmpty ?? id
                let consequence = (opt["consequence"] as? String)?.trimmedNonEmpty
                if !label.isEmpty {
                    let resolvedID = id.isEmpty ? label : id
                    options.append((resolvedID, label))
                    decisionOptions.append(InboxDecisionOption(id: resolvedID, label: label, consequence: consequence))
                }
            }
        }
        if options.isEmpty, let qOpts = firstQuestion?["options"] as? [[String: Any]] {
            for opt in qOpts {
                let val = (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let label = (opt["label"] as? String)?.trimmedNonEmpty ?? val
                if !label.isEmpty { options.append((val.isEmpty ? label : val, label)) }
            }
        }
        return (options, decisionOptions)
    }

    private static func buildQuestions(
        rawQuestions: [[String: Any]],
        wireKind: String,
        topOptions: [(id: String, label: String)],
        summary: String
    ) -> [InboxQuestion] {
        let projected: [InboxQuestion] = rawQuestions.enumerated().compactMap { index, qObj in
            let qID = (qObj["id"] as? String)?.trimmedNonEmpty ?? "q-\(index)"
            let qText = (qObj["question"] as? String)?.trimmedNonEmpty
                ?? (qObj["prompt"] as? String)?.trimmedNonEmpty
                ?? ""
            guard !qText.isEmpty else { return nil }
            let qHeader = (qObj["header"] as? String)?.trimmedNonEmpty
            let qOpts: [InboxQuestionOption] = ((qObj["options"] as? [[String: Any]]) ?? []).compactMap { opt in
                let label = (opt["label"] as? String)?.trimmedNonEmpty
                    ?? (opt["value"] as? String)?.trimmedNonEmpty
                    ?? ""
                guard !label.isEmpty else { return nil }
                return InboxQuestionOption(
                    label: label,
                    description: (opt["description"] as? String)?.trimmedNonEmpty,
                    value: (opt["value"] as? String)?.trimmedNonEmpty
                )
            }
            // RN `allowCustomAnswer !== false`: omitted defaults to `true` (`P1-6`).
            let allowsCustom = (qObj["allowCustomAnswer"] as? Bool)
                ?? (qObj["allowsCustomAnswer"] as? Bool)
                ?? true
            return InboxQuestion(
                id: qID,
                header: qHeader,
                question: qText,
                options: qOpts,
                multiSelect: (qObj["multiSelect"] as? Bool) ?? false,
                allowsCustomAnswer: allowsCustom
            )
        }
        if !projected.isEmpty { return projected }
        guard wireKind == "resend" else { return [] }
        let resendOptions: [InboxQuestionOption] = topOptions.isEmpty
            ? [InboxQuestionOption(label: "Resend", value: "resend"), InboxQuestionOption(label: "Drop", value: "dropped")]
            : topOptions.map { InboxQuestionOption(label: $0.label, value: $0.id) }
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
            if lower == "acceptalways" || lower == "accept_always" { return "Allow always" }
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
            let label = (opt["label"] as? String)?.trimmedNonEmpty ?? defaultLabel(for: rawDec, decision: decision)
            return InboxApprovalOption(decision: decision, label: label)
        }
        if parsedOptions.isEmpty {
            parsedOptions = topOptions.compactMap { opt in
                guard let decision = mapDecision(opt.id) else { return nil }
                let label = opt.label.trimmedNonEmpty ?? defaultLabel(for: opt.id, decision: decision)
                return InboxApprovalOption(decision: decision, label: label)
            }
        }
        let fallbackOptions: [InboxApprovalOption] = isSignin
            ? [InboxApprovalOption(decision: .accept, label: "Continue"), InboxApprovalOption(decision: .cancel, label: "Cancel")]
            : InboxApprovalRequest.defaultOptions
        return InboxApprovalRequest(
            detail: (approvalObj?["prompt"] as? String)?.trimmedNonEmpty ?? fallbackSummary,
            reason: (approvalObj?["reason"] as? String)?.trimmedNonEmpty,
            options: parsedOptions.isEmpty ? fallbackOptions : parsedOptions,
            isLive: isLive,
            appName: (approvalObj?["appName"] as? String)?.trimmedNonEmpty ?? (isSignin ? "Sign in" : nil),
            externalSendWarning: externalSendWarning
        )
    }

    private static func parseInboxHandoffRequest(
        _ obj: [String: Any]?,
        projectedTargetKind: String?,
        fallbackTitle: String,
        fallbackReason: String
    ) -> InboxHandoffRequest {
        // Prefer Rust-projected `handoffTargetKind`; fall back to legacy string `target`/`surface`
        // identically in both `#if canImport(GoatClientCore)` and `#else` builds (`P1-6`).
        let rawTarget = (
            projectedTargetKind?.trimmedNonEmpty
                ?? (obj?["target"] as? String)?.trimmedNonEmpty
                ?? (obj?["surface"] as? String)?.trimmedNonEmpty
                ?? ""
        ).lowercased()
        let target: InboxHandoffTarget = switch rawTarget {
        case "desktop", "app": .desktop
        case "browser", "web": .browser
        default: .other
        }
        return InboxHandoffRequest(
            title: (obj?["title"] as? String)?.trimmedNonEmpty
                ?? (obj?["label"] as? String)?.trimmedNonEmpty
                ?? fallbackTitle,
            reason: (obj?["reason"] as? String)?.trimmedNonEmpty ?? fallbackReason,
            target: target,
            kindLabel: (obj?["kind"] as? String)?.trimmedNonEmpty ?? "handoff",
            stateLabel: (obj?["state"] as? String)?.trimmedNonEmpty ?? "waiting",
            canCancel: (obj?["canCancel"] as? Bool) ?? true,
            location: (obj?["location"] as? String)?.trimmedNonEmpty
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
            label: (obj?["label"] as? String)?.trimmedNonEmpty ?? fallbackLabel,
            reason: (obj?["reason"] as? String)?.trimmedNonEmpty ?? fallbackReason,
            requestKind: requestKind,
            placeholder: (obj?["placeholder"] as? String)?.trimmedNonEmpty,
            privacyNote: (obj?["privacyNote"] as? String)?.trimmedNonEmpty
        )
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
