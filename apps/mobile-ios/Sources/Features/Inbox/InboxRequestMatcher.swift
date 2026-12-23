import Foundation

/// Finds the open request behind a listed item in its thread.
enum InboxRequestMatcher {
    /// One open request as the thread's log has it, oldest first.
    struct OpenRequest {
        let id: String
        let kind: String
        let summary: String
        let wire: [String: Any]
    }

    /// Folds the log: a checkpoint lists what was open, an opened request joins, a resolved one leaves.
    static func openRequests(in lines: [[String: Any]]) -> [OpenRequest] {
        var open: [OpenRequest] = []
        func join(_ wire: [String: Any]) {
            guard let id = words(wire["requestId"]), !open.contains(where: { $0.id == id }) else { return }
            open.append(OpenRequest(id: id, kind: words(wire["kind"])?.lowercased() ?? "", summary: words(wire["summary"]) ?? "", wire: wire))
        }
        for line in lines {
            switch (line["type"] as? String)?.lowercased() {
            case "checkpoint":
                guard let listed = (line["fold"] as? [String: Any])?["openRequests"] as? [[String: Any]] else { continue }
                open = []
                listed.forEach(join)
            case "request.opened", "request_opened":
                join(line)
            case "request.resolved", "request_resolved":
                let id = words(line["requestId"])
                open.removeAll { $0.id == id }
            default:
                continue
            }
        }
        return open
    }

    /// The host's exact id when the list has one: another request never takes its place. Else the request on screen while it is
    /// open, else the newest with the same words, else the newest of the kind (Web inboxModel.ts liveRequestForItem).
    static func match(
        requestID: String?, kind: String, title: String, keeping: String?, in open: [OpenRequest]
    ) -> OpenRequest? {
        if let requestID { return open.first { $0.id == requestID } }
        let sameKind = open.filter { $0.kind == kind }
        return sameKind.first { $0.id == keeping }
            ?? sameKind.last { isSame($0.summary, title) }
            ?? sameKind.last
    }

    /// The list shortens long words.
    private static func isSame(_ summary: String, _ title: String) -> Bool {
        if summary == title { return true }
        guard title.hasSuffix("…"), title.count > 1 else { return false }
        return summary.hasPrefix(String(title.dropLast()))
    }

    /// What a card needs to answer the request, or nil when the request takes no answer any more.
    static func content(of request: OpenRequest, in detail: ThreadDetailSnapshot) -> InboxLoadedRequest? {
        var loaded = InboxLoadedRequest(requestID: request.id, isOwnerOnly: isOwnerOnly(request.id))
        switch request.kind {
        case "approval", "signin":
            guard let card = detail.messages.lazy.compactMap(\.inlineApproval).first(where: { $0.decisionID == request.id }),
                  card.resolutionLabel == nil, card.canRespond else { return nil }
            loaded.approval = approval(card, of: request)
        case "question":
            guard let ask = openAsk(request.id, in: detail) else { return nil }
            loaded.questions = ask.questions.map(question)
            loaded.canDismiss = ask.dismissible
        case "decision":
            guard let ask = openAsk(request.id, in: detail), let asked = ask.questions.first else { return nil }
            if asked.options.isEmpty {
                // Without choices the answer is typed.
                loaded.questions = [InboxQuestion(id: "goat2:decision:text", header: request.summary, question: asked.question, allowsCustomAnswer: true)]
            }
            loaded.decision = InboxDurableDecision(
                title: request.summary.isEmpty ? asked.question : request.summary,
                context: asked.question == request.summary ? nil : asked.question,
                options: asked.options.map { InboxDecisionOption(id: $0.submitValue, label: $0.label, consequence: $0.description) },
                recommendedOptionID: words(request.wire["recommended"]) ?? words(request.wire["recommendedOptionId"])
            )
        case "resend":
            guard let hold = detail.openResendRequests.first(where: { $0.requestID == request.id }), hold.canRespond else { return nil }
            loaded.questions = [InboxQuestion(
                id: "goat2:resend", header: "Delivery uncertain", question: hold.summary.isEmpty ? request.summary : hold.summary,
                options: [InboxQuestionOption(label: "Resend", value: "resend"), InboxQuestionOption(label: "Drop", value: "dropped")]
            )]
        case "secret":
            guard let card = detail.messages.lazy.compactMap(\.secretRequest).first(where: { $0.decisionID == request.id }),
                  card.isPending, card.canRespond else { return nil }
            loaded.secret = InboxSecretRequest(
                label: card.label, reason: card.reason, requestKind: card.requestKind, placeholder: card.placeholder, privacyNote: card.privacyNote
            )
        case "handoff":
            guard let card = detail.messages.lazy.compactMap(\.humanHandoff).first(where: { $0.decisionID == request.id }),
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
        default:
            return nil
        }
        return loaded
    }

    /// Full access is granted only on the computer that asks (goat2-host-core execute_4_5.rs, peer_entry.rs).
    static func isOwnerOnly(_ requestID: String) -> Bool { requestID.hasPrefix("escalation_") }

    private static func openAsk(_ id: String, in detail: ThreadDetailSnapshot) -> ThreadAskRequestCard? {
        detail.messages.lazy.compactMap(\.askRequest).first { $0.decisionID == id && $0.answeredText == nil && $0.canRespond }
    }

    private static func approval(_ card: ThreadInlineApprovalCard, of request: OpenRequest) -> InboxApprovalRequest {
        let isSignin = request.kind == "signin"
        var options = card.options.map { InboxApprovalOption(decision: decision($0.decision), label: $0.label) }
        if options.isEmpty {
            options = isSignin
                ? [InboxApprovalOption(decision: .accept, label: "Continue"), InboxApprovalOption(decision: .cancel, label: "Cancel")]
                : InboxApprovalRequest.defaultOptions.filter { !card.singleCallOnly || $0.decision != .acceptForSession }
        }
        let wire = request.wire["approval"] as? [String: Any]
        let warnings = [words(request.wire["externalSendWarning"])] + card.options.map(\.warning)
        return InboxApprovalRequest(
            detail: card.summary, reason: words(wire?["reason"]), options: options, isLive: true,
            appName: words(wire?["appName"]) ?? (isSignin ? "Sign in" : nil),
            externalSendWarning: warnings.lazy.compactMap { $0 }.first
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
            multiSelect: question.multiSelect, allowsCustomAnswer: question.allowCustomAnswer
        )
    }

    private static func words(_ value: Any?) -> String? {
        guard let text = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }
}
