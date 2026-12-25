import Foundation

/// A message that is only "yes" or "no" answers the one open approval, as on Web (requests/chatApproval.ts). The host
/// checks the word, the card and the phone again (chat_approval.rs).
enum ThreadTypedApproval {
    enum Lookup {
        case ready(ChatApprovalTargetBindingRecord, environmentID: String, rawThreadID: String)
        /// The host takes an answer to this card only from its buttons.
        case needsTap
        /// The card on screen is not the request that is open now.
        case changed
    }

    static func accepts(_ text: String) -> Bool {
        GoatBotTypedApproval.acceptWords.contains(GoatBotTypedApproval.normalize(text))
    }

    static func needsTapMessage(locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale)
            ? "이 요청에는 카드의 버튼으로 답해 주세요."
            : "Answer this request with the buttons on its card."
    }
}

extension LiveGoatCoreClient {
    /// Reads the thread's open requests and binds the answer to the card the person sees.
    func typedApproval(threadID: String, machineID: String?, card: ThreadInlineApprovalCard) async throws -> ThreadTypedApproval.Lookup {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        let host = frames.botSettings.snapshot(for: target.transportEnvironmentID)
        guard target.remoteMachineNodeID == nil, host.isOwner, host.canOperate(connected: true) else { return .needsTap }
        let page = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID, method: "read_page",
            paramsJSON: buildReadPageParamsJSON(
                target: target, before: UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger),
                limit: ThreadHistoryPageMerger.defaultPageLimit
            )
        )
        let requests = GoatBotChatSignals.parse(pageJSON: page).openRequests
        guard let request = requests.first(where: { $0.requestID == card.decisionID }) else { return .changed }
        guard requests.count == 1, let binding = GoatBotTypedApproval.binding(for: request) else { return .needsTap }
        let drawn = ThreadPendingRequests.approvals(
            in: LiveGoatCoreClientProjections.projectThreadPage(json: page, activeMarkdownOverride: nil).messages
        ).first { $0.decisionID == card.decisionID }
        guard let drawn, drawn.title == card.title, drawn.summary == card.summary else { return .changed }
        return .ready(binding, environmentID: target.transportEnvironmentID, rawThreadID: target.wireThreadID)
    }
}

extension ThreadDetailViewModel {
    /// Nil when the draft is not an answer, so the message goes on as before. "Yes" never goes on: without a card it can
    /// answer, it would decline the request.
    func answerOpenApproval(draft: String, attachments: [ComposerAttachmentItem]) async -> ThreadApprovalRedirect? {
        guard GoatBotTypedApproval.isAnswer(draft) else { return nil }
        let locale = GoatL10n.activeLocale
        func needsTap() -> ThreadApprovalRedirect? {
            guard ThreadTypedApproval.accepts(draft) else { return nil }
            sendErrorMessage = ThreadTypedApproval.needsTapMessage(locale: locale)
            return .blocked
        }
        // A file is no part of an answer, and a quoted "yes" answers the quoted words.
        guard attachments.isEmpty, composerQuote == nil else { return needsTap() }
        let approvals = ThreadPendingRequests.approvals(in: messages)
        guard approvals.count == 1, let card = approvals.first, card.canRespond,
              ThreadPendingRequests.questions(in: messages).isEmpty,
              ThreadPendingRequests.secretRequests(in: messages).isEmpty,
              !messages.contains(where: { $0.humanHandoff?.isPending == true }),
              let live = try? await mobileLiveClient(client) else { return needsTap() }

        // A child's request is drawn above this one, so the word could mean either.
        guard await !childIsWaiting(client: live) else { return needsTap() }

        let id = card.decisionID, scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(id)
        ThreadDecisionInFlightBridge.shared.begin(id, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(id)
            ThreadDecisionInFlightBridge.shared.end(id, scopeKey: scopeKey)
        }
        do {
            switch try await live.typedApproval(threadID: threadID, machineID: machineID, card: card) {
            case .needsTap:
                return needsTap()
            case .changed:
                sendErrorMessage = GoatBotChatApprovalCopy.cardChanged(locale: locale)
                await refreshSilently()
                return .blocked
            case .ready(let binding, let environmentID, let rawThreadID):
                // What was typed must still be the answer to the card still shown.
                guard draftText == draft, composerQuote == nil, ThreadPendingRequests.approvals(in: messages) == [card] else { return .blocked }
                try await live.sendChatApproval(
                    environmentID: environmentID, threadID: rawThreadID,
                    text: draft.precomposedStringWithCanonicalMapping, binding: binding
                )
            }
        } catch {
            if let refusal = error as? LiveStructuredRPCError, refusal.reason == "invalid_params" { return needsTap() }
            sendErrorMessage = GoatCoreError.userFacingMessage(for: error, fallback: GoatBotChatApprovalCopy.cardChanged(locale: locale))
            return .blocked
        }
        ThreadDecisionInFlightBridge.shared.markAwaitingResolution(id, scopeKey: scopeKey)
        let action: InboxDecisionAction = ThreadTypedApproval.accepts(draft) ? .approve : .deny
        patchInlineApprovalResolution(decisionID: id, label: action.resolutionLabel)
        // Text typed while the answer was on its way is a new draft and stays.
        if draftText == draft { draftText = "" }
        await refreshSilently()
        return .responded
    }

    /// True as well when the children cannot be read, so the word is never taken for the wrong request.
    private func childIsWaiting(client live: LiveGoatCoreClient) async -> Bool {
        guard case .loaded(let detail) = loadState else { return true }
        let remote = LiveGoatCoreClient.parseRemoteThreadPrefix(HostScopedThreadID.rawThreadID(from: threadID))
        let machines = Set([detail.summary.machineID, remote?.nodeID].compactMap { $0 })
        guard let found = try? await live.waitingChildren(of: threadID, machines: machines, since: nil) else { return true }
        return !found.threads.isEmpty
    }
}
