import Foundation

/// Build 17 S2-13 & S2-14 page projection helpers for `secret`, `handoff`, `usage_limit`, and `proposed_plan`
/// entries on `LiveGoatCoreClientProjections`.
extension LiveGoatCoreClientProjections {
    static func parseSecretRequestCard(_ entry: [String: Any], typeTag: String) -> ThreadSecretRequestCard? {
        let reqKind = ((entry["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isOpenedSecret = (typeTag == "request.opened" || typeTag == "request_opened") && reqKind == "secret"
        let isItemSecret = typeTag == "secret_request"
        guard isOpenedSecret || isItemSecret else { return nil }

        let itemObj = (entry["item"] as? [String: Any]) ?? (isItemSecret ? entry : nil)
        let requestID = (entry["requestId"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["requestId"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["id"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["id"] as? String)?.parityTrimmedNonEmpty
            ?? ""
        guard !requestID.isEmpty else { return nil }

        let rawSecretKind = ((itemObj?["requestKind"] as? String)
            ?? (entry["requestKind"] as? String)
            ?? "value").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let secretKind: InboxSecretRequestKind = switch rawSecretKind {
        case "login": .login
        case "card": .card
        default: .value
        }

        let label = (itemObj?["label"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["label"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["summary"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["title"] as? String)?.parityTrimmedNonEmpty
            ?? "Secret required"
        let reason = (itemObj?["reason"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["context"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["reason"] as? String)?.parityTrimmedNonEmpty
            ?? ""
        let placeholder = (itemObj?["placeholder"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["placeholder"] as? String)?.parityTrimmedNonEmpty
        let status = ((itemObj?["status"] as? String) ?? (entry["status"] as? String) ?? "").lowercased()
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
            canRespond: (entry["canRespond"] as? Bool) ?? true,
            resolutionLabel: resolutionLabel
        )
    }

    static func parseHumanHandoffCard(_ entry: [String: Any], typeTag: String) -> ThreadHumanHandoffCard? {
        let reqKind = ((entry["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isOpenedHandoff = (typeTag == "request.opened" || typeTag == "request_opened") && reqKind == "handoff"
        let isItemHandoff = typeTag == "human_handoff"
        guard isOpenedHandoff || isItemHandoff else { return nil }

        let itemObj = entry["item"] as? [String: Any]
        let handoffObj = (entry["handoff"] as? [String: Any])
            ?? (itemObj?["handoff"] as? [String: Any])
            ?? (isItemHandoff ? entry : nil)
        let requestID = (entry["requestId"] as? String)?.parityTrimmedNonEmpty
            ?? (handoffObj?["handoffId"] as? String)?.parityTrimmedNonEmpty
            ?? (itemObj?["id"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["id"] as? String)?.parityTrimmedNonEmpty
            ?? ""
        guard !requestID.isEmpty else { return nil }

        let title = (handoffObj?["title"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["title"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["summary"] as? String)?.parityTrimmedNonEmpty
            ?? "Human handoff required"
        let reason = (handoffObj?["reason"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["context"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["reason"] as? String)?.parityTrimmedNonEmpty
            ?? ""
        let kindLabel = (handoffObj?["kind"] as? String)?.parityTrimmedNonEmpty?.capitalized ?? "Handoff"
        let rawTargetKind = (((handoffObj?["target"] as? [String: Any])?["kind"] as? String)
            ?? ((handoffObj?["computerUseForeground"] as? [String: Any])?["target"] as? String)
            ?? (handoffObj?["kind"] as? String)
            ?? "").lowercased()
        let target: InboxHandoffTarget = switch rawTargetKind {
        case "desktop": .desktop
        case "browser": .browser
        default: .other
        }
        let rawState = ((handoffObj?["state"] as? String)
            ?? (entry["state"] as? String)
            ?? "pending").lowercased()
        let state = ThreadHumanHandoffState(rawValue: rawState) ?? .pending
        let canCancel = (handoffObj?["canCancel"] as? Bool) ?? true
        let expiresAt = (handoffObj?["expiresAt"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["expiresAt"] as? String)?.parityTrimmedNonEmpty

        return ThreadHumanHandoffCard(
            decisionID: requestID,
            title: title,
            reason: reason,
            kindLabel: kindLabel,
            target: target,
            state: state,
            canCancel: canCancel,
            canRespond: (entry["canRespond"] as? Bool) ?? true,
            expiresAt: expiresAt
        )
    }

    static func parseUsageLimitRecoveryCard(_ entry: [String: Any], typeTag: String) -> ThreadUsageLimitRecoveryCard? {
        let reqKind = ((entry["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isOpenedUsageLimit = (typeTag == "request.opened" || typeTag == "request_opened") && reqKind == "usage_limit"
        guard isOpenedUsageLimit else { return nil }

        let requestID = (entry["requestId"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["id"] as? String)?.parityTrimmedNonEmpty
            ?? ""
        guard !requestID.isEmpty else { return nil }

        let runID = (entry["runId"] as? String)?.parityTrimmedNonEmpty
            ?? Self.extractRunIDFromUsageLimitRequestID(requestID)
        let summary = (entry["summary"] as? String)?.parityTrimmedNonEmpty
            ?? (entry["context"] as? String)?.parityTrimmedNonEmpty
            ?? "The provider reached a usage limit."
        let resetAt = (entry["resetAt"] as? String)?.parityTrimmedNonEmpty
            ?? ((entry["usageLimit"] as? [String: Any])?["resetAt"] as? String)?.parityTrimmedNonEmpty
        let resetUnknown = (entry["resetUnknown"] as? Bool) ?? (resetAt == nil)
        let errorCode = (entry["errorCode"] as? String)?.parityTrimmedNonEmpty
            ?? ((entry["usageLimit"] as? [String: Any])?["code"] as? String)?.parityTrimmedNonEmpty

        return ThreadUsageLimitRecoveryCard(
            requestID: requestID,
            runID: runID,
            summary: summary,
            resetAt: resetAt,
            resetUnknown: resetUnknown,
            errorCode: errorCode,
            resolutionLabel: nil
        )
    }

    private static func extractRunIDFromUsageLimitRequestID(_ requestID: String) -> String? {
        // Canonical host format: `usage_limit:<seq>:<runId>` (see usageLimitRecovery.mobile.test.ts:14).
        let parts = requestID.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
        guard parts.count == 3, parts[0] == "usage_limit" else { return nil }
        return String(parts[2]).parityTrimmedNonEmpty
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
            messages[idx] = messages[idx].replacing(humanHandoff: card)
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
        if let idx = messages.firstIndex(where: { $0.usageLimitRecovery?.requestID == card.requestID }) {
            messages[idx] = messages[idx].replacing(usageLimitRecovery: card)
            return
        }
        if let idx = messages.lastIndex(where: { $0.usageLimitRecovery == nil }) {
            messages[idx] = messages[idx].replacing(usageLimitRecovery: card)
            return
        }
        messages.append(ThreadMessageItem(
            id: "request-usage-limit-\(card.requestID)",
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
            if let usage = msg.usageLimitRecovery, usage.requestID == requestID {
                let label = outcome.isEmpty ? "Dismissed" : outcome.capitalized
                msg = msg.replacing(usageLimitRecovery: usage.resolved(label))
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
