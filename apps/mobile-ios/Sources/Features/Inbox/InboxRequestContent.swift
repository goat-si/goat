import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Turns an open request of a thread into what its card shows. The core finds the request.
enum InboxRequestContent {
    /// What a card needs to answer the request, or nil when the request takes no answer any more.
    static func content(of request: FfiInboxOpenRequest, in detail: ThreadDetailSnapshot) -> InboxLoadedRequest? {
        var loaded = InboxLoadedRequest(requestID: request.requestId, readiness: request.readiness)
        let wire = LiveGoatCoreClientProjections.parseJSONObject(request.openedJson) ?? [:], summary = words(wire["summary"]) ?? ""
        switch request.kind {
        case .approval, .signin:
            guard let card = detail.messages.lazy.compactMap(\.inlineApproval).first(where: { $0.decisionID == request.requestId }),
                  card.resolutionLabel == nil, card.canRespond else { return nil }
            loaded.approval = approval(card, of: request, wire: wire)
        case .question:
            guard let ask = openAsk(request.requestId, in: detail) else { return nil }
            loaded.questions = ask.questions.map(question)
            loaded.canDismiss = ask.dismissible
        case .decision:
            guard let ask = openAsk(request.requestId, in: detail), let asked = ask.questions.first else { return nil }
            if asked.options.isEmpty {
                // Without choices the answer is typed.
                loaded.questions = [InboxQuestion(id: "goat2:decision:text", header: summary, question: asked.question, allowsCustomAnswer: true)]
            }
            loaded.decision = InboxDurableDecision(
                title: summary.isEmpty ? asked.question : summary,
                context: asked.question == summary ? nil : asked.question,
                options: asked.options.map { InboxDecisionOption(id: $0.submitValue, label: $0.label, consequence: $0.description) },
                recommendedOptionID: words(wire["recommended"]) ?? words(wire["recommendedOptionId"])
            )
        case .resend:
            guard let hold = detail.openResendRequests.first(where: { $0.requestID == request.requestId }), hold.canRespond else { return nil }
            loaded.questions = [InboxQuestion(
                id: "goat2:resend", header: "Delivery uncertain", question: hold.summary.isEmpty ? summary : hold.summary,
                options: [InboxQuestionOption(label: "Resend", value: "resend"), InboxQuestionOption(label: "Drop", value: "dropped")]
            )]
        case .secret:
            guard let card = detail.messages.lazy.compactMap(\.secretRequest).first(where: { $0.decisionID == request.requestId }),
                  card.isPending, card.canRespond else { return nil }
            loaded.secret = InboxSecretRequest(
                label: card.label, reason: card.reason, requestKind: card.requestKind, placeholder: card.placeholder, privacyNote: card.privacyNote
            )
        case .handoff:
            guard let card = detail.messages.lazy.compactMap(\.humanHandoff).first(where: { $0.decisionID == request.requestId }),
                  card.isPending, card.canRespond else { return nil }
            let target: InboxHandoffTarget = switch card.target {
            case .desktop: .desktop
            case .browser: .browser
            case .phone, .other: .other
            }
            loaded.handoff = InboxHandoffRequest(
                title: card.title, reason: card.reason, target: target, kindLabel: card.kindLabel, stateLabel: card.state.displayLabel,
                canCancel: card.canCancel, location: card.location
            )
        case .unsupported:
            return nil
        }
        return loaded
    }

    private static func openAsk(_ id: String, in detail: ThreadDetailSnapshot) -> ThreadAskRequestCard? {
        detail.messages.lazy.compactMap(\.askRequest).first { $0.decisionID == id && $0.answeredText == nil && $0.canRespond }
    }

    /// The choices the computer takes. A request that names none gets the usual ones.
    static func options(_ named: [InboxApprovalOption], facts: FfiInboxRequestFacts) -> [InboxApprovalOption] {
        let usual = facts.kind == .signin
            ? [InboxApprovalOption(decision: .accept, label: "Continue"), InboxApprovalOption(decision: .cancel, label: "Cancel")]
            : InboxApprovalRequest.defaultOptions
        let taken = inboxAvailableActions(facts: facts, phase: .ready, canOperate: true)
        return (named.isEmpty ? usual : named).filter { taken.contains($0.decision.coreAction) }
    }

    private static func approval(_ card: ThreadInlineApprovalCard, of request: FfiInboxOpenRequest, wire: [String: Any]) -> InboxApprovalRequest {
        let isSignin = request.kind == .signin
        let options = Self.options(card.options.map { InboxApprovalOption(decision: decision($0.decision), label: $0.label) }, facts: request.facts)
            .filter { !card.singleCallOnly || $0.decision != .acceptForSession }
        let warnings = [words(wire["externalSendWarning"])] + card.options.map(\.warning)
        let approval = wire["approval"] as? [String: Any]
        let humanApproval = AgentApprovalsCore.projectHumanApprovalCard(wireObject: wire)
        return InboxApprovalRequest(
            detail: card.summary, reason: words(approval?["reason"]), options: options, isLive: true,
            appName: words(approval?["appName"]) ?? (isSignin ? "Sign in" : nil),
            externalSendWarning: warnings.lazy.compactMap { $0 }.first,
            humanApproval: humanApproval
        )
    }

    private static func decision(_ decision: ThreadApprovalDecision) -> InboxApprovalDecision {
        switch decision {
        case .accept: .accept
        case .acceptForSession: .acceptForSession
        case .acceptAlways: .acceptAlways
        case .decline: .decline
        case .cancel: .cancel
        }
    }

    private static func question(_ question: ThreadUserInputQuestion) -> InboxQuestion {
        InboxQuestion(
            id: question.id, header: question.header.isEmpty ? nil : question.header, question: question.question,
            options: question.options.map { InboxQuestionOption(label: $0.label, description: $0.description, value: $0.value) },
            multiSelect: question.multiSelect, allowsCustomAnswer: question.allowCustomAnswer,
            required: question.required
        )
    }

    private static func words(_ value: Any?) -> String? {
        guard let text = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }
}

extension InboxApprovalDecision {
    var coreAction: FfiInboxAction {
        switch self {
        case .accept: .accept
        case .acceptForSession: .acceptForSession
        case .acceptAlways: .acceptAlways
        case .decline: .decline
        case .cancel: .cancel
        }
    }
}

extension InboxDecisionAction {
    var coreAction: FfiInboxAction {
        switch self {
        case .approve: .accept
        case .approveForSession: .acceptForSession
        case .approveAlways: .acceptAlways
        case .deny: .decline
        case .cancel: .cancel
        }
    }
}
